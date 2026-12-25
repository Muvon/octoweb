//! Per-tab navigation generation counter.
//!
//! MCP actions evaluate JS asynchronously; when a page navigates mid-call,
//! WebKit drops the completion handler and a watchdog thread has to explain
//! what happened. Before this counter existed, every dropped callback was
//! reported as "the page navigated" — including plain timeouts on static
//! pages — which sent the AI chasing phantom navigations.
//!
//! The main loop bumps the counter on `PageLoadStarted` (full navigations) and
//! `BrowserUrlChanged` (SPA route changes). A handler records `get(tab)` when
//! it starts and compares later: changed → a navigation really happened.
//!
//! `Trip` follows a tab to the page it is on its way to and says when a call
//! that waits for that page is to be answered.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static GEN: OnceLock<Mutex<HashMap<usize, u64>>> = OnceLock::new();
/// Hard navigations only (full page loads / PageLoadStarted), NOT SPA pushState.
/// The action watchdog short-circuits to "navigated" only on these, so an
/// `expect: url:#/route` on a pushState click is still checked by the probe.
static HARD: OnceLock<Mutex<HashMap<usize, u64>>> = OnceLock::new();
static OUTSIDE: OnceLock<Mutex<HashMap<usize, Outside>>> = OnceLock::new();

/// What a tab's page has caused outside itself so far. Nothing of it shows in
/// the page, so an action compares before and after: a working "Download"
/// click would otherwise read as "no observable change".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outside {
	downloads: u64,
	last_file: String,
	opened_tabs: u64,
	last_opened: usize,
	app_links: u64,
}

/// The difference between two `Outside`s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caused {
	/// Name of the file being saved.
	pub download: Option<String>,
	pub opened_tab: Option<usize>,
	/// A link went to macOS, for another app.
	pub app_link: bool,
}

impl Outside {
	pub fn since(self, before: &Outside) -> Caused {
		Caused {
			download: (self.downloads > before.downloads).then_some(self.last_file),
			opened_tab: (self.opened_tabs > before.opened_tabs).then_some(self.last_opened),
			app_link: self.app_links > before.app_links,
		}
	}
}

fn map() -> &'static Mutex<HashMap<usize, u64>> {
	GEN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hard_map() -> &'static Mutex<HashMap<usize, u64>> {
	HARD.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record a full page navigation (PageLoadStarted). Also bumps the soft counter.
pub fn bump_hard(tab_id: usize) {
	*hard_map().lock().unwrap().entry(tab_id).or_insert(0) += 1;
	bump(tab_id);
}

/// Hard-navigation generation for `tab_id` (0 if none).
pub fn hard_get(tab_id: usize) -> u64 {
	hard_map().lock().unwrap().get(&tab_id).copied().unwrap_or(0)
}

fn outside_map() -> &'static Mutex<HashMap<usize, Outside>> {
	OUTSIDE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record that a navigation in `tab_id` became a download of `filename`.
pub fn note_download(tab_id: usize, filename: &str) {
	let mut map = outside_map().lock().unwrap();
	let outside = map.entry(tab_id).or_default();
	outside.downloads += 1;
	outside.last_file = filename.to_string();
}

/// Record that the page of `tab_id` opened the tab `opened`.
pub fn note_opened_tab(tab_id: usize, opened: usize) {
	let mut map = outside_map().lock().unwrap();
	let outside = map.entry(tab_id).or_default();
	outside.opened_tabs += 1;
	outside.last_opened = opened;
}

/// Record that a link in `tab_id` was for another app, and macOS got it.
pub fn note_app_link(tab_id: usize) {
	outside_map().lock().unwrap().entry(tab_id).or_default().app_links += 1;
}

/// What the page of `tab_id` has caused outside itself so far.
pub fn outside(tab_id: usize) -> Outside {
	outside_map().lock().unwrap().get(&tab_id).cloned().unwrap_or_default()
}

