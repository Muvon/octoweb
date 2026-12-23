//! Configurable global keybindings.
//!
//! Single source of truth for every remappable global shortcut. The NSEvent
//! monitor in `main.rs` looks up `(modifiers, keycode) -> Action` against a
//! [`Keymap`] built from compiled-in defaults overlaid with the user's saved
//! overrides (`~/.config/octoweb/keybindings.json`). Remapping rebuilds the
//! keymap in place so changes apply on the very next keystroke — no restart.
//!
//! ## Representation
//! A chord is a set of modifier flags plus one physical key, serialized as a
//! canonical string like `"cmd+shift+p"`. The key half is a stable *token*
//! (e.g. `p`, `slash`, `comma`, `return`) — physical-position based, so it maps
//! cleanly to both a macOS virtual keycode (for native matching) and the JS
//! `KeyboardEvent.code` the settings UI records.
//!
//! Quickslot digits (⌘1–⌘9 / ⌘⇧1–⌘⇧9) and the contextual Esc-closes-find-bar
//! are intentionally NOT here — they're a fixed positional family handled as a
//! fallback in the monitor.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

// ── Modifier bitset ─────────────────────────────────────────────────────────
pub const MOD_CMD: u8 = 1 << 0;
pub const MOD_CTRL: u8 = 1 << 1;
pub const MOD_OPT: u8 = 1 << 2;
pub const MOD_SHIFT: u8 = 1 << 3;

/// A remappable global action. The identity that survives remapping — distinct
/// from `AppEvent` so context-dependent dispatch (sidebar vs tab, find vs
/// navigation) stays in one place in `main.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
	CommandPalette,
	Sidebar,
	SidebarFullscreen,
	InlineEdit,
	UrlEdit,
	DevTools,
	Settings,
	Shortcuts,
	NewSession,
	CloseTab,
	Quit,
	PrevTab,
	NextTab,
	ScrollDown,
	ScrollUp,
	ScrollTop,
	ScrollBottom,
	Reload,
	HardReload,
	Screenshot,
	ScreenshotFull,
	ZoomIn,
	ZoomOut,
	ZoomReset,
	Find,
	Fullscreen,
	TogglePin,
	ToggleWorkspaces,
	MoveTab,
	FollowLink,
	ReopenTab,
	Back,
	Forward,
	NewTab,
	StopLoad,
	AskSelection,
	CopyLink,
	CopyLinkMarkdown,
	SaveLater,
	Terminal,
	Notes,
	Tasks,
	NoteCapture,
	Inbox,
	Calendar,
	JoinMeeting,
	SplitLeft,
	SplitDown,
	SplitUp,
	SplitRight,
}

