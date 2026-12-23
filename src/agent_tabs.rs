//! Tabs an MCP agent is driving.
//!
//! Background tabs are `setHidden:` views, and WebKit runs a hidden page the
//! way it runs a minimised one: `document.visibilityState` is "hidden",
//! `requestAnimationFrame` never fires and timers are throttled. Pages that
//! animate their UI into place (splash screens, modal transitions, motion
//! libraries) freeze half-way, so an agent working in a background tab — the
//! MCP default — sees overlays that never leave and controls stuck at
//! opacity 0. A tab the agent is driving is therefore kept *awake*: un-hidden
//! but parked off-screen, so WebKit renders it like a visible page while the
//! user never sees it.
//!
//! Hiding is not the only way a page goes dark: WebKit also treats every page
//! of a browser window covered by other windows as hidden — the usual state
//! while the user works in another app and the agent works here. An awake tab
//! therefore also stops WebKit's window-occlusion detection
//! ([`keep_rendering`]).
//!
//! The same record exempts the tab from hibernation, which otherwise reloads
//! it — discarding typed text, scroll position and SPA state — as soon as the
//! agent pauses for a model turn under memory pressure.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wry::WebViewExtMacOS;

/// How long after its last MCP call a background tab keeps rendering.
pub const AWAKE: Duration = Duration::from_secs(120);

/// How long after its last MCP call a tab is exempt from hibernation. Long
/// enough to cover a slow model turn or an agent waiting on the user.
pub const PROTECT: Duration = Duration::from_secs(900);

/// Horizontal origin of a parked tab: far enough left that no window is wide
/// enough to show any of it.
pub const PARK_X: i32 = -100_000;

/// A parked tab paints like the foreground tab but must never take the
/// window's keyboard. DOM focus inside the page still works for agent input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TabPresentation {
	Foreground,
	Parked,
	Hidden,
}

impl TabPresentation {
	pub fn apply(self, wv: &wry::WebView) {
		use objc2::{msg_send, sel};
		let wk = wv.webview();
		// with_focused(false) only governs construction. Later, a DOM focus
		// change in a rendered WKWebView can request makeFirstResponder: on
		// the shared NSWindow. Suppress that request before unhiding the view.
		unsafe {
			if msg_send![&*wk, respondsToSelector: sel!(_setShouldSuppressFirstResponderChanges:)] {
				let _: () = msg_send![&*wk, _setShouldSuppressFirstResponderChanges: self != Self::Foreground];
			}
		}
		if self != Self::Hidden {
			attach(objc2::rc::Retained::as_ptr(&wk) as *mut objc2::runtime::AnyObject);
		}
		wk.setHidden(self == Self::Hidden);
	}
}

/// How long a view stays hidden before it leaves its window. Going back and
/// forth between a few tabs never waits for a page to be drawn again.
pub const DETACH_AFTER: Duration = Duration::from_secs(30);

/// The view tab WebViews live in, set once at startup.
static PAGE_AREA: AtomicUsize = AtomicUsize::new(0);

pub fn set_page_area(view: usize) {
	PAGE_AREA.store(view, Ordering::Relaxed);
}

/// Take a hidden tab's view out of the window. WebKit keeps everything it has
/// drawn for a view that is merely hidden, some 50 MB for a large window, and
/// lets go of it once the view is in no window. The page runs on as before.
///
/// wry unwraps the window in `set_bounds` and `focus`, so a tab is shown
/// ([`TabPresentation::apply`]) before either is called.
pub fn detach(wv: &wry::WebView) {
	use objc2::runtime::AnyObject;
	use objc2::{msg_send, sel};
	let wk = wv.webview();
	unsafe {
		// A docked Web Inspector sits beside the page and is laid out with it.
		if msg_send![&*wk, respondsToSelector: sel!(_inspector)] {
			let inspector: *mut AnyObject = msg_send![&*wk, _inspector];
			if msg_send![inspector, isVisible] {
				return;
			}
		}
		let _: () = msg_send![&*wk, removeFromSuperview];
	}
}