/// Record that `tab_id` started a navigation or changed its URL.
pub fn bump(tab_id: usize) {
	*map().lock().unwrap().entry(tab_id).or_insert(0) += 1;
}

/// Current generation for `tab_id` (0 if it never navigated).
pub fn get(tab_id: usize) -> u64 {
	map().lock().unwrap().get(&tab_id).copied().unwrap_or(0)
}

/// Drop bookkeeping for a closed tab.
pub fn forget(tab_id: usize) {
	map().lock().unwrap().remove(&tab_id);
	hard_map().lock().unwrap().remove(&tab_id);
	outside_map().lock().unwrap().remove(&tab_id);
}

/// A view stops loading before the main loop hears why (an error, a commit), so
/// a load that shows no result yet gets this long before it counts as one that
/// led nowhere.
const QUIET: Duration = Duration::from_millis(300);
/// How long the page gets to settle. Its readiness probe stops by itself at 8 s;
/// this ends a wait whose probe was lost with a page that nothing replaced.
const SETTLE_LIMIT: Duration = Duration::from_secs(10);

/// What to do for a call that waits for the page a tab is on its way to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
	Wait,
	/// The page is there: ask it when it has settled, and answer then.
	Settle,
	/// The page did not load; the tab shows the error page.
	Failed,
	/// The load ended and the tab kept its page: a download, a link for another
	/// app, an answer without a page, or a move within the same document.
	Nowhere,
	/// Out of time: answer with where the tab is.
	TooLate,
}

/// A tab on its way to another page, as seen by a call that is answered there.
#[derive(Debug, Clone)]
pub struct Trip {
	/// The hard generation before the load, while nothing shows that the load
	/// leads to a page. `None`: the tab has moved, or was told to.
	from: Option<u64>,
	quiet_until: Option<Instant>,
	settling: Option<Instant>,
	settle_limit: Duration,
	/// When the caller stops waiting.
	pub deadline: Instant,
}

impl Trip {
	/// `extra` is the time the page gets after it has settled.
	pub fn new(from: Option<u64>, extra: Duration, deadline: Instant) -> Self {
		Self {
			from,
			quiet_until: None,
			settling: None,
			settle_limit: SETTLE_LIMIT + extra,
			deadline,
		}
	}

	/// `loading`: the view loads a page. `hard`: the tab's hard generation now.
	pub fn step(&mut self, now: Instant, loading: bool, hard: u64, error_page: bool) -> Step {
		if now >= self.deadline {
			return Step::TooLate;
		}
		if loading {
			// Whatever was asked before goes down with the page it was asked on.
			self.quiet_until = None;
			self.settling = None;
			return Step::Wait;
		}
		if self.from.is_some_and(|from| from == hard) {
			return if now < *self.quiet_until.get_or_insert(now + QUIET) {
				Step::Wait
			} else {
				Step::Nowhere
			};
		}
		if error_page {
			return Step::Failed;
		}
		match self.settling {
			None => {
				self.settling = Some(now);
				Step::Settle
			}
			Some(since) if now.duration_since(since) >= self.settle_limit => Step::TooLate,
			Some(_) => Step::Wait,
		}
	}

	/// The view has to be watched: no event says when it stops loading.
	pub fn is_under_way(&self) -> bool {
		self.settling.is_none()
	}

	/// A page finished loading: one asked before it may be gone with its answer.
	pub fn page_finished(&mut self) {
		self.settling = None;
	}

	/// The load ended here: what the main loop has yet to hear changes nothing.
	pub fn ended(&mut self, now: Instant) {
		self.quiet_until = Some(now);
	}