/// `(action, stable id, human label, group, default chord)`.
/// Order here is the display order in the settings panel and help overlay.
const ACTION_TABLE: &[(Action, &str, &str, &str, &str)] = &[
	// Tabs & navigation
	(
		Action::CloseTab,
		"close_tab",
		"Close tab / session / terminal",
		"Tabs & Navigation",
		"cmd+w",
	),
	(
		Action::NewSession,
		"new_session",
		"New AI session / terminal",
		"Tabs & Navigation",
		"cmd+t",
	),
	(
		Action::PrevTab,
		"prev_tab",
		"Previous tab",
		"Tabs & Navigation",
		"ctrl+p",
	),
	(Action::NextTab, "next_tab", "Next tab", "Tabs & Navigation", "ctrl+n"),
	(Action::Reload, "reload", "Reload page", "Tabs & Navigation", "cmd+r"),
	(
		Action::HardReload,
		"hard_reload",
		"Hard reload (bypass cache)",
		"Tabs & Navigation",
		"cmd+shift+r",
	),
	(
		Action::Back,
		"back",
		"Back / previous terminal split",
		"Tabs & Navigation",
		"cmd+bracketleft",
	),
	(
		Action::Forward,
		"forward",
		"Forward / next terminal split",
		"Tabs & Navigation",
		"cmd+bracketright",
	),
	(Action::NewTab, "new_tab", "New tab", "Tabs & Navigation", "cmd+n"),
	(
		Action::StopLoad,
		"stop_load",
		"Stop loading",
		"Tabs & Navigation",
		"cmd+period",
	),
	(
		Action::UrlEdit,
		"url_edit",
		"Edit address",
		"Tabs & Navigation",
		"cmd+e",
	),
	// View
	(Action::ScrollDown, "scroll_down", "Scroll down", "View", "ctrl+d"),
	(Action::ScrollUp, "scroll_up", "Scroll up", "View", "ctrl+u"),
	(Action::ScrollTop, "scroll_top", "Scroll to top", "View", "ctrl+t"),
	(
		Action::ScrollBottom,
		"scroll_bottom",
		"Scroll to bottom",
		"View",
		"ctrl+b",
	),
	(Action::ZoomIn, "zoom_in", "Zoom in", "View", "cmd+equal"),
	(Action::ZoomOut, "zoom_out", "Zoom out", "View", "cmd+minus"),
	(Action::ZoomReset, "zoom_reset", "Reset zoom", "View", "cmd+0"),
	(
		Action::Fullscreen,
		"fullscreen",
		"Fullscreen window",
		"View",
		"cmd+return",
	),
	// Tools
	(Action::Find, "find", "Find in page", "Tools", "cmd+f"),
	(
		Action::CopyLink,
		"copy_link",
		"Copy URL, or selection with URL",
		"Tools",
		"cmd+shift+c",
	),
	(
		Action::CopyLinkMarkdown,
		"copy_link_md",
		"Copy as markdown: selection quote, or whole page",
		"Tools",
		"cmd+opt+c",
	),
	(
		Action::SaveLater,
		"save_later",
		"Save for later / remove",
		"Tools",
		"cmd+shift+l",
	),
	(
		Action::Screenshot,
		"screenshot",
		"Screenshot viewport",
		"Tools",
		"cmd+s",
	),
	(
		Action::ScreenshotFull,
		"screenshot_full",
		"Full-page screenshot",
		"Tools",
		"cmd+shift+s",
	),
	(Action::DevTools, "devtools", "Toggle DevTools", "Tools", "cmd+opt+i"),
	// AI & panels
	(
		Action::CommandPalette,
		"command_palette",
		"Command palette",
		"AI & Panels",
		"cmd+shift+p",
	),
	(
		Action::Sidebar,
		"sidebar",
		"Toggle AI sidebar",
		"AI & Panels",
		"cmd+shift+a",
	),
	(
		Action::SidebarFullscreen,
		"sidebar_fullscreen",
		"Fullscreen AI sidebar / terminal",
		"AI & Panels",
		"cmd+shift+return",
	),
	(
		Action::InlineEdit,
		"inline_edit",
		"AI edit selection",
		"AI & Panels",
		"cmd+shift+e",
	),
	(
		Action::AskSelection,
		"ask_selection",
		"Ask AI about selection",
		"AI & Panels",
		"cmd+shift+k",
	),
	// App
	(Action::Shortcuts, "shortcuts", "Keyboard shortcuts", "App", "cmd+slash"),
	(Action::Settings, "settings", "Settings", "App", "cmd+comma"),
	(Action::Quit, "quit", "Quit", "App", "cmd+q"),
	(
		Action::TogglePin,
		"toggle_pin",
		"Pin/unpin tab",
		"Tabs & Navigation",
		"cmd+shift+n",
	),
	(
		Action::ToggleWorkspaces,
		"toggle_workspaces",
		"Workspaces",
		"Tabs & Navigation",
		"cmd+shift+o",
	),
	(
		Action::MoveTab,
		"move_tab",
		"Move tab to workspace",
		"Tabs & Navigation",
		"cmd+shift+m",
	),
	(
		Action::ReopenTab,
		"reopen_tab",
		"Reopen closed tab / session",
		"Tabs & Navigation",
		"cmd+shift+t",
	),
	(
		Action::FollowLink,
		"follow_link",
		"Follow link on page",
		"Tools",
		"cmd+shift+f",
	),
	(
		Action::Terminal,
		"terminal",
		"Toggle terminal",
		"Tools",
		"cmd+backquote",
	),
	(Action::Notes, "notes", "Toggle notes", "Tools", "cmd+shift+j"),
	(
		Action::Tasks,
		"tasks",
		"Add a task (notes' task list)",
		"Tools",
		"cmd+opt+t",
	),
	(
		Action::NoteCapture,
		"note_capture",
		"Capture page as task, or selection as quote, to notes",
		"Tools",
		"cmd+opt+j",
	),
	(
		Action::Inbox,
		"inbox",
		"Toggle inbox (mail)",
		"AI & Panels",
		"cmd+shift+i",
	),
	(
		Action::Calendar,
		"calendar",
		"Toggle calendar",
		"AI & Panels",
		"cmd+shift+g",
	),
	(
		Action::JoinMeeting,
		"join_meeting",
		"Join the current or next meeting (when there is one)",
		"AI & Panels",
		"cmd+j",
	),
	// Terminal. Matched by the terminal page, not dispatched from `main.rs`: with
	// one pane there is no split to move to, and the key belongs to the shell.
	(
		Action::SplitLeft,
		"split_left",
		"Terminal split to the left",
		"Terminal",
		"opt+h",
	),
	(
		Action::SplitDown,
		"split_down",
		"Terminal split below",
		"Terminal",
		"opt+j",
	),
	(Action::SplitUp, "split_up", "Terminal split above", "Terminal", "opt+k"),
	(
		Action::SplitRight,
		"split_right",
		"Terminal split to the right",
		"Terminal",
		"opt+l",
	),
];