fn attach(view: *mut objc2::runtime::AnyObject) {
	use objc2::msg_send;
	use objc2::runtime::AnyObject;
	let page_area = PAGE_AREA.load(Ordering::Relaxed) as *mut AnyObject;
	unsafe {
		let parent: *mut AnyObject = msg_send![view, superview];
		if parent.is_null() {
			crate::macos::add_to_page_area(view, page_area);
		}
	}
}

/// The implementation wry gave its UI delegate for a page that opens a window.
static OPEN_WINDOW: AtomicUsize = AtomicUsize::new(0);

type OpenWindow = unsafe extern "C-unwind" fn(
	*mut objc2::runtime::AnyObject,
	objc2::runtime::Sel,
	*mut objc2::runtime::AnyObject,
	*mut objc2::runtime::AnyObject,
	*mut objc2::runtime::AnyObject,
	*mut objc2::runtime::AnyObject,
) -> *mut objc2::runtime::AnyObject;

/// Put a detached tab back, still hidden, before wry handles a window it
/// opens: wry unwraps the page's window there, which would end the app. All
/// WebViews share the delegate class, so the first tab does it for every one.
pub fn attach_before_popups(wv_ptr: usize) {
	use objc2::runtime::{AnyClass, AnyObject};
	use objc2::{msg_send, sel};
	if OPEN_WINDOW.load(Ordering::Relaxed) != 0 {
		return;
	}
	unsafe {
		let delegate: *mut AnyObject = msg_send![wv_ptr as *mut AnyObject, UIDelegate];
		let class: *const AnyClass = msg_send![delegate, class];
		let method = (*class)
			.instance_method(sel!(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))
			.expect("wry's UI delegate opens windows");
		let ours = std::mem::transmute::<OpenWindow, objc2::runtime::Imp>(open_window);
		OPEN_WINDOW.store(method.implementation() as usize, Ordering::Relaxed);
		method.set_implementation(ours);
	}
}

unsafe extern "C-unwind" fn open_window(
	delegate: *mut objc2::runtime::AnyObject,
	sel: objc2::runtime::Sel,
	webview: *mut objc2::runtime::AnyObject,
	configuration: *mut objc2::runtime::AnyObject,
	action: *mut objc2::runtime::AnyObject,
	features: *mut objc2::runtime::AnyObject,
) -> *mut objc2::runtime::AnyObject {
	attach(webview);
	let original = std::mem::transmute::<usize, OpenWindow>(OPEN_WINDOW.load(Ordering::Relaxed));
	original(delegate, sel, webview, configuration, action, features)
}

/// Since when each view (a tab, or the page of an overlay window) is hidden.
#[derive(Default)]
pub struct OutOfSight {
	since: HashMap<usize, Instant>,
}

impl OutOfSight {
	/// Takes the views hidden at `now` and returns those hidden for
	/// [`DETACH_AFTER`]. A view missing from one call starts over.
	pub fn due(&mut self, hidden: impl Iterator<Item = usize>, now: Instant) -> Vec<usize> {
		self.since = hidden
			.map(|id| (id, self.since.get(&id).copied().unwrap_or(now)))
			.collect();
		self.since
			.iter()
			.filter(|(_, &at)| now.duration_since(at) >= DETACH_AFTER)
			.map(|(&id, _)| id)
			.collect()
	}
}

/// Keep `wv` rendering while its window is covered by other windows (`on`),
/// or hand it back to WebKit's normal occlusion handling. Uses the WebKit SPI
/// `_windowOcclusionDetectionEnabled` (macOS 10.13.4+); a WebKit without it
/// leaves the tab throttled, as before.
pub fn keep_rendering(wv: &wry::WebView, on: bool) {
	use objc2::{msg_send, sel};
	let wk = wv.webview();
	unsafe {
		let available: bool = msg_send![&*wk, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)];
		if available {
			let _: () = msg_send![&*wk, _setWindowOcclusionDetectionEnabled: !on];
		}
	}
}

#[derive(Default)]
pub struct AgentTabs {
	last_call: HashMap<usize, Instant>,
}

impl AgentTabs {
	/// Record an MCP call that acts on `tab_id`.
	pub fn touch(&mut self, tab_id: usize, now: Instant) {
		self.last_call.insert(tab_id, now);
	}

