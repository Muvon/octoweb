use ammonia::Url;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Process-wide tab-id source shared by every `TabManager` instance (one per
/// workspace). Ids must be globally unique, not just unique within a single
/// workspace — several main.rs maps (`pending_tabs`, `mru`, snapshot/deferred
/// nav trackers, etc.) are still keyed by bare tab id across the whole app.
static NEXT_TAB_ID: AtomicUsize = AtomicUsize::new(1);

fn next_tab_id() -> usize {
	NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed)
}

/// A single browser tab (metadata only — the WebView is owned separately)
#[derive(Debug, Clone)]
pub struct Tab {
	pub id: usize,
	pub title: String,
	pub url: String,
	pub is_playing_audio: bool,
	pub page_bytes: u64,
	pub page_time_ms: u64,

	/// Isolated (incognito) tab — own in-memory data store; never recorded
	/// in history or the saved session.
	pub incognito: bool,
	/// Agent-created pages must require a gesture for media, including after a WebView rebuild.
	pub block_autoplay: bool,
	/// When this tab was last the active (visible) tab.
	pub last_active_at: Instant,
}

/// A history entry — serialized to history.json for cross-session persistence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
	pub title: String,
	pub url: String,
	pub visited_at: u64,
	/// How many times this URL has been visited (across all sessions).
	#[serde(default = "default_visit_count")]
	pub visit_count: u32,
}

fn default_visit_count() -> u32 {
	1
}

/// Manages tab metadata and browsing history.
/// WebViews are owned separately in main.rs as HashMap<usize, WebView>.
pub struct TabManager {
	tabs: Vec<Tab>,
	active_id: Option<usize>,
	history: VecDeque<HistoryEntry>,
	max_history: usize,
	// Terminal links become visits on a completed load, not on a navigation start.
	pending_terminal_visits: HashSet<usize>,
	/// Frames currently playing audible media, per tab. A tab plays while any
	/// of its frames does — an embedded player (YouTube in Google results)
	/// reports from its own iframe, separately from the top document.
	playing_frames: HashMap<usize, HashSet<String>>,
}

impl TabManager {
	pub fn new(max_history: usize) -> Self {
		Self {
			tabs: Vec::new(),
			active_id: None,
			history: VecDeque::new(),
			max_history,
			pending_terminal_visits: HashSet::new(),
			playing_frames: HashMap::new(),
		}
	}

	fn add(&mut self, url: String, title: String, incognito: bool, block_autoplay: bool) -> usize {
		let id = next_tab_id();
		self.tabs.push(Tab {
			id,
			title,
			url,
			is_playing_audio: false,
			page_bytes: 0,
			page_time_ms: 0,
			incognito,
			block_autoplay,
			last_active_at: Instant::now(),
		});
		id
	}

	/// Register a new tab with the given URL, returns its id.
	pub fn open(&mut self, url: String) -> usize {
		let id = self.add(url, String::new(), false, false);
		self.switch(id);
		id
	}

	pub fn open_terminal_link(&mut self, url: String) -> usize {
		let id = self.open(url);
		self.pending_terminal_visits.insert(id);
		id
	}

	/// A superseded terminal tab keeps loading offscreen until its first visit.
	pub fn should_discard_superseded_tab(&self, visible_id: usize, superseded_id: usize) -> bool {
		visible_id != superseded_id && !self.pending_terminal_visits.contains(&superseded_id)
	}

	/// Register a new isolated (incognito) tab — its WebView gets its own
	/// non-persistent data store, and its navigations never touch history.
	pub fn open_incognito(&mut self, url: String) -> usize {
		let id = self.add(url, String::new(), true, false);
		self.switch(id);
		id
	}

	/// Register a new tab WITHOUT making it active — MCP navigation must
	/// never change which tab the user sees (is_active stays truthful for
	/// browser_get_tabs / browser_get_current_tab and the sidebar highlight).
	pub fn open_background(&mut self, url: String, incognito: bool, block_autoplay: bool) -> usize {
		let id = self.add(url, String::new(), incognito, block_autoplay);
		// First tab ever: something must be active.
		if self.active_id.is_none() {
			self.active_id = Some(id);
		}
		id
	}