impl Action {
	/// Every remappable action, in display order. Test-only: production code
	/// walks `ACTION_TABLE` directly.
	#[cfg(test)]
	pub fn all() -> Vec<Action> {
		ACTION_TABLE.iter().map(|e| e.0).collect()
	}

	pub fn id(self) -> &'static str {
		ACTION_TABLE.iter().find(|e| e.0 == self).map(|e| e.1).unwrap_or("")
	}
	pub fn label(self) -> &'static str {
		ACTION_TABLE.iter().find(|e| e.0 == self).map(|e| e.2).unwrap_or("")
	}
	pub fn default_chord(self) -> &'static str {
		ACTION_TABLE.iter().find(|e| e.0 == self).map(|e| e.4).unwrap_or("")
	}
	fn from_id(id: &str) -> Option<Action> {
		ACTION_TABLE.iter().find(|e| e.1 == id).map(|e| e.0)
	}
}

// ── Key token ⇄ macOS virtual keycode (kVK_* from HIToolbox/Events.h) ────────
// Physical-position based, ANSI layout. Used to translate stored tokens into the
// keycodes the NSEvent monitor sees. Also drives display-symbol rendering.
const TOKEN_KEYCODES: &[(&str, u16)] = &[
	("a", 0),
	("s", 1),
	("d", 2),
	("f", 3),
	("h", 4),
	("g", 5),
	("z", 6),
	("x", 7),
	("c", 8),
	("v", 9),
	("b", 11),
	("q", 12),
	("w", 13),
	("e", 14),
	("r", 15),
	("y", 16),
	("t", 17),
	("o", 31),
	("u", 32),
	("i", 34),
	("p", 35),
	("l", 37),
	("j", 38),
	("k", 40),
	("n", 45),
	("m", 46),
	("1", 18),
	("2", 19),
	("3", 20),
	("4", 21),
	("5", 23),
	("6", 22),
	("7", 26),
	("8", 28),
	("9", 25),
	("0", 29),
	("equal", 24),
	("minus", 27),
	("bracketright", 30),
	("bracketleft", 33),
	("quote", 39),
	("semicolon", 41),
	("backslash", 42),
	("comma", 43),
	("slash", 44),
	("period", 47),
	("backquote", 50),
	("return", 36),
	("tab", 48),
	("space", 49),
	("escape", 53),
	("left", 123),
	("right", 124),
	("down", 125),
	("up", 126),
	("f1", 122),
	("f2", 120),
	("f3", 99),
	("f4", 118),
	("f5", 96),
	("f6", 97),
	("f7", 98),
	("f8", 100),
	("f9", 101),
	("f10", 109),
	("f11", 103),
	("f12", 111),
	("home", 115),
	("end", 119),
	("pageup", 116),
	("pagedown", 121),
	("delete", 51),
	("forwarddelete", 117),
];

const ALSO_SHIFTED: u8 = MOD_CMD | MOD_SHIFT;

/// Stands for a key whose shortcuts another key has on this layout.
const NO_KEY: u16 = u16::MAX;

fn token_of(keycode: u16) -> Option<&'static str> {
	TOKEN_KEYCODES.iter().find(|e| e.1 == keycode).map(|e| e.0)
}