	pub fn forget(&mut self, tab_id: usize) {
		self.last_call.remove(&tab_id);
	}

	/// Should this tab render like a visible page?
	pub fn is_awake(&self, tab_id: usize, now: Instant) -> bool {
		self.last_call
			.get(&tab_id)
			.is_some_and(|&at| now.duration_since(at) < AWAKE)
	}

	/// Tabs an agent is working in right now.
	pub fn awake(&self, now: Instant) -> HashSet<usize> {
		self.last_call
			.keys()
			.copied()
			.filter(|&id| self.is_awake(id, now))
			.collect()
	}

	/// Tabs hibernation must leave alone.
	pub fn protected(&self, now: Instant) -> HashSet<usize> {
		self.last_call
			.iter()
			.filter(|(_, &at)| now.duration_since(at) < PROTECT)
			.map(|(&id, _)| id)
			.collect()
	}

	/// Drop records past [`PROTECT`] and split the rest into tabs to keep
	/// awake and tabs that have gone back to sleep.
	pub fn sweep(&mut self, now: Instant) -> (Vec<usize>, Vec<usize>) {
		self.last_call.retain(|_, at| now.duration_since(*at) < PROTECT);
		let (awake, asleep): (Vec<_>, Vec<_>) = self
			.last_call
			.iter()
			.partition(|(_, &at)| now.duration_since(at) < AWAKE);
		(
			awake.into_iter().map(|(&id, _)| id).collect(),
			asleep.into_iter().map(|(&id, _)| id).collect(),
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn touched_tab_is_awake_then_protected_then_forgotten() {
		let t0 = Instant::now();
		let mut tabs = AgentTabs::default();
		tabs.touch(7, t0);
		assert!(tabs.is_awake(7, t0));
		assert_eq!(tabs.awake(t0), HashSet::from([7]));
		assert!(tabs.protected(t0).contains(&7));

		let later = t0 + AWAKE + Duration::from_secs(1);
		assert!(!tabs.is_awake(7, later));
		assert!(tabs.awake(later).is_empty());
		assert!(tabs.protected(later).contains(&7));
		assert_eq!(tabs.sweep(later), (vec![], vec![7]));

		let gone = t0 + PROTECT + Duration::from_secs(1);
		assert!(tabs.protected(gone).is_empty());
		assert_eq!(tabs.sweep(gone), (vec![], vec![]));
		assert!(!tabs.is_awake(7, t0));
	}

	#[test]
	fn a_new_call_wakes_a_sleeping_tab() {
		let t0 = Instant::now();
		let mut tabs = AgentTabs::default();
		tabs.touch(3, t0);
		let later = t0 + AWAKE + Duration::from_secs(5);
		assert!(!tabs.is_awake(3, later));
		tabs.touch(3, later);
		assert!(tabs.is_awake(3, later));
		assert_eq!(tabs.sweep(later), (vec![3], vec![]));
	}

	#[test]
	fn a_tab_is_due_once_it_stayed_hidden_long_enough() {
		let t0 = Instant::now();
		let mut hidden = OutOfSight::default();
		assert!(hidden.due([1, 2].into_iter(), t0).is_empty());
		let just_before = t0 + DETACH_AFTER - Duration::from_millis(1);
		assert!(hidden.due([1, 2].into_iter(), just_before).is_empty());
		// Tab 2 is on screen for a moment, so its time starts over.
		assert_eq!(hidden.due([1].into_iter(), t0 + DETACH_AFTER), [1]);
		assert_eq!(hidden.due([1, 2].into_iter(), t0 + DETACH_AFTER * 2), [1]);
		assert_eq!(hidden.due([2].into_iter(), t0 + DETACH_AFTER * 3), [2]);
		assert!(hidden.due(std::iter::empty(), t0 + DETACH_AFTER * 4).is_empty());
	}

	#[test]
	fn unknown_tabs_are_neither_awake_nor_protected() {
		let now = Instant::now();
		let mut tabs = AgentTabs::default();
		tabs.touch(1, now);
		tabs.forget(1);
		assert!(!tabs.is_awake(1, now));
		assert!(tabs.protected(now).is_empty());
	}
}