	/// Register a new tab with a pre-filled title (used for session restore).
	pub fn open_with_title(&mut self, url: String, title: String, block_autoplay: bool) -> usize {
		let id = self.add(url, title, false, block_autoplay);
		self.switch(id);
		id
	}

	/// Open a tab moved here from another workspace. A private one stays private.
	pub fn adopt(&mut self, tab: &Tab) -> usize {
		let id = self.add(tab.url.clone(), tab.title.clone(), tab.incognito, tab.block_autoplay);
		self.switch(id);
		id
	}

	/// Close a tab by id. Clears active_id if the closed tab was active
	/// (caller picks the next tab via MRU).
	pub fn close(&mut self, id: usize) {
		if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
			self.tabs.remove(pos);
			self.playing_frames.remove(&id);
			self.pending_terminal_visits.remove(&id);
			if self.active_id == Some(id) {
				self.active_id = None;
			}
		}
	}

	/// Switch active tab
	pub fn switch(&mut self, id: usize) {
		if self.tabs.iter().any(|t| t.id == id) {
			// Stamp the outgoing tab so hibernation knows when it was last viewed
			if let Some(old_id) = self.active_id {
				if let Some(old_tab) = self.tabs.iter_mut().find(|t| t.id == old_id) {
					old_tab.last_active_at = Instant::now();
				}
			}
			self.active_id = Some(id);
		}
	}

	/// Update the title of a tab; backfills the most recent history entry for its URL.
	pub fn update_title(&mut self, id: usize, title: String) -> bool {
		let (incognito, url) = if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			tab.title = title.clone();
			(tab.incognito, tab.url.clone())
		} else {
			return false;
		};
		// Isolated tabs never backfill the shared history deque.
		if incognito {
			return false;
		}
		// Match the way visits are deduplicated: a trailing slash does
		// not make it a different history entry.
		let key = url.trim_end_matches('/');
		if let Some(entry) = self
			.history
			.iter_mut()
			.rev()
			.find(|e| e.url.trim_end_matches('/') == key)
		{
			entry.title = title;
			true
		} else {
			false
		}
	}

	/// Update the URL of a tab on navigation — upserts a history entry.
	/// If the URL already exists in history, increments its visit count and
	/// updates visited_at. Otherwise pushes a new entry. This keeps history
	/// deduplicated at write time so the deque never fills with duplicates.
	pub fn update_url(&mut self, id: usize, url: String) -> bool {
		if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			if tab.url == url {
				return false; // same URL re-fired (iframe, redirect) — skip
			}
			let record_visit = !tab.incognito
				&& url != "about:blank"
				&& !url.is_empty()
				&& !self.pending_terminal_visits.contains(&id);
			let title = std::mem::take(&mut tab.title);
			tab.url = url;
			tab.page_bytes = 0;
			tab.page_time_ms = 0;
			if record_visit {
				upsert_visit(&mut self.history, self.max_history, &tab.url, title);
			}
			return record_visit;
		}
		false
	}

	/// Record the first completed HTTP(S) load, even when its URL was pre-seeded.
	pub fn finish_terminal_link(&mut self, id: usize, url: &str) -> bool {
		if !self.pending_terminal_visits.contains(&id) || parse_web_url(url).is_none() {
			return false;
		}
		let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
			return false;
		};
		self.pending_terminal_visits.remove(&id);
		upsert_visit(&mut self.history, self.max_history, url, tab.title.clone());
		true
	}

	pub fn has_visited_host(&self, host: &str) -> bool {
		self.history
			.iter()
			.rev()
			.any(|entry| parse_web_url(&entry.url).is_some_and(|url| url.host_str() == Some(host)))
	}

	/// Points the tab at the URL that failed to load (a redirect target included),
	/// so the address bar and the saved session keep it while the error page shows.
	/// A failed load is not a visit: history is left alone.
	pub fn set_failed_url(&mut self, id: usize, url: String) {
		if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			tab.url = url;
			tab.title = String::new();
			tab.page_bytes = 0;
			tab.page_time_ms = 0;
		}
	}

	/// Points the tab back at the page it still shows, after a load that brought
	/// no other. It never left, so this is no visit.
	pub fn keep_page(&mut self, id: usize, url: String, title: String) {
		if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			tab.url = url;
			tab.title = title;
		}
	}

	/// Bump `last_active_at` to now — keeps the tab alive during hibernation scoring.
	/// Call when MCP tools operate on a background tab.
	pub fn touch(&mut self, id: usize) {
		if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			tab.last_active_at = Instant::now();
		}
	}

	pub fn blocks_autoplay(&self, id: usize) -> bool {
		self.tabs.iter().any(|t| t.id == id && t.block_autoplay)
	}

	pub fn active_id(&self) -> Option<usize> {
		self.active_id
	}

	pub fn active_tab(&self) -> Option<&Tab> {
		self.active_id.and_then(|id| self.tabs.iter().find(|t| t.id == id))
	}

	pub fn tabs(&self) -> &[Tab] {
		&self.tabs
	}

	/// Record one frame's audio playback state; returns whether the tab as a
	/// whole is now playing.
	pub fn set_frame_playing(&mut self, id: usize, frame: &str, playing: bool) -> bool {
		let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
			return false;
		};
		let frames = self.playing_frames.entry(id).or_default();
		if playing {
			frames.insert(frame.to_string());
		} else {
			frames.remove(frame);
		}
		tab.is_playing_audio = !frames.is_empty();
		tab.is_playing_audio
	}

	/// Forget every frame's playback state — the top document was replaced,
	/// taking its subframes with it.
	pub fn clear_playing(&mut self, id: usize) {
		self.playing_frames.remove(&id);
		if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			tab.is_playing_audio = false;
		}
	}

	/// Cache page load stats (transfer size + load time) for a tab.
	pub fn set_page_info(&mut self, id: usize, bytes: u64, time_ms: u64) {
		if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
			tab.page_bytes = bytes;
			tab.page_time_ms = time_ms;
		}
	}

	/// Remove all history entries matching the given URL.
	pub fn remove_history(&mut self, url: &str) -> bool {
		let normalized = url.trim_end_matches('/');
		let before = self.history.len();
		self.history.retain(|e| e.url.trim_end_matches('/') != normalized);
		self.history.len() != before
	}

	/// Seed history from persisted data (called once at startup, before the event loop).
	/// Persisted entries are the older baseline. Any live entries already in the deque
	/// (shouldn't exist at startup, but defensive) stay and are merged by URL.
	/// Duplicate URLs: live entry wins on visited_at, counts are summed.
	pub fn seed_history(&mut self, mut entries: Vec<HistoryEntry>) {
		// Merge any live entries (defensive — normally empty at startup)
		for live in self.history.drain(..) {
			let key = live.url.trim_end_matches('/');
			if let Some(existing) = entries.iter_mut().find(|e| e.url.trim_end_matches('/') == key) {
				// Live entry is newer — keep its visited_at, sum counts
				existing.visited_at = existing.visited_at.max(live.visited_at);
				existing.visit_count += live.visit_count;
			} else {
				entries.push(live);
			}
		}
		// Sort oldest-first so deque front = oldest, back = newest
		entries.sort_by_key(|e| e.visited_at);
		for e in entries {
			self.history.push_back(e);
		}
		// Trim to cap — oldest entries fall off the front
		while self.history.len() > self.max_history {
			self.history.pop_front();
		}
	}

	/// Add another browser's history in the room left under the cap. What is
	/// already here stays: an import never pushes the user's own history out,
	/// and a page both have keeps its record here. Of the pages that are new,
	/// the most recently visited go in. Returns how many were added.
	pub fn import_history(&mut self, entries: Vec<HistoryEntry>) -> usize {
		let mut known: HashSet<String> = self
			.history
			.iter()
			.map(|e| e.url.trim_end_matches('/').to_string())
			.collect();
		let mut fresh: Vec<HistoryEntry> = entries
			.into_iter()
			.filter(|e| known.insert(e.url.trim_end_matches('/').to_string()))
			.collect();
		fresh.sort_by_key(|e| std::cmp::Reverse(e.visited_at));
		fresh.truncate(self.max_history.saturating_sub(self.history.len()));
		let added = fresh.len();
		let mut merged: Vec<HistoryEntry> = self.history.drain(..).chain(fresh).collect();
		// Oldest first, as the deque is kept: front = oldest, back = newest.
		merged.sort_by_key(|e| e.visited_at);
		self.history.extend(merged);
		added
	}

	/// Ensure history is contiguous in memory. Call before `history()` when
	/// you also need other immutable borrows (e.g. `tabs()`).
	pub fn ensure_contiguous(&mut self) {
		self.history.make_contiguous();
	}

	pub fn history(&self) -> &[HistoryEntry] {
		// After ensure_contiguous (or when deque hasn't wrapped), first slice is everything
		let (a, b) = self.history.as_slices();
		debug_assert!(b.is_empty(), "call ensure_contiguous() first");
		a
	}
}