/// Where the keys that type a character are, against the US layout. The digit
/// row stays by position: a French one types its digits with ⇧ only. So does a
/// key whose character has no shortcut name (é, ü), unless the US key there is
/// elsewhere on this layout: ⌘W must not also sit on another key. Such a spare
/// key takes over a US key that cannot be typed any more, as / on a German
/// keyboard, which needs ⇧.
fn layout_moves(typed: impl Fn(u16) -> Option<String>) -> HashMap<u16, u16> {
	let character_keys = || {
		TOKEN_KEYCODES
			.iter()
			.filter(|(token, _)| {
				key_symbol(token).chars().count() == 1 && token.chars().all(|c| c.is_ascii_lowercase())
			})
			.filter(|(token, _)| key_symbol(token).is_ascii())
	};
	let types: HashMap<u16, u16> = character_keys()
		.filter_map(|&(_, from)| {
			let typed = typed(from)?.to_uppercase();
			let (_, to) = character_keys().find(|(token, _)| key_symbol(token) == typed)?;
			Some((from, *to))
		})
		.collect();
	let typeable = |key: u16| types.values().any(|&to| to == key);
	let mut lost = character_keys()
		.map(|&(_, key)| key)
		.filter(|key| types.contains_key(key) && !typeable(*key));
	character_keys()
		.filter_map(|&(_, from)| match types.get(&from) {
			Some(&to) => (to != from).then_some((from, to)),
			None => typeable(from).then(|| (from, lost.next().unwrap_or(NO_KEY))),
		})
		.collect()
}

fn token_to_keycode(token: &str) -> Option<u16> {
	TOKEN_KEYCODES.iter().find(|e| e.0 == token).map(|e| e.1)
}

/// Display symbol for a key token (e.g. `slash` -> `/`, `return` -> `↵`).
fn key_symbol(token: &str) -> String {
	match token {
		"return" => "↵".into(),
		"tab" => "⇥".into(),
		"space" => "Space".into(),
		"escape" => "Esc".into(),
		"left" => "←".into(),
		"right" => "→".into(),
		"up" => "↑".into(),
		"down" => "↓".into(),
		"home" => "↖".into(),
		"end" => "↘".into(),
		"pageup" => "⇞".into(),
		"pagedown" => "⇟".into(),
		"delete" => "⌫".into(),
		"forwarddelete" => "⌦".into(),
		"slash" => "/".into(),
		"comma" => ",".into(),
		"period" => ".".into(),
		"equal" => "=".into(),
		"minus" => "-".into(),
		"semicolon" => ";".into(),
		"quote" => "'".into(),
		"backslash" => "\\".into(),
		"bracketleft" => "[".into(),
		"bracketright" => "]".into(),
		"backquote" => "`".into(),
		t if t.len() == 1 => t.to_uppercase(),
		t => t.to_uppercase(),
	}
}

/// The character AppKit draws a menu item's key from. Letters are lowercase, as
/// an uppercase one would add ⇧; arrows and the like are its function-key codes.
fn menu_key_text(token: &str) -> String {
	const NS_F1: u32 = 0xF704;
	match token {
		"return" => "\r".into(),
		"tab" => "\t".into(),
		"space" => " ".into(),
		"escape" => "\u{1b}".into(),
		"delete" => "\u{8}".into(),
		"forwarddelete" => "\u{F728}".into(),
		"up" => "\u{F700}".into(),
		"down" => "\u{F701}".into(),
		"left" => "\u{F702}".into(),
		"right" => "\u{F703}".into(),
		"home" => "\u{F729}".into(),
		"end" => "\u{F72B}".into(),
		"pageup" => "\u{F72C}".into(),
		"pagedown" => "\u{F72D}".into(),
		_ => match token.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
			Some(n) => char::from_u32(NS_F1 + n - 1).map(String::from).unwrap_or_default(),
			None => key_symbol(token).to_lowercase(),
		},
	}
}

// ── Chord ───────────────────────────────────────────────────────────────────
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
	pub mods: u8,
	pub token: String,
}

impl Chord {
	/// Parse `"cmd+shift+p"`. Rejects unknown key tokens and chords with no
	/// modifier (a bare letter would shadow ordinary typing globally).
	pub fn parse(s: &str) -> Result<Chord, String> {
		let mut mods = 0u8;
		let mut token: Option<String> = None;
		for part in s.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()) {
			match part.as_str() {
				"cmd" | "meta" | "super" => mods |= MOD_CMD,
				"ctrl" | "control" => mods |= MOD_CTRL,
				"opt" | "alt" | "option" => mods |= MOD_OPT,
				"shift" => mods |= MOD_SHIFT,
				key => {
					if token_to_keycode(key).is_none() {
						return Err(format!("Unsupported key: {key}"));
					}
					if token.is_some() {
						return Err("Only one non-modifier key allowed".into());
					}
					token = Some(key.to_string());
				}
			}
		}
		let token = token.ok_or("Press a key, not just modifiers")?;
		if mods == 0 {
			return Err("Add at least one modifier (⌘ ⌃ ⌥ ⇧)".into());
		}
		Ok(Chord { mods, token })
	}

	fn keycode(&self) -> Option<u16> {
		token_to_keycode(&self.token)
	}

	/// The one spelling of this chord: modifiers in fixed order, then the key.
	fn canonical(&self) -> String {
		format!("{}{}", mod_prefix(self.mods), self.token)
	}

	/// Modifier + key symbols in Apple's canonical order (⌃⌥⇧⌘ then key).
	pub fn symbols(&self) -> Vec<String> {
		let mut v = Vec::new();
		if self.mods & MOD_CTRL != 0 {
			v.push("⌃".into());
		}
		if self.mods & MOD_OPT != 0 {
			v.push("⌥".into());
		}
		if self.mods & MOD_SHIFT != 0 {
			v.push("⇧".into());
		}
		if self.mods & MOD_CMD != 0 {
			v.push("⌘".into());
		}
		v.push(key_symbol(&self.token));
		v
	}
}

