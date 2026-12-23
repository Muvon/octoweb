//! The macOS menu bar.
//!
//! Browser commands are the keymap's actions under menu titles, so a menu and
//! its shortcut do the same thing. The shortcuts are shown, not handled: the
//! key monitor in `main.rs` sees a key first, and one it passes on belongs to
//! the page, so the menu must not take it. WebKit offers ⌘ keys to the menu bar
//! before the page, hence menus hold browser commands or AppKit's, not both.
//! The app menu does, with commands the monitor never passes on (apart from
//! recording a shortcut in Settings).

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject, Sel};
use objc2::{class, define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuDelegate, NSMenuItem};
use objc2_foundation::{NSObjectProtocol, NSString};

use crate::keybindings::{self, Action, Keymap};

/// One line of a menu.
#[derive(Clone, Copy)]
enum Line {
	/// A browser command.
	Pick(&'static str, Action),
	/// A command AppKit finds a taker for: title, selector, key. An uppercase
	/// key means ⇧.
	Send(&'static str, &'static str, &'static str),
	/// As `Send`, with ⌥ added to its ⌘ key.
	SendOption(&'static str, &'static str, &'static str),
	Updates,
	Separator,
}
use Line::{Pick, Send, SendOption, Separator, Updates};

const APP_MENU: &str = "Octoweb";

const MENUS: &[(&str, &[Line])] = &[
	(
		APP_MENU,
		&[
			Send("About Octoweb", "orderFrontStandardAboutPanel:", ""),
			Updates,
			Separator,
			Pick("Settings…", Action::Settings),
			Separator,
			Send("Hide Octoweb", "hide:", "h"),
			SendOption("Hide Others", "hideOtherApplications:", "h"),
			Send("Show All", "unhideAllApplications:", ""),
			Separator,
			Pick("Quit Octoweb", Action::Quit),
		],
	),
	(
		"File",
		&[
			Pick("New Tab", Action::NewTab),
			Pick("Reopen Closed Tab", Action::ReopenTab),
			Separator,
			Pick("Save for Later", Action::SaveLater),
			Pick("Copy Link", Action::CopyLink),
			Pick("Copy as Markdown", Action::CopyLinkMarkdown),
			Pick("Save Screenshot…", Action::Screenshot),
			Pick("Save Full-Page Screenshot…", Action::ScreenshotFull),
			Separator,
			Pick("Close Tab", Action::CloseTab),
		],
	),
	(
		"Edit",
		&[
			Send("Undo", "undo:", "z"),
			Send("Redo", "redo:", "Z"),
			Separator,
			Send("Cut", "cut:", "x"),
			Send("Copy", "copy:", "c"),
			Send("Paste", "paste:", "v"),
			SendOption("Paste and Match Style", "pasteAsPlainText:", "V"),
			Send("Select All", "selectAll:", "a"),
		],
	),
	(
		"View",
		&[
			Pick("Reload Page", Action::Reload),
			Pick("Reload Without Cache", Action::HardReload),
			Pick("Stop Loading", Action::StopLoad),
			Separator,
			Pick("Actual Size", Action::ZoomReset),
			Pick("Zoom In", Action::ZoomIn),
			Pick("Zoom Out", Action::ZoomOut),
			Separator,
			Pick("Terminal", Action::Terminal),
			Pick("Notes", Action::Notes),
			Pick("Mail", Action::Inbox),
			Pick("Calendar", Action::Calendar),
			Separator,
			Pick("Full Screen", Action::Fullscreen),
			Pick("Developer Tools", Action::DevTools),
		],
	),
	(
		"Go",
		&[
			Pick("Back", Action::Back),
			Pick("Forward", Action::Forward),
			Separator,
			Pick("Search Tabs and History…", Action::CommandPalette),
			Pick("Find in Page…", Action::Find),
			Pick("Edit Address", Action::UrlEdit),
			Pick("Follow Link…", Action::FollowLink),
		],
	),
	(
		"Tab",
		&[
			Pick("Previous Tab", Action::PrevTab),
			Pick("Next Tab", Action::NextTab),
			Separator,
			Pick("Pin or Unpin Tab", Action::TogglePin),
			Pick("Move to Workspace…", Action::MoveTab),
			Separator,
			Pick("Workspaces…", Action::ToggleWorkspaces),
		],
	),
	(
		"Assistant",
		&[
			Pick("Show or Hide Assistant", Action::Sidebar),
			Separator,
			Pick("Edit Selection with AI…", Action::InlineEdit),
			Pick("Ask About Selection", Action::AskSelection),
		],
	),
	(
		"Window",
		&[
			Send("Minimize", "miniaturize:", "m"),
			Send("Zoom", "zoom:", ""),
			Separator,
			Send("Bring All to Front", "arrangeInFront:", ""),
		],
	),
	("Help", &[Pick("Keyboard Shortcuts", Action::Shortcuts)]),
];

struct MenuBar {
	/// Menu items hold their target weakly.
	_target: Retained<Target>,
	/// The browser commands' items, to show a shortcut the user changed.
	items: Vec<(Action, Retained<NSMenuItem>)>,
	pick: Box<dyn Fn(Action)>,
}

thread_local! {
	static MENU_BAR: RefCell<Option<MenuBar>> = const { RefCell::new(None) };
}

/// Where AppKit wants a selector written: objc2 has no encoding for a pointer
/// to its `Sel`.
#[repr(transparent)]
struct SelSlot(Sel);

// SAFETY: transparent over `Sel`, which is encoded so.
unsafe impl objc2::encode::Encode for SelSlot {
	const ENCODING: objc2::encode::Encoding = objc2::encode::Encoding::Sel;
}
unsafe impl objc2::encode::RefEncode for SelSlot {
	const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Sel);
}

define_class!(
	// SAFETY: NSObject has no subclassing requirements; no Drop impl.
	#[unsafe(super(NSObject))]
	#[thread_kind = MainThreadOnly]
	#[name = "OctowebMenuTarget"]
	struct Target;

	unsafe impl NSObjectProtocol for Target {}

	unsafe impl NSMenuDelegate for Target {
		/// Set on menus of browser commands only: none of their keys is taken.
		#[unsafe(method(menuHasKeyEquivalent:forEvent:target:action:))]
		fn has_key(&self, _menu: &NSMenu, _event: &NSEvent, _target: *mut *mut AnyObject, _action: *mut SelSlot) -> bool {
			false
		}
	}

	impl Target {
		#[unsafe(method(octowebPick:))]
		fn pick(&self, item: &NSMenuItem) {
			if picked_by_shortcut(self.mtm()) {
				return;
			}
			MENU_BAR.with_borrow(|bar| {
				let Some(bar) = bar else { return };
				if let Some((action, _)) = bar.items.iter().find(|(_, i)| **i == *item) {
					(bar.pick)(*action);
				}
			});
		}
	}
);

/// Did a key equivalent choose the item? Return on an open menu is a key press
/// too, but one without modifiers.
fn picked_by_shortcut(mtm: MainThreadMarker) -> bool {
	let Some(event) = NSApplication::sharedApplication(mtm).currentEvent() else {
		return false;
	};
	let modifiers = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option;
	event.r#type() == NSEventType::KeyDown && event.modifierFlags().intersects(modifiers)
}

/// Build the menu bar. `pick` runs a browser command; `window` is the browser's
/// NSWindow, which Minimize and Zoom act on whichever panel has the keyboard.
/// Without the Edit menu ⌘C, ⌘V and ⌘Z would not reach WebKit at all.
pub fn install(keymap: &Keymap, window: *mut std::ffi::c_void, pick: impl Fn(Action) + 'static) {
	// SAFETY: called on the main thread from the tao event loop.
	let mtm = unsafe { MainThreadMarker::new_unchecked() };
	let app = NSApplication::sharedApplication(mtm);
	let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
	let mut items = Vec::new();
	let bar = NSMenu::new(mtm);

	unsafe {
		// AppKit would add its own full screen item to View, with its own key.
		let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
		let key = NSString::from_str("NSFullScreenMenuItemEverywhere");
		let _: () = msg_send![defaults, setBool: false, forKey: &*key];
	}

	for (title, lines) in MENUS {
		let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
		for &line in *lines {
			match line {
				Pick(title, action) => {
					let item = new_item(mtm, title, sel!(octowebPick:), "");
					unsafe { item.setTarget(Some(&target)) };
					menu.addItem(&item);
					items.push((action, item));
				}
				Send(title, selector, key) | SendOption(title, selector, key) => {
					let item = new_item(
						mtm,
						title,
						Sel::register(&std::ffi::CString::new(selector).unwrap()),
						key,
					);
					if matches!(line, SendOption(..)) {
						item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
					}
					if matches!(selector, "miniaturize:" | "zoom:") {
						unsafe { item.setTarget(Some(&*(window as *mut AnyObject))) };
					}
					menu.addItem(&item);
				}
				Updates => {
					if let Some(item) = crate::updates::menu_item(mtm) {
						menu.addItem(&item);
					}
				}
				Separator => menu.addItem(&NSMenuItem::separatorItem(mtm)),
			}
		}
		if lines.iter().all(|line| matches!(line, Pick(..) | Separator)) {
			menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
		}
		let holder = NSMenuItem::new(mtm);
		holder.setSubmenu(Some(&menu));
		bar.addItem(&holder);
		if *title == "Help" {
			// AppKit adds the field that searches every menu.
			app.setHelpMenu(Some(&menu));
		}
	}

	app.setMainMenu(Some(&bar));
	MENU_BAR.set(Some(MenuBar {
		_target: target,
		items,
		pick: Box::new(pick),
	}));
	show_shortcuts(keymap);
}

fn new_item(mtm: MainThreadMarker, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
	unsafe {
		NSMenuItem::initWithTitle_action_keyEquivalent(
			mtm.alloc(),
			&NSString::from_str(title),
			Some(action),
			&NSString::from_str(key),
		)
	}
}

/// Show each command's current shortcut.
pub fn show_shortcuts(keymap: &Keymap) {
	MENU_BAR.with_borrow(|bar| {
		for (action, item) in bar.iter().flat_map(|bar| &bar.items) {
			let Some((key, mods)) = keymap.menu_key(*action) else {
				item.setKeyEquivalent(&NSString::from_str(""));
				continue;
			};
			let mut mask = NSEventModifierFlags::empty();
			for (bit, flag) in [
				(keybindings::MOD_CMD, NSEventModifierFlags::Command),
				(keybindings::MOD_CTRL, NSEventModifierFlags::Control),
				(keybindings::MOD_OPT, NSEventModifierFlags::Option),
				(keybindings::MOD_SHIFT, NSEventModifierFlags::Shift),
			] {
				if mods & bit != 0 {
					mask |= flag;
				}
			}
			item.setKeyEquivalent(&NSString::from_str(&key));
			item.setKeyEquivalentModifierMask(mask);
		}
	});
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_command_is_in_the_menus_once() {
		let picks: Vec<Action> = MENUS
			.iter()
			.flat_map(|(_, lines)| *lines)
			.filter_map(|line| match line {
				Pick(_, action) => Some(*action),
				_ => None,
			})
			.collect();
		// Left out: what only a key can do well, or what acts in one panel.
		let keys_only = [
			Action::NewSession,
			Action::ScrollDown,
			Action::ScrollUp,
			Action::ScrollTop,
			Action::ScrollBottom,
			Action::SidebarFullscreen,
			Action::Tasks,
			Action::NoteCapture,
			Action::JoinMeeting,
			Action::SplitLeft,
			Action::SplitDown,
			Action::SplitUp,
			Action::SplitRight,
		];
		for action in Action::all() {
			let expected = usize::from(!keys_only.contains(&action));
			assert_eq!(picks.iter().filter(|a| **a == action).count(), expected, "{action:?}");
		}
	}

	/// objc2 checks the methods against AppKit's when the class is first used.
	#[test]
	fn the_menu_target_matches_appkits_delegate() {
		use objc2::ClassType;
		assert_eq!(Target::class().name(), c"OctowebMenuTarget");
	}

	#[test]
	fn only_the_app_menu_mixes_browser_commands_with_appkits() {
		for (title, lines) in MENUS {
			let picks = lines.iter().filter(|l| matches!(l, Pick(..))).count();
			let sends = lines.iter().filter(|l| matches!(l, Send(..) | SendOption(..))).count();
			assert_eq!(picks > 0 && sends > 0, *title == APP_MENU, "{title}");
		}
	}

	#[test]
	fn menus_neither_start_nor_end_with_a_separator() {
		for (title, lines) in MENUS {
			assert!(!matches!(lines.first(), None | Some(Separator)), "{title}");
			assert!(!matches!(lines.last(), None | Some(Separator)), "{title}");
			assert!(
				!lines.windows(2).any(|w| matches!(w, [Separator, Separator])),
				"{title}"
			);
		}
	}
}