/// Parse the web URLs used for terminal navigation and its visited-host check.
pub fn parse_web_url(raw: &str) -> Option<Url> {
	let url = Url::parse(raw).ok()?;
	(matches!(url.scheme(), "http" | "https") && url.has_host()).then_some(url)
}

fn upsert_visit(history: &mut VecDeque<HistoryEntry>, max_history: usize, url: &str, title: String) {
	let now = unix_now();
	let key = url.trim_end_matches('/');
	if let Some(entry) = history.iter_mut().find(|e| e.url.trim_end_matches('/') == key) {
		entry.visited_at = now;
		entry.visit_count += 1;
		// Move to back so newest-first iteration works correctly.
		let updated = entry.clone();
		history.retain(|e| e.url.trim_end_matches('/') != key);
		history.push_back(updated);
	} else {
		history.push_back(HistoryEntry {
			title,
			url: url.to_string(),
			visited_at: now,
			visit_count: 1,
		});
		if history.len() > max_history {
			history.pop_front();
		}
	}
}

fn unix_now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_secs())
		.unwrap_or(0)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Hibernation and the tab limit take the tab left alone longest: the one
	/// just left must not look idle since it was opened.
	#[test]
	fn leaving_a_tab_counts_as_viewing_it_until_then() {
		type Leave = fn(&mut TabManager) -> usize;
		let ways: [Leave; 4] = [
			|tm| tm.open("https://new.example".into()),
			|tm| tm.open_incognito("https://new.example".into()),
			|tm| tm.open_with_title("https://new.example".into(), String::new(), false),
			|tm| {
				let id = tm.open_background("https://new.example".into(), false, false);
				tm.switch(id);
				id
			},
		];
		for leave in ways {
			let mut tm = TabManager::new(10);
			let read = tm.open("https://long-read.example".into());
			let opened = tm.tabs[0].last_active_at;
			std::thread::sleep(std::time::Duration::from_millis(2));
			let new = leave(&mut tm);
			assert_eq!(tm.active_id(), Some(new));
			assert_eq!(tm.tabs[0].id, read);
			assert!(tm.tabs[0].last_active_at > opened);
		}
		// A tab opened behind the one being read leaves nothing.
		let mut tm = TabManager::new(10);
		tm.open("https://long-read.example".into());
		let opened = tm.tabs[0].last_active_at;
		tm.open_background("https://behind.example".into(), false, false);
		assert_eq!(tm.tabs[0].last_active_at, opened);
	}

	#[test]
	fn terminal_links_survive_a_superseding_foreground_open() {
		let mut tm = TabManager::new(10);
		let visible = tm.open("about:blank".into());
		let url = "https://first.example/";
		let first = tm.open_terminal_link(url.into());
		let second = tm.open_terminal_link("https://second.example/".into());
		let ordinary = tm.open("https://ordinary.example/".into());

		assert!(!tm.should_discard_superseded_tab(visible, first));
		assert!(!tm.should_discard_superseded_tab(visible, second));
		assert!(!tm.should_discard_superseded_tab(visible, visible));
		assert!(tm.should_discard_superseded_tab(visible, ordinary));
		assert!(tm.finish_terminal_link(first, url));
		assert!(tm.has_visited_host("first.example"));
		assert!(!tm.has_visited_host("second.example"));
	}

	#[test]
	fn terminal_links_accept_only_http_urls_with_hosts() {
		for (raw, host) in [
			("HTTPS://ExAmPlE.COM:8443/path", "example.com"),
			("http://bücher.example/", "xn--bcher-kva.example"),
			("http://[::1]/", "[::1]"),
		] {
			assert_eq!(parse_web_url(raw).as_ref().and_then(Url::host_str), Some(host));
		}
		for raw in [
			"",
			"https://",
			"//example.com",
			"file:///tmp/page",
			"javascript:alert(1)",
			"mailto:a@example.com",
			"ftp://example.com/",
		] {
			assert!(parse_web_url(raw).is_none(), "{raw}");
		}
	}

	#[test]
	fn terminal_links_require_exact_normalized_history_host() {
		let mut tm = TabManager::new(10);
		let tab = tm.open("about:blank".into());
		tm.update_url(tab, "http://EXAMPLE.com:8080/visited".into());
		tm.update_url(tab, "ftp://ftp.example.org/".into());
		for (raw, known) in [
			("https://example.com/another", true),
			("https://example.com:443/", true),
			("https://www.example.com/", false),
			("https://notexample.com/", false),
			("https://example.com.evil.test/", false),
			("https://example.com@evil.test/", false),
			("https://ftp.example.org/", false),
		] {
			let url = parse_web_url(raw).unwrap();
			assert_eq!(tm.has_visited_host(url.host_str().unwrap()), known, "{raw}");
		}
	}

	#[test]
	fn terminal_links_record_preseeded_url_only_once_after_finish() {
		let mut tm = TabManager::new(10);
		let url = "https://example.com/";
		let tab = tm.open_terminal_link(url.into());
		assert!(!tm.update_url(tab, url.into()));
		assert!(!tm.has_visited_host("example.com"));
		assert!(tm.finish_terminal_link(tab, url));
		assert!(!tm.finish_terminal_link(tab, url));
		assert!(tm.has_visited_host("example.com"));
		assert_eq!(tm.history()[0].visit_count, 1);
	}

	#[test]
	fn terminal_links_record_the_successful_landing_url_not_failed_starts() {
		let mut tm = TabManager::new(10);
		let tab = tm.open_terminal_link("https://example.com/".into());
		let landing = "https://landing.example/";
		assert!(!tm.update_url(tab, landing.into()));
		tm.set_failed_url(tab, landing.into());
		assert!(!tm.finish_terminal_link(tab, "about:blank"));
		assert!(!tm.has_visited_host("example.com"));
		assert!(!tm.has_visited_host("landing.example"));
		assert!(tm.finish_terminal_link(tab, landing));
		assert_eq!(tm.history()[0].url, landing);
	}

	/// Two independent `TabManager`s (one per workspace) must never hand out
	/// the same tab id — several main.rs maps are still keyed by bare tab id
	/// at global scope, so a collision would silently corrupt state once a
	/// second workspace exists.
	#[test]
	fn tab_ids_are_unique_across_tab_managers() {
		let mut a = TabManager::new(100);
		let mut b = TabManager::new(100);
		let a1 = a.open("https://a1".into());
		let b1 = b.open("https://b1".into());
		let a2 = a.open_background("https://a2".into(), false, true);
		let b2 = b.open_with_title("https://b2".into(), "b2".into(), false);
		let ids = [a1, b1, a2, b2];
		for i in 0..ids.len() {
			for j in (i + 1)..ids.len() {
				assert_ne!(ids[i], ids[j], "duplicate tab id {} across workspaces", ids[i]);
			}
		}
	}

	#[test]
	fn autoplay_policy_is_per_tab_not_per_workspace_or_focus() {
		let mut tm = TabManager::new(10);
		let user = tm.open("user".into());
		let agent = tm.open_background("agent".into(), false, true);
		let ordinary_background = tm.open_background("mail link".into(), false, false);
		let private_popup = tm.open_background("popup".into(), true, tm.blocks_autoplay(agent));
		assert_eq!(tm.active_id(), Some(user));
		assert!(!tm.blocks_autoplay(user));
		assert!(!tm.blocks_autoplay(ordinary_background));
		tm.switch(agent);
		assert!(tm.blocks_autoplay(agent));
		assert!(tm.blocks_autoplay(private_popup));
		assert!(tm.tabs().iter().any(|t| t.id == private_popup && t.incognito));
		let restored = tm.open_with_title("agent".into(), String::new(), tm.blocks_autoplay(agent));
		assert!(tm.blocks_autoplay(restored));
	}

	/// Isolated tabs navigate normally but must never write history —
	/// no upserts on URL change, no title backfill.
	#[test]
	fn incognito_tabs_never_record_history() {
		let mut tm = TabManager::new(10);
		let id = tm.open_incognito("https://private.example".into());
		assert!(!tm.update_url(id, "https://private.example/page".into()));
		assert!(tm.history().is_empty());
		// The tab's own URL must still update (address bar shows it).
		assert_eq!(
			tm.tabs().iter().find(|t| t.id == id).unwrap().url,
			"https://private.example/page"
		);
		assert!(!tm.update_title(id, "Secret Page".into()));
		assert!(tm.history().is_empty());
	}

	#[test]
	fn a_moved_tab_keeps_being_private_and_gesture_bound() {
		let mut from = TabManager::new(10);
		let mut to = TabManager::new(10);
		for (incognito, block) in [(false, false), (false, true), (true, false), (true, true)] {
			let id = from.open_background("https://moved.example".into(), incognito, block);
			let tab = from.tabs().iter().find(|t| t.id == id).unwrap().clone();
			let new = to.adopt(&tab);
			let moved = to.active_tab().unwrap();
			assert_eq!(
				(moved.id, moved.incognito, moved.block_autoplay),
				(new, incognito, block)
			);
			assert_ne!(new, id);
			assert_eq!(to.update_url(new, "https://moved.example/next".into()), !incognito);
		}
	}

	fn visited(url: &str, visited_at: u64) -> HistoryEntry {
		HistoryEntry {
			title: String::new(),
			url: url.into(),
			visited_at,
			visit_count: 1,
		}
	}

	#[test]
	fn imported_history_fills_the_free_room_and_never_replaces_own_records() {
		let mut tm = TabManager::new(4);
		tm.seed_history(vec![
			visited("https://own.example/", 50),
			visited("https://recent.example", 90),
		]);
		let kept = tm.import_history(vec![
			visited("https://own.example", 99),
			visited("https://imported-new.example", 70),
			visited("https://imported-old.example", 10),
			visited("https://imported-mid.example", 60),
		]);
		assert_eq!(kept, 2);
		tm.ensure_contiguous();
		let urls: Vec<&str> = tm.history().iter().map(|e| e.url.as_str()).collect();
		// Two own pages leave room for two: the newest of the three new ones.
		// own.example keeps its place and its visit time of 50, not 99.
		assert_eq!(
			urls,
			[
				"https://own.example/",
				"https://imported-mid.example",
				"https://imported-new.example",
				"https://recent.example"
			]
		);
		assert_eq!(tm.history()[0].visited_at, 50);
		// A full history takes nothing more.
		assert_eq!(tm.import_history(vec![visited("https://late.example", 95)]), 0);
		assert_eq!(tm.history().len(), 4);
	}

	#[test]
	fn history_title_backfill_ignores_a_trailing_slash() {
		let mut tm = TabManager::new(10);
		let tab = tm.open("about:blank".into());
		assert!(tm.update_url(tab, "https://a.example/".into()));
		assert!(tm.update_title(tab, "First".into()));
		// A revisit without the slash is the same history entry, so the
		// new title must still land on it.
		assert!(tm.update_url(tab, "https://a.example".into()));
		assert_eq!(tm.history().len(), 1);
		assert!(tm.update_title(tab, "Second".into()));
		assert_eq!(tm.history()[0].title, "Second");
		// And back the other way.
		assert!(tm.update_url(tab, "https://a.example/".into()));
		assert!(tm.update_title(tab, "Third".into()));
		assert_eq!(tm.history()[0].title, "Third");
	}
}