// ── Keymap ────────────────────────────────────────────────────────────────—
/// Live, mutable binding state. Holds user overrides (action id -> chord string)
/// and a derived `(mods, keycode) -> Action` lookup table rebuilt on every edit.
pub struct Keymap {
	overrides: HashMap<String, String>,
	lookup: HashMap<(u8, u16), Action>,
	/// Keys the keyboard layout moves: keycode -> the keycode its character has
	/// on the US layout. Empty on a US keyboard.
	layout: HashMap<u16, u16>,
}

impl Keymap {
	pub fn load() -> Keymap {
		let overrides = fs::read_to_string(path())
			.ok()
			.and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
			.unwrap_or_default();
		let mut km = Keymap {
			overrides,
			lookup: HashMap::new(),
			layout: HashMap::new(),
		};
		km.rebuild();
		km
	}

	/// Effective chord string for an action: override if present, else default.
	fn effective(&self, action: Action) -> String {
		self.overrides
			.get(action.id())
			.cloned()
			.unwrap_or_else(|| action.default_chord().to_string())
	}

	/// The key and modifiers a menu item shows for `action`.
	pub fn menu_key(&self, action: Action) -> Option<(String, u8)> {
		let chord = self.effective_chord(action)?;
		Some((menu_key_text(&chord.token), chord.mods))
	}

	fn effective_chord(&self, action: Action) -> Option<Chord> {
		Chord::parse(&self.effective(action)).ok()
	}

	fn rebuild(&mut self) {
		let mut lookup = HashMap::new();
		for &(action, ..) in ACTION_TABLE {
			if let Some(chord) = self.effective_chord(action) {
				if let Some(kc) = chord.keycode() {
					// First writer wins, keeping defaults stable if an override
					// somehow collides (set-time validation normally prevents it).
					lookup.entry((chord.mods, kc)).or_insert(action);
				}
			}
		}
		self.lookup = lookup;
	}

	/// O(1) match for the NSEvent monitor.
	pub fn lookup(&self, mods: u8, keycode: u16) -> Option<Action> {
		let key = self.on_layout(keycode);
		self.bound(mods, key).or_else(|| {
			// What the menu shows as ⌘+ is typed with ⇧, and every browser edits
			// the address on ⌘L. Either gives way to a binding of the user's.
			match (mods, token_of(key)?) {
				(ALSO_SHIFTED, "equal") => self.bound(MOD_CMD, key),
				(MOD_CMD, "l") => Some(Action::UrlEdit),
				_ => None,
			}
		})
	}

	/// The key at `keycode` by what it types: ⌘Q is the key that says Q, also
	/// where that is not the US position (A, on a French keyboard).
	pub fn on_layout(&self, keycode: u16) -> u16 {
		self.layout.get(&keycode).copied().unwrap_or(keycode)
	}

	/// Follow the keyboard layout in use. `typed` is what the key at a keycode
	/// types with ⌘ held. Returns whether any key moved.
	pub fn set_layout(&mut self, typed: impl Fn(u16) -> Option<String>) -> bool {
		let layout = layout_moves(typed);
		let changed = layout != self.layout;
		self.layout = layout;
		changed
	}

	fn bound(&self, mods: u8, keycode: u16) -> Option<Action> {
		self.lookup.get(&(mods, keycode)).copied()
	}

	/// The action currently bound to `chord`, if any (for conflict detection).
	fn action_for_chord(&self, chord: &Chord) -> Option<Action> {
		chord.keycode().and_then(|kc| self.bound(chord.mods, kc))
	}