	/// The tab moved without loading another document.
	pub fn arrived(&mut self) {
		self.from = None;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn bump_and_forget() {
		let id = 987_654;
		assert_eq!(get(id), 0);
		bump(id);
		bump(id);
		assert_eq!(get(id), 2);
		forget(id);
		assert_eq!(get(id), 0);
	}

	#[test]
	fn what_a_page_causes_outside_itself_is_told_from_what_it_did_before() {
		let id = 987_655;
		note_download(id, "a.mp4");
		let before = outside(id);
		assert_eq!(outside(id).since(&before), Caused::default());

		note_download(id, "b.jpg");
		note_opened_tab(id, 12);
		note_app_link(id);
		let caused = outside(id).since(&before);
		assert_eq!(caused.download.as_deref(), Some("b.jpg"));
		assert_eq!(caused.opened_tab, Some(12));
		assert!(caused.app_link);
		assert_eq!(outside(id + 1), Outside::default());
		forget(id);
		assert_eq!(outside(id), Outside::default());
	}

	const MS: Duration = Duration::from_millis(1);

	fn trip(from: Option<u64>, now: Instant) -> Trip {
		Trip::new(from, Duration::ZERO, now + Duration::from_secs(29))
	}

	#[test]
	fn a_page_is_asked_once_it_is_there_and_again_after_a_redirect() {
		let now = Instant::now();
		let mut trip = trip(Some(4), now);
		assert_eq!(trip.step(now, true, 4, false), Step::Wait);
		assert_eq!(trip.step(now, true, 5, false), Step::Wait);
		assert_eq!(trip.step(now, false, 5, false), Step::Settle);
		assert!(!trip.is_under_way());
		assert_eq!(trip.step(now, false, 5, false), Step::Wait);
		// The page sent the tab on: its answer is lost, the next page is asked.
		assert_eq!(trip.step(now, true, 5, false), Step::Wait);
		assert!(trip.is_under_way());
		assert_eq!(trip.step(now, false, 6, false), Step::Settle);
		// The same when only the end of the second load was seen.
		trip.page_finished();
		assert_eq!(trip.step(now, false, 7, false), Step::Settle);
	}

	#[test]
	fn a_load_without_a_page_is_noticed_after_a_short_quiet() {
		let now = Instant::now();
		let mut waiting = trip(Some(4), now);
		assert_eq!(waiting.step(now, false, 4, false), Step::Wait);
		assert_eq!(waiting.step(now + QUIET - MS, false, 4, false), Step::Wait);
		assert_eq!(waiting.step(now + QUIET, false, 4, false), Step::Nowhere);
		// It moved within its document after all.
		waiting.arrived();
		assert_eq!(waiting.step(now + QUIET, false, 4, false), Step::Settle);

		// Loading again starts the quiet over.
		let mut waiting = trip(Some(4), now);
		waiting.step(now, false, 4, false);
		waiting.step(now + QUIET / 2, true, 4, false);
		assert_eq!(waiting.step(now + QUIET, false, 4, false), Step::Wait);

		// A download says that nothing more comes.
		let mut waiting = trip(Some(4), now);
		waiting.ended(now);
		assert_eq!(waiting.step(now, false, 4, false), Step::Nowhere);
	}

	#[test]
	fn an_error_page_is_a_failure_unless_it_is_the_page_the_tab_leaves() {
		let now = Instant::now();
		assert_eq!(trip(None, now).step(now, false, 9, true), Step::Failed);
		assert_eq!(trip(Some(8), now).step(now, false, 9, true), Step::Failed);
		assert_eq!(trip(Some(9), now).step(now, false, 9, true), Step::Wait);
		assert_eq!(trip(None, now).step(now, true, 9, true), Step::Wait);
	}

	#[test]
	fn no_call_outlives_its_caller() {
		let now = Instant::now();
		let mut waiting = trip(Some(1), now);
		let deadline = waiting.deadline;
		assert_eq!(waiting.step(deadline - MS, true, 1, false), Step::Wait);
		assert_eq!(waiting.step(deadline, true, 1, false), Step::TooLate);

		let mut lost = trip(None, now);
		assert_eq!(lost.step(now, false, 2, false), Step::Settle);
		assert_eq!(lost.step(now + SETTLE_LIMIT - MS, false, 2, false), Step::Wait);
		assert_eq!(lost.step(now + SETTLE_LIMIT, false, 2, false), Step::TooLate);
	}
}