	/// Rebind `action` to `chord_str`. Rejects unparseable chords and chords
	/// already owned by a different action. On success rebuilds + persists.
	pub fn rebind(&mut self, action_id: &str, chord_str: &str) -> Result<(), String> {
		let action = Action::from_id(action_id).ok_or("Unknown action")?;
		let chord = Chord::parse(chord_str)?;
		if let Some(other) = self.action_for_chord(&chord) {
			if other != action {
				return Err(format!("Already used by “{}”", other.label()));
			}
		}
		let canonical = chord.canonical();
		// Rebinding back to the compiled-in default just clears the override, so
		// the action is reported as "default" (no reset affordance shown).
		if canonical == action.default_chord() {
			self.overrides.remove(action.id());
		} else {
			self.overrides.insert(action.id().to_string(), canonical);
		}
		self.rebuild();
		self.persist();
		Ok(())
	}

	/// Restore one action to its default. Rejects if the default chord is held
	/// by another action's override (rebind that one first).
	pub fn reset(&mut self, action_id: &str) -> Result<(), String> {
		let action = Action::from_id(action_id).ok_or("Unknown action")?;
		if let Ok(def) = Chord::parse(action.default_chord()) {
			if let Some(other) = self.action_for_chord(&def) {
				if other != action {
					return Err(format!("Default in use by “{}”", other.label()));
				}
			}
		}
		self.overrides.remove(action_id);
		self.rebuild();
		self.persist();
		Ok(())
	}

	pub fn reset_all(&mut self) {
		self.overrides.clear();
		self.rebuild();
		self.persist();
	}

	fn persist(&self) {
		let p = path();
		if let Some(parent) = p.parent() {
			let _ = fs::create_dir_all(parent);
		}
		match serde_json::to_string_pretty(&self.overrides) {
			Ok(s) => {
				if let Err(e) = crate::config::write_atomic(&p, &s) {
					tracing::warn!(error = %e, "Failed to write keybindings");
				}
			}
			Err(e) => tracing::warn!(error = %e, "Failed to serialize keybindings"),
		}
	}

	/// Per-action binding data for the settings panel and help overlay.
	/// `{ actions: [{id,label,group,chord,keys,is_default,default_keys}] }`
	pub fn ui_json(&self) -> serde_json::Value {
		let actions: Vec<serde_json::Value> = ACTION_TABLE
			.iter()
			.map(|&(action, id, label, group, default)| {
				let chord = self.effective_chord(action);
				let keys = chord.as_ref().map(Chord::symbols).unwrap_or_default();
				let default_keys = Chord::parse(default).map(|c| c.symbols()).unwrap_or_default();
				let is_default = !self.overrides.contains_key(id);
				serde_json::json!({
					"id": id,
					"label": label,
					"group": group,
					"chord": chord.map(|c| c.canonical()),
					"keys": keys,
					"is_default": is_default,
					"default_keys": default_keys,
				})
			})
			.collect();
		// For the pages that read chords themselves: key position -> key.
		let layout: HashMap<&str, Option<&str>> = self
			.layout
			.iter()
			.filter_map(|(&from, &to)| Some((token_of(from)?, token_of(to))))
			.collect();
		serde_json::json!({ "actions": actions, "layout": layout })
	}
}

/// Canonical modifier prefix in fixed order (`cmd+ctrl+opt+shift+`).
fn mod_prefix(mods: u8) -> String {
	let mut s = String::new();
	if mods & MOD_CMD != 0 {
		s.push_str("cmd+");
	}
	if mods & MOD_CTRL != 0 {
		s.push_str("ctrl+");
	}
	if mods & MOD_OPT != 0 {
		s.push_str("opt+");
	}
	if mods & MOD_SHIFT != 0 {
		s.push_str("shift+");
	}
	s
}

fn path() -> PathBuf {
	crate::config::base_dir().join("octoweb").join("keybindings.json")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn function_and_navigation_keys_parse() {
		assert_eq!(Chord::parse("cmd+f5").unwrap().symbols(), ["⌘", "F5"]);
		assert_eq!(Chord::parse("ctrl+pagedown").unwrap().symbols(), ["⌃", "⇟"]);
		assert_eq!(Chord::parse("cmd+p").unwrap().symbols(), ["⌘", "P"]);
	}

	/// A keymap on a layout given as (US key, what it types) where they differ.
	fn on_keyboard(moved: &[(&str, &str)]) -> Keymap {
		let mut km = Keymap {
			overrides: HashMap::new(),
			lookup: HashMap::new(),
			layout: HashMap::new(),
		};
		km.rebuild();
		km.set_layout(|keycode| {
			let token = token_of(keycode)?;
			let typed = moved
				.iter()
				.find(|(key, _)| *key == token)
				.map(|(_, typed)| typed.to_string());
			Some(typed.unwrap_or_else(|| key_symbol(token).to_lowercase()))
		});
		km
	}

	#[test]
	fn shortcuts_follow_the_letters_of_the_keyboard_layout() {
		let at = |km: &Keymap, mods: u8, key: &str| km.lookup(mods, token_to_keycode(key).unwrap());
		let us = on_keyboard(&[]);
		assert!(us.layout.is_empty());
		assert_eq!(at(&us, MOD_CMD, "q"), Some(Action::Quit));
		// A layout that reports nothing changes nothing.
		assert!(layout_moves(|_| None).is_empty());

		// What macOS reports for the French layout with ⌘ held.
		let french = on_keyboard(&[
			("a", "q"),
			("q", "a"),
			("z", "w"),
			("w", "z"),
			("m", ","),
			("semicolon", "m"),
			("comma", ";"),
			("period", ":"),
			("slash", "="),
			("equal", "-"),
			("minus", ")"),
			("bracketright", "$"),
			("bracketleft", "^"),
			("quote", "ù"),
			("backslash", "`"),
			("backquote", "<"),
		]);
		assert_eq!(at(&french, MOD_CMD, "q"), None, "⌘A selects all, it does not quit");
		assert_eq!(at(&french, MOD_CMD, "a"), Some(Action::Quit));
		assert_eq!(at(&french, MOD_CMD, "w"), None, "⌘Z undoes, it does not close the tab");
		assert_eq!(at(&french, MOD_CMD, "z"), Some(Action::CloseTab));
		assert_eq!(at(&french, MOD_CMD, "m"), Some(Action::Settings), "⌘,");
		assert_eq!(at(&french, MOD_CMD, "minus"), None, "- is on another key");
		assert_eq!(at(&french, MOD_CMD, "equal"), Some(Action::ZoomOut));
		assert_eq!(
			at(&french, MOD_CMD, "bracketleft"),
			Some(Action::Back),
			"no key types [: by position"
		);
		assert_eq!(
			at(&french, MOD_CMD, "0"),
			Some(Action::ZoomReset),
			"digits stay by position"
		);

		let dvorak = on_keyboard(&[
			("period", "v"),
			("quote", "-"),
			("q", "'"),
			("x", "q"),
			("e", "."),
			("minus", "["),
		]);
		assert_eq!(at(&dvorak, MOD_CMD, "period"), None, "⌘V pastes");
		assert_eq!(at(&dvorak, MOD_CMD, "x"), Some(Action::Quit));
		assert_eq!(at(&dvorak, MOD_CMD, "q"), None);
	}

	#[test]
	fn a_layout_change_is_reported_once() {
		let mut km = on_keyboard(&[]);
		let us = |keycode| Some(key_symbol(token_of(keycode)?).to_lowercase());
		assert!(!km.set_layout(us), "US to US, or to Russian with ⌘ held");
		let swapped = |keycode| match token_of(keycode)? {
			"y" => Some("z".to_string()),
			"z" => Some("y".to_string()),
			_ => us(keycode),
		};
		assert!(km.set_layout(swapped));
		assert!(!km.set_layout(swapped));
		assert!(km.set_layout(us));
	}

	#[test]
	fn every_shortcut_has_a_key_on_every_layout() {
		// ⌘/ is the default that / needing ⇧ would leave without a key.
		let german = on_keyboard(&[
			("y", "z"),
			("z", "y"),
			("equal", "´"),
			("minus", "ß"),
			("bracketright", "+"),
			("bracketleft", "ü"),
			("quote", "ä"),
			("semicolon", "ö"),
			("backslash", "#"),
			("slash", "-"),
			("backquote", "<"),
		]);
		let french = on_keyboard(&[
			("a", "q"),
			("q", "a"),
			("z", "w"),
			("w", "z"),
			("m", ","),
			("semicolon", "m"),
			("comma", ";"),
			("period", ":"),
			("slash", "="),
			("equal", "-"),
			("minus", ")"),
			("bracketright", "$"),
			("bracketleft", "^"),
			("quote", "ù"),
			("backslash", "`"),
			("backquote", "<"),
		]);
		for (name, km) in [("US", on_keyboard(&[])), ("German", german), ("French", french)] {
			for (mods, key) in km.lookup.keys() {
				let reachable = TOKEN_KEYCODES.iter().any(|&(_, at)| km.on_layout(at) == *key);
				assert!(reachable, "{name}: no key for {mods} {:?}", token_of(*key));
			}
		}
	}

	#[test]
	fn recording_pages_get_the_layout() {
		assert_eq!(on_keyboard(&[]).ui_json()["layout"], serde_json::json!({}));
		let german = on_keyboard(&[("y", "z"), ("z", "y"), ("minus", "ß"), ("slash", "-")]);
		assert_eq!(
			german.ui_json()["layout"],
			serde_json::json!({ "y": "z", "z": "y", "slash": "minus", "minus": "slash" })
		);
	}

	#[test]
	fn usual_browser_keys_work_until_they_are_bound() {
		let mut km = on_keyboard(&[]);
		let key = |token: &str| token_to_keycode(token).unwrap();
		let shifted = MOD_CMD | MOD_SHIFT;
		assert_eq!(km.lookup(shifted, key("equal")), Some(Action::ZoomIn));
		assert_eq!(km.lookup(shifted, key("minus")), None);
		assert_eq!(km.lookup(MOD_CMD, key("l")), Some(Action::UrlEdit));
		assert_eq!(km.lookup(shifted, key("l")), Some(Action::SaveLater));
		km.overrides.insert("reload".into(), "cmd+l".into());
		km.rebuild();
		assert_eq!(km.lookup(MOD_CMD, key("l")), Some(Action::Reload));
	}

	#[test]
	fn every_key_has_a_menu_character() {
		for (token, _) in TOKEN_KEYCODES {
			let text = menu_key_text(token);
			assert_eq!(text.chars().count(), 1, "{token} shows as {text:?}");
			assert_eq!(text, text.to_lowercase(), "{token} would add a shift");
		}
		assert_eq!(menu_key_text("f"), "f");
		assert_eq!(menu_key_text("f1"), "\u{F704}");
		assert_eq!(menu_key_text("f12"), "\u{F70F}");
		assert_eq!(menu_key_text("backquote"), "`");
	}

	#[test]
	fn new_keys_have_the_expected_keycodes_and_symbols() {
		let expected: &[(&str, u16, &str)] = &[
			("f1", 122, "F1"),
			("f2", 120, "F2"),
			("f3", 99, "F3"),
			("f4", 118, "F4"),
			("f5", 96, "F5"),
			("f6", 97, "F6"),
			("f7", 98, "F7"),
			("f8", 100, "F8"),
			("f9", 101, "F9"),
			("f10", 109, "F10"),
			("f11", 103, "F11"),
			("f12", 111, "F12"),
			("home", 115, "↖"),
			("end", 119, "↘"),
			("pageup", 116, "⇞"),
			("pagedown", 121, "⇟"),
			("delete", 51, "⌫"),
			("forwarddelete", 117, "⌦"),
		];
		for (token, code, symbol) in expected {
			assert_eq!(token_to_keycode(token), Some(*code), "{token}");
			let chord = Chord::parse(&format!("cmd+{token}")).unwrap();
			assert_eq!(chord.symbols(), ["⌘", symbol], "{token}");
		}
	}

	#[test]
	fn split_keys_reach_the_terminal_page_as_chords_and_follow_overrides() {
		let mut km = Keymap {
			overrides: HashMap::from([("split_left".to_string(), "shift+cmd+left".to_string())]),
			lookup: HashMap::new(),
			layout: HashMap::new(),
		};
		km.rebuild();
		let ui = km.ui_json();
		let chord = |id: &str| {
			let actions = ui["actions"].as_array().unwrap();
			actions.iter().find(|a| a["id"] == id).unwrap()["chord"].clone()
		};
		assert_eq!(chord("split_left"), "cmd+shift+left");
		assert_eq!(chord("split_down"), "opt+j");
		assert_eq!(chord("split_up"), "opt+k");
		assert_eq!(chord("split_right"), "opt+l");
	}

	#[test]
	fn chord_still_needs_a_modifier() {
		assert!(Chord::parse("f5").is_err());
		assert!(Chord::parse("pagedown").is_err());
	}

	#[test]
	fn token_table_has_no_duplicates() {
		for (i, a) in TOKEN_KEYCODES.iter().enumerate() {
			for b in &TOKEN_KEYCODES[i + 1..] {
				assert_ne!(a.0, b.0, "duplicate token");
				assert_ne!(a.1, b.1, "duplicate keycode for {} and {}", a.0, b.0);
			}
		}
	}
}
