use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTab {
	pub url: String,
	#[serde(default)]
	pub title: String,
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub block_autoplay: bool,
}

/// One workspace's persisted tabs + identity. `data_store_id` is `None` for
/// the default workspace (WebKit's default persistent data store — keeps
/// existing user cookies across upgrade) and `Some([u8; 16])` for every
/// workspace created afterward (its own `WKWebsiteDataStore`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSession {
	pub id: String,
	pub name: String,
	pub color: String,
	#[serde(default)]
	pub data_store_id: Option<[u8; 16]>,
	/// Tabs — accepts both new `[{url, title}]` and legacy `["url"]` formats.
	#[serde(deserialize_with = "deserialize_tabs")]
	pub tabs: Vec<SessionTab>,
	#[serde(default)]
	pub active_tab_url: String,
}

impl WorkspaceSession {
	/// The address of the tab to open on. The active one is not among the saved
	/// tabs when it was private: then it is the first, never a blank window.
	pub fn tab_to_show(&self) -> Option<&str> {
		let active = self.tabs.iter().find(|t| t.url == self.active_tab_url);
		active.or(self.tabs.first()).map(|t| t.url.as_str())
	}
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SessionData {
	pub workspaces: Vec<WorkspaceSession>,
	pub active_workspace_id: String,
}

/// Pre-workspaces flat shape — only used to detect and migrate old session
/// files (no `workspaces` key) into a single "Default" workspace.
#[derive(Debug, Deserialize)]
struct LegacySessionData {
	#[serde(deserialize_with = "deserialize_tabs")]
	tabs: Vec<SessionTab>,
	active_url: String,
}

/// Write `contents` to a unique temp file beside `path`, then rename it over `path`;
/// the temp file is removed if either the write or the rename fails.
/// Atomic rename: a crash or kill mid-save leaves either the old file or the new one,
/// never a partial one.
/// Not durable across power loss: the data is not fsynced before the rename.
/// A symlink is written through: a rename onto it would replace the link and
/// leave the file it points to (a dotfiles repo, a notes vault) behind.
pub(crate) fn write_atomic(path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
	let target = fs::canonicalize(path);
	let path = target.as_deref().unwrap_or(path);
	static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
	let pid = std::process::id();
	let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
	let mut name = path
		.file_name()
		.ok_or_else(|| std::io::Error::other("path has no file name"))?
		.to_os_string();
	name.push(format!(".{pid}.{n}.tmp"));
	let tmp = path.with_file_name(name);

	let written = fs::write(&tmp, contents).and_then(|()| {
		// A file the user made private stays so.
		if let Ok(current) = fs::metadata(path) {
			fs::set_permissions(&tmp, current.permissions())?;
		}
		fs::rename(&tmp, path)
	});
	if let Err(e) = written {
		// Unique tmp names are never reused, so remove it or it is orphaned.
		let _ = fs::remove_file(&tmp);
		return Err(e);
	}
	Ok(())
}

pub fn save_session(workspaces: &[WorkspaceSession], active_workspace_id: &str) {
	let data = SessionData {
		workspaces: workspaces.to_vec(),
		active_workspace_id: active_workspace_id.to_string(),
	};
	let path = session_path();
	if let Some(parent) = path.parent() {
		let _ = fs::create_dir_all(parent);
	}
	match serde_json::to_string(&data) {
		Ok(s) => {
			if let Err(e) = write_atomic(&path, &s) {
				tracing::warn!(error = %e, "Failed to save session");
			}
		}
		Err(e) => tracing::warn!(error = %e, "Failed to serialize session"),
	}
}

/// Backward-compatible deserializer: accepts `["url"]` (legacy) or `[{url, title}]` (new).
fn deserialize_tabs<'de, D>(deserializer: D) -> Result<Vec<SessionTab>, D::Error>
where
	D: serde::Deserializer<'de>,
{
	#[derive(Deserialize)]
	#[serde(untagged)]
	enum TabOrString {
		Tab(SessionTab),
		Url(String),
	}

	let items: Vec<TabOrString> = Vec::deserialize(deserializer)?;
	Ok(items
		.into_iter()
		.map(|item| match item {
			TabOrString::Tab(t) => t,
			TabOrString::Url(url) => SessionTab {
				url,
				title: String::new(),
				block_autoplay: false,
			},
		})
		.collect())
}

/// A file's text. A damaged byte costs its character, not the whole file.
fn read_text(path: &Path) -> std::io::Result<String> {
	Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
}

pub fn load_session() -> Option<SessionData> {
	let path = session_path();
	let raw = read_text(&path).ok()?;
	if let Ok(data) = serde_json::from_str::<SessionData>(&raw) {
		return Some(data);
	}
	// Migration: old flat `{tabs, active_url}` shape has no `workspaces` key
	// and fails the parse above — wrap it into a single "Default" workspace
	// on the default persistent data store. Only migrates in memory; the
	// file itself is rewritten in the new shape on the next save_session().
	let legacy: LegacySessionData = match serde_json::from_str(&raw) {
		Ok(legacy) => legacy,
		Err(e) => {
			tracing::warn!(error = %e, "session file is damaged, kept aside");
			let _ = fs::rename(&path, path.with_extension("json.invalid"));
			return None;
		}
	};
	Some(SessionData {
		workspaces: vec![WorkspaceSession {
			id: "default".to_string(),
			name: "Default".to_string(),
			color: "#7C5CFF".to_string(),
			data_store_id: None,
			tabs: legacy.tabs,
			active_tab_url: legacy.active_url,
		}],
		active_workspace_id: "default".to_string(),
	})
}

/// Base directory for all persisted state (config, session, history, ...).
/// `OCTOWEB_CONFIG_DIR` overrides the platform default — lets isolated
/// instances run side-by-side (e2e test profile next to the daily browser).
pub fn base_dir() -> PathBuf {
	if let Ok(dir) = std::env::var("OCTOWEB_CONFIG_DIR") {
		if !dir.trim().is_empty() {
			return PathBuf::from(dir);
		}
	}
	dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp")))
}

fn session_path() -> PathBuf {
	base_dir().join("octoweb").join("session.json")
}

// ── Favicon cache ─────────────────────────────────────────────────────────────
// Maps domain (e.g. "github.com") → base64 data-URI ("data:image/png;base64,...")
// Persisted to disk so favicons are available instantly on next launch.

pub fn save_favicons(cache: &std::collections::HashMap<String, String>) {
	let path = favicons_path();
	if let Some(parent) = path.parent() {
		let _ = fs::create_dir_all(parent);
	}
	match serde_json::to_string(cache) {
		Ok(s) => {
			if let Err(e) = write_atomic(&path, &s) {
				tracing::warn!(error = %e, "Failed to save favicon cache");
			}
		}
		Err(e) => tracing::warn!(error = %e, "Failed to serialize favicon cache"),
	}
}

pub fn load_favicons() -> std::collections::HashMap<String, String> {
	let path = favicons_path();
	fs::read_to_string(&path)
		.ok()
		.and_then(|s| serde_json::from_str(&s).ok())
		.unwrap_or_default()
}

fn favicons_path() -> PathBuf {
	base_dir().join("octoweb").join("favicons.json")
}

// ── History persistence ────────────────────────────────────────────────────────
// Full browsing history (title, url, visited_at) persisted across sessions.
// Capped at max_history entries on load — oldest entries are dropped first.

pub fn save_history(entries: &[crate::browser::HistoryEntry]) {
	let path = history_path();
	if let Some(parent) = path.parent() {
		let _ = fs::create_dir_all(parent);
	}
	match serde_json::to_string(entries) {
		Ok(s) => {
			if let Err(e) = write_atomic(&path, &s) {
				tracing::warn!(error = %e, "Failed to write history");
			}
		}
		Err(e) => tracing::warn!(error = %e, "Failed to serialize history"),
	}
}

pub fn load_history() -> Vec<crate::browser::HistoryEntry> {
	let path = history_path();
	fs::read_to_string(&path)
		.ok()
		.and_then(|s| serde_json::from_str(&s).ok())
		.unwrap_or_default()
}

fn history_path() -> PathBuf {
	base_dir().join("octoweb").join("history.json")
}

// ── Prompt history persistence ────────────────────────────────────────────────
// Inline AI edit (⌘⇧E) prompt history — MRU-first Vec<String>.

pub fn save_prompt_history(entries: &[String]) {
	let path = prompt_history_path();
	if let Some(parent) = path.parent() {
		let _ = fs::create_dir_all(parent);
	}
	match serde_json::to_string(entries) {
		Ok(s) => {
			if let Err(e) = write_atomic(&path, &s) {
				tracing::warn!(error = %e, "Failed to write prompt history");
			}
		}
		Err(e) => tracing::warn!(error = %e, "Failed to serialize prompt history"),
	}
}

pub fn load_prompt_history() -> Vec<String> {
	let path = prompt_history_path();
	fs::read_to_string(&path)
		.ok()
		.and_then(|s| serde_json::from_str(&s).ok())
		.unwrap_or_default()
}

fn prompt_history_path() -> PathBuf {
	base_dir().join("octoweb").join("prompt_history.json")
}

// ── AI sidebar prompt history persistence ─────────────────────────────────────
// AI assistant sidebar prompt history — same MRU-first Vec<String> pattern.
// Shared across all ACP sessions: a global pool that seeds new sessions and
// receives every successfully submitted prompt regardless of which session
// produced it.

pub fn save_ai_prompt_history(entries: &[String]) {
	let path = ai_prompt_history_path();
	if let Some(parent) = path.parent() {
		let _ = fs::create_dir_all(parent);
	}
	match serde_json::to_string(entries) {
		Ok(s) => {
			if let Err(e) = write_atomic(&path, &s) {
				tracing::warn!(error = %e, "Failed to write AI prompt history");
			}
		}
		Err(e) => tracing::warn!(error = %e, "Failed to serialize AI prompt history"),
	}
}

pub fn load_ai_prompt_history() -> Vec<String> {
	let path = ai_prompt_history_path();
	fs::read_to_string(&path)
		.ok()
		.and_then(|s| serde_json::from_str(&s).ok())
		.unwrap_or_default()
}

fn ai_prompt_history_path() -> PathBuf {
	base_dir().join("octoweb").join("ai_prompt_history.json")
}

// ── ACP chat history persistence ──────────────────────────────────────────────
// Persists every assistant session (id, title, tag, optional ACP resume id) and
// its message log (user prompts, agent responses with their tool runs, errors)
// so the sidebar can be restored verbatim across browser restarts. Images
// pasted into a prompt are kept as files of their own (see `save_chat_image`)
// and tool input/output payloads are capped at persist time, so the history
// file stays small.

/// A tool's input or output, kept as the JSON text it is: nothing here looks
/// inside, and parsed it takes several times the memory over a long history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RawJson(Box<serde_json::value::RawValue>);

impl From<&serde_json::Value> for RawJson {
	fn from(value: &serde_json::Value) -> Self {
		Self(serde_json::value::to_raw_value(value).expect("a JSON value serializes"))
	}
}

impl PartialEq for RawJson {
	fn eq(&self, other: &Self) -> bool {
		self.0.get() == other.0.get()
	}
}

/// One tool run inside an agent turn. Persisted so the sidebar's steps group
/// can be rebuilt (and re-inspected) after a restart.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpToolRecord {
	pub kind: String,
	pub title: String,
	/// "completed" | "failed" | "running" (= interrupted by cancel/restart)
	pub status: String,
	#[serde(default)]
	pub duration_ms: u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub raw_input: Option<RawJson>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub locations: Vec<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub raw_output: Option<RawJson>,
	/// For a `code` call: the tool calls its script made, in call order, as
	/// summary rows. Absent when the script made none.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub script_calls: Option<Vec<ScriptCallSummary>>,
}

/// One tool call a `code` script made, as the sidebar shows it under the step:
/// the call and how it went. The call's own output is left out: a step's
/// `Output` is what the script printed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptCallSummary {
	/// The call's number in its script: the row's place among the others, and
	/// how its result finds it. Used only while the turn runs.
	#[serde(skip)]
	pub number: usize,
	pub server: String,
	pub tool: String,
	pub arguments: RawJson,
	/// `running`, `completed` or `failed`, as on `AcpToolRecord`.
	pub status: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AcpMessage {
	/// "user" | "agent" | "specialist" | "error" | "ui"
	pub role: String,
	/// Raw text. Markdown for agent, plain otherwise. For role="ui" this
	/// holds the envelope file id (so replay can rebuild the bubble).
	pub text: String,
	/// Unix epoch milliseconds at the time the message was committed.
	#[serde(default)]
	pub ts: u64,
	/// For role="ui": the full A2UI envelope body so we can re-render the
	/// surface bubble on cold-start. None for all other roles.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub a2ui: Option<serde_json::Value>,
	/// Tool runs of this agent turn (role="agent" only) — drives the steps
	/// group on replay. Empty for other roles.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub tools: Vec<AcpToolRecord>,
	/// Wall-clock duration of the whole turn in ms (role="agent" only).
	#[serde(default)]
	pub turn_ms: u64,
	/// Cost and token usage of this turn (role="agent" only), shown as the
	/// bubble's footer on replay.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub usage: Option<crate::agent::Usage>,
	/// The model's reasoning text for this turn, capped at persist time
	/// (role="agent" only).
	#[serde(default, skip_serializing_if = "String::is_empty")]
	pub thinking: String,
	/// Images pasted into this prompt (role="user" only), as file names in the
	/// chat image store.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub images: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpSessionSnapshot {
	pub id: u64,
	pub title: String,
	pub tag: String,
	/// Octomind session id reported by the agent on Connected. Reconnects and
	/// cold starts bind the same id on the shared server, which restores the
	/// conversation context. None if the agent never connected successfully.
	#[serde(default)]
	pub acp_session_id: Option<String>,
	#[serde(default)]
	pub messages: Vec<AcpMessage>,
	/// Session cost/token totals so far. None for chats saved before usage
	/// was tracked: the first cost frame after restore can't be split into a
	/// per-turn share.
	#[serde(default)]
	pub usage: Option<crate::agent::Usage>,
	/// Unix epoch milliseconds when the chat was closed; 0 while open. Tells a
	/// stale entry in the past-sessions list from the one the user clicked.
	#[serde(default)]
	pub closed_at: u64,
}

/// One workspace's ACP session history — session list + which one was
/// foreground, restored verbatim when that workspace becomes active again.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceAcpHistory {
	pub sessions: Vec<AcpSessionSnapshot>,
	/// Last-active session id. Restored as the foreground session.
	#[serde(default)]
	pub active_id: u64,
	/// Chats closed in this workspace, most recent last — ⌘⇧T in the sidebar
	/// reopens them. Persisted so an accidental close survives a restart.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub closed: Vec<AcpSessionSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AcpHistory {
	/// Keyed by `Workspace::id`.
	pub workspaces: std::collections::HashMap<String, WorkspaceAcpHistory>,
	/// Some chats could not be read and are kept aside on disk.
	#[serde(skip)]
	pub incomplete: bool,
}

impl AcpHistory {
	/// Gives every closed chat an id no other chat of its workspace has.
	/// Until closed ids counted when minting, a new chat could take a closed
	/// one's id. Assistant drafts are stored by id, so reopening that closed
	/// chat would take the open chat's draft with it. A shared id stays with
	/// the open chat, or else the newest closed one.
	pub fn separate_closed_ids(&mut self, mut mint: impl FnMut() -> u64) {
		for workspace in self.workspaces.values_mut() {
			let mut taken: std::collections::HashSet<u64> = workspace.sessions.iter().map(|s| s.id).collect();
			for closed in workspace.closed.iter_mut().rev() {
				if !taken.insert(closed.id) {
					closed.id = mint();
				}
			}
		}
	}
}

/// Pre-workspaces flat shape — only used to detect and migrate old
/// `acp_history.json` files (no `workspaces` key) into a single "default"
/// workspace slot, mirroring `config::load_session`'s migration.
#[derive(Debug, Deserialize)]
struct LegacyAcpHistory {
	sessions: Vec<AcpSessionSnapshot>,
	#[serde(default)]
	active_id: u64,
}

/// What to replace in one workspace's part of the history; `None` stays.
#[derive(Default)]
pub struct AcpHistoryUpdate {
	/// The open chats, with the id of the one in front.
	pub sessions: Option<(Vec<AcpSessionSnapshot>, u64)>,
	pub closed: Option<Vec<AcpSessionSnapshot>>,
}

pub fn save_acp_history(history: &AcpHistory) {
	if let Err(e) = ChatStore::of_profile().save(history) {
		tracing::warn!(error = %e, "Failed to write ACP history");
	}
}

pub fn update_acp_history(workspace_id: &str, update: &AcpHistoryUpdate) -> std::io::Result<()> {
	ChatStore::of_profile().update(workspace_id, update)
}

/// Delete the chats of a workspace the user deleted.
pub fn forget_acp_workspace(workspace_id: &str) {
	if let Err(e) = ChatStore::of_profile().forget(workspace_id) {
		tracing::warn!(error = %e, "Failed to delete a workspace's chats");
	}
}

pub fn load_acp_history() -> Option<AcpHistory> {
	ChatStore::of_profile().load()
}

/// Which chats a workspace has, as ids of its chat files.
#[derive(Serialize, Deserialize, Default)]
struct WorkspaceChats {
	sessions: Vec<u64>,
	#[serde(default)]
	active_id: u64,
	#[serde(default)]
	closed: Vec<u64>,
}

#[derive(Serialize, Deserialize, Default)]
struct ChatIndex {
	/// Keyed by `Workspace::id`. Sorted, so an unchanged index is not rewritten.
	workspaces: std::collections::BTreeMap<String, WorkspaceChats>,
}

/// The assistant chats on disk: `chats/<workspace>/<id>.json` is one chat, and
/// `chats/index.json` says which are open and closed, in order. A save writes the
/// chats that changed, then the index, then deletes the files it no longer names:
/// cut short anywhere, it leaves every chat in place.
struct ChatStore {
	dir: PathBuf,
	/// Where all chats were one file. Read once to fill the store, never written:
	/// it stays as a copy from that day.
	single_file: PathBuf,
}

/// Length and hash of what each chat file holds, to leave unchanged ones alone.
static CHAT_FILES_WRITTEN: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, (usize, u64)>>> =
	std::sync::Mutex::new(None);

fn content_mark(content: &str) -> (usize, u64) {
	use std::hash::{DefaultHasher, Hash, Hasher};
	let mut hasher = DefaultHasher::new();
	content.hash(&mut hasher);
	(content.len(), hasher.finish())
}

impl ChatStore {
	fn of_profile() -> Self {
		Self::at(&base_dir().join("octoweb"))
	}

	fn at(profile: &Path) -> Self {
		Self {
			dir: profile.join("chats"),
			single_file: profile.join("acp_history.json"),
		}
	}

	fn index_path(&self) -> PathBuf {
		self.dir.join("index.json")
	}

	fn chat_path(&self, workspace: &str, id: u64) -> PathBuf {
		self.dir.join(workspace).join(format!("{id}.json"))
	}

	/// `None` when nothing was stored yet. An error is a store that is there and
	/// cannot be read: nothing may be saved over it.
	fn index(&self) -> std::io::Result<Option<ChatIndex>> {
		let raw = match fs::read_to_string(self.index_path()) {
			Ok(raw) => raw,
			Err(e)
				if matches!(
					e.kind(),
					std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
				) =>
			{
				return Ok(None)
			}
			Err(e) => return Err(e),
		};
		match serde_json::from_str(&raw) {
			Ok(index) => Ok(Some(index)),
			Err(e) => {
				tracing::warn!(error = %e, "chat index is damaged, listing the chat files instead");
				self.index_from_files().map(Some)
			}
		}
	}

	/// The index as the chat files tell it. The order of the open ones is lost.
	fn index_from_files(&self) -> std::io::Result<ChatIndex> {
		let mut index = ChatIndex::default();
		let mut closed_at = std::collections::HashMap::new();
		for (workspace, id, _) in self.files()? {
			let Some(chat) = self.read_chat(&workspace, id) else {
				continue;
			};
			closed_at.insert((workspace.clone(), id), chat.closed_at);
			let chats = index.workspaces.entry(workspace).or_default();
			if chat.closed_at == 0 {
				chats.sessions.push(id);
			} else {
				chats.closed.push(id);
			}
		}
		for (workspace, chats) in &mut index.workspaces {
			chats.sessions.sort_unstable();
			chats.closed.sort_by_key(|id| closed_at[&(workspace.clone(), *id)]);
			chats.active_id = chats.sessions.last().copied().unwrap_or(0);
		}
		Ok(index)
	}

	/// Every chat file: its workspace, its id and where it is.
	fn files(&self) -> std::io::Result<Vec<(String, u64, PathBuf)>> {
		let mut found = Vec::new();
		for workspace in fs::read_dir(&self.dir)? {
			let workspace = workspace?;
			if !workspace.file_type()?.is_dir() {
				continue;
			}
			let Ok(name) = workspace.file_name().into_string() else {
				continue;
			};
			for file in fs::read_dir(workspace.path())? {
				let path = file?.path();
				let id = path
					.file_name()
					.and_then(|n| n.to_str())
					.and_then(|n| n.strip_suffix(".json"))
					.and_then(|n| n.parse().ok());
				if let Some(id) = id {
					found.push((name.clone(), id, path));
				}
			}
		}
		Ok(found)
	}

	/// A chat that cannot be read is set aside: the next save would delete it.
	fn read_chat(&self, workspace: &str, id: u64) -> Option<AcpSessionSnapshot> {
		let path = self.chat_path(workspace, id);
		let read = fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|raw| {
			let chat = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
			Ok((raw, chat))
		});
		match read {
			Ok((raw, chat)) => {
				CHAT_FILES_WRITTEN
					.lock()
					.unwrap()
					.get_or_insert_default()
					.insert(path, content_mark(&raw));
				Some(chat)
			}
			Err(e) => {
				tracing::warn!(error = %e, path = %path.display(), "chat could not be read");
				let _ = fs::rename(&path, path.with_extension("json.invalid"));
				None
			}
		}
	}

	/// Whether a damaged file is waiting to be repaired by hand.
	fn has_set_aside(&self) -> bool {
		let invalid = |path: PathBuf| path.extension().is_some_and(|e| e == "invalid");
		let folders = fs::read_dir(&self.dir).into_iter().flatten().flatten();
		self.single_file.with_extension("json.invalid").exists()
			|| folders
				.filter_map(|folder| fs::read_dir(folder.path()).ok())
				.any(|files| files.flatten().any(|file| invalid(file.path())))
	}

	fn load(&self) -> Option<AcpHistory> {
		let mut history = self.read()?;
		history.incomplete = self.has_set_aside();
		Some(history)
	}

	fn read(&self) -> Option<AcpHistory> {
		let index = match self.index() {
			Ok(Some(index)) => index,
			Ok(None) => {
				let raw = read_text(&self.single_file).ok()?;
				if parse_acp_history(&raw).is_none() {
					tracing::warn!("chat history is damaged, kept aside");
					let _ = fs::rename(&self.single_file, self.single_file.with_extension("json.invalid"));
					return None;
				}
				return match self.move_in(&raw) {
					Ok((history, _)) => Some(history),
					// Tried again at the next save; until then the file is there.
					Err(e) => {
						tracing::warn!(error = %e, "chats stay in one file");
						parse_acp_history(&raw)
					}
				};
			}
			Err(e) => {
				tracing::error!(error = %e, "chat index could not be read");
				return None;
			}
		};
		let read =
			|workspace: &str, ids: Vec<u64>| ids.into_iter().filter_map(|id| self.read_chat(workspace, id)).collect();
		let workspaces = index
			.workspaces
			.into_iter()
			.map(|(id, chats)| {
				let history = WorkspaceAcpHistory {
					sessions: read(&id, chats.sessions),
					active_id: chats.active_id,
					closed: read(&id, chats.closed),
				};
				(id, history)
			})
			.collect();
		Some(AcpHistory {
			workspaces,
			incomplete: false,
		})
	}

	/// Fill the store from the single file's content. The index comes last, once
	/// every chat has been read back: until then the single file is what counts.
	fn move_in(&self, raw: &str) -> std::io::Result<(AcpHistory, ChatIndex)> {
		let mut history = parse_acp_history(raw).ok_or_else(|| std::io::Error::other("the chat history is damaged"))?;
		let chats = |h: &AcpHistory| -> Vec<u64> {
			let all = h.workspaces.values().flat_map(|w| w.sessions.iter().chain(&w.closed));
			all.map(|c| c.id).collect()
		};
		// Two chats with one id would share a file.
		let mut last = chats(&history).into_iter().max().unwrap_or(0);
		history.separate_closed_ids(|| {
			last += 1;
			last
		});
		let index = self.write_chats(&history)?;
		for (workspace, stored) in &history.workspaces {
			for chat in stored.sessions.iter().chain(&stored.closed) {
				let on_disk = fs::read_to_string(self.chat_path(workspace, chat.id))?;
				if on_disk != serde_json::to_string(chat)? {
					return Err(std::io::Error::other(format!("chat {} reads back changed", chat.id)));
				}
			}
		}
		self.write_index(&index)?;
		tracing::info!(chats = chats(&history).len(), "chats moved to a file each");
		Ok((history, index))
	}

	/// Store the workspaces of `history`. One it does not have stays: only
	/// `forget` deletes, as the list of workspaces may have failed to load.
	fn save(&self, history: &AcpHistory) -> std::io::Result<()> {
		let mut index = self.index()?.unwrap_or_default();
		index.workspaces.extend(self.write_chats(history)?.workspaces);
		self.write_index(&index)
	}

	fn forget(&self, workspace: &str) -> std::io::Result<()> {
		let Some(mut index) = self.index()? else {
			return Ok(());
		};
		index.workspaces.remove(workspace);
		self.write_index(&index)?;
		// Only if empty: a chat set aside stays.
		let _ = fs::remove_dir(self.dir.join(workspace));
		Ok(())
	}

	fn update(&self, workspace: &str, update: &AcpHistoryUpdate) -> std::io::Result<()> {
		let mut index = match self.index()? {
			Some(index) => index,
			None => match read_text(&self.single_file) {
				Ok(raw) => self.move_in(&raw)?.1,
				Err(e) if e.kind() == std::io::ErrorKind::NotFound => ChatIndex::default(),
				Err(e) => return Err(e),
			},
		};
		let chats = index.workspaces.entry(workspace.to_string()).or_default();
		if let Some((sessions, active_id)) = &update.sessions {
			chats.sessions = self.write_all(workspace, sessions)?;
			chats.active_id = *active_id;
		}
		if let Some(closed) = &update.closed {
			chats.closed = self.write_all(workspace, closed)?;
		}
		self.write_index(&index)
	}

	fn write_chats(&self, history: &AcpHistory) -> std::io::Result<ChatIndex> {
		let mut index = ChatIndex::default();
		for (id, workspace) in &history.workspaces {
			let chats = WorkspaceChats {
				sessions: self.write_all(id, &workspace.sessions)?,
				active_id: workspace.active_id,
				closed: self.write_all(id, &workspace.closed)?,
			};
			index.workspaces.insert(id.clone(), chats);
		}
		Ok(index)
	}

	/// Store `chats` and return their ids.
	fn write_all(&self, workspace: &str, chats: &[AcpSessionSnapshot]) -> std::io::Result<Vec<u64>> {
		for chat in chats {
			write_changed(&self.chat_path(workspace, chat.id), &serde_json::to_string(chat)?)?;
		}
		Ok(chats.iter().map(|c| c.id).collect())
	}

	fn write_index(&self, index: &ChatIndex) -> std::io::Result<()> {
		if !write_changed(&self.index_path(), &serde_json::to_string(index)?)? {
			return Ok(());
		}
		for (workspace, id, path) in self.files()? {
			let named = |c: &WorkspaceChats| c.sessions.contains(&id) || c.closed.contains(&id);
			if !index.workspaces.get(&workspace).is_some_and(named) {
				fs::remove_file(&path)?;
				if let Some(written) = CHAT_FILES_WRITTEN.lock().unwrap().as_mut() {
					written.remove(&path);
				}
			}
		}
		Ok(())
	}
}

/// Write a chat file unless it holds `content` already. Returns whether it did.
fn write_changed(path: &Path, content: &str) -> std::io::Result<bool> {
	let mark = content_mark(content);
	let written = |of: &Path| CHAT_FILES_WRITTEN.lock().unwrap().as_ref()?.get(of).copied();
	// Another instance on this profile may have deleted it.
	if written(path) == Some(mark) && path.exists() {
		return Ok(false);
	}
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent)?;
	}
	write_atomic(path, content)?;
	CHAT_FILES_WRITTEN
		.lock()
		.unwrap()
		.get_or_insert_default()
		.insert(path.to_path_buf(), mark);
	Ok(true)
}

fn parse_acp_history(raw: &str) -> Option<AcpHistory> {
	let mut history = match serde_json::from_str::<AcpHistory>(raw) {
		Ok(h) => h,
		// Migration: old flat `{sessions, active_id}` shape has no `workspaces`
		// key and fails the parse above — wrap it under the "default" workspace.
		// Only migrates in memory; rewritten in the new shape on next save.
		Err(_) => {
			let legacy: LegacyAcpHistory = serde_json::from_str(raw).ok()?;
			let mut workspaces = std::collections::HashMap::new();
			workspaces.insert(
				"default".to_string(),
				WorkspaceAcpHistory {
					sessions: legacy.sessions,
					active_id: legacy.active_id,
					closed: Vec::new(),
				},
			);
			AcpHistory {
				workspaces,
				incomplete: false,
			}
		}
	};
	for workspace in history.workspaces.values_mut() {
		for snapshot in workspace.sessions.iter_mut().chain(workspace.closed.iter_mut()) {
			// The assistant was `octoweb:assistant`, then `octoweb:chief`; it is the
			// namespace's base agent `octoweb` now.
			if matches!(snapshot.tag.as_str(), "octoweb:assistant" | "octoweb:chief") {
				snapshot.tag = "octoweb".to_string();
			}
		}
	}
	Some(history)
}

// ── Chat images ───────────────────────────────────────────────────────────────
// Images pasted into an assistant prompt, one file each, so the prompt's bubble
// shows them again when the sidebar is rebuilt from history. The sidebar loads
// them through the `octoweb-img` scheme.

/// File extension and MIME type of each image kind stored as itself; any other
/// kind is stored as PNG, as the octomind media store does.
const CHAT_IMAGE_TYPES: [(&str, &str); 4] = [
	("png", "image/png"),
	("jpg", "image/jpeg"),
	("gif", "image/gif"),
	("webp", "image/webp"),
];

fn chat_images_dir() -> PathBuf {
	base_dir().join("octoweb").join("chat-images")
}

/// Store one pasted image (base64 data) and return its file name.
pub fn save_chat_image(data: &str, mime: &str) -> anyhow::Result<String> {
	use base64::Engine;
	let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
	let ext = CHAT_IMAGE_TYPES
		.iter()
		.find(|(_, m)| *m == mime)
		.map_or("png", |(e, _)| *e);
	let name = format!("{}.{ext}", crate::agent::random_hex());
	let dir = chat_images_dir();
	fs::create_dir_all(&dir)?;
	fs::write(dir.join(&name), bytes)?;
	Ok(name)
}

/// A stored chat image and its MIME type. Only a name `save_chat_image` could
/// have made is read, so a URL cannot reach a file outside the store.
pub fn read_chat_image(name: &str) -> Option<(Vec<u8>, &'static str)> {
	let (stem, ext) = name.split_once('.')?;
	if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
		return None;
	}
	let (_, mime) = CHAT_IMAGE_TYPES.iter().find(|(e, _)| *e == ext)?;
	let bytes = fs::read(chat_images_dir().join(name)).ok()?;
	Some((bytes, *mime))
}

/// Delete stored images no saved message names any more: their message fell
/// off the history cap, or their chat fell off the closed stack. Run before
/// the event loop starts, while no prompt can be storing a new image.
pub fn remove_unused_chat_images(history: &AcpHistory) {
	if history.incomplete {
		return;
	}
	let used: std::collections::HashSet<&str> = history
		.workspaces
		.values()
		.flat_map(|w| w.sessions.iter().chain(&w.closed))
		.flat_map(|s| &s.messages)
		.flat_map(|m| &m.images)
		.map(String::as_str)
		.collect();
	let Ok(entries) = fs::read_dir(chat_images_dir()) else {
		return;
	};
	for entry in entries.flatten() {
		if entry.file_name().to_str().is_some_and(|name| used.contains(name)) {
			continue;
		}
		if let Err(e) = fs::remove_file(entry.path()) {
			tracing::warn!(error = %e, path = %entry.path().display(), "could not remove unused chat image");
		}
	}
}

// ── Terminal panel persistence ───────────────────────────────────────────────────────
// Each workspace's terminal tabs and splits, as the panel reports them, plus
// every pane's working directory and recent output, so the next launch starts
// each pane's shell in its directory under its old output.
// `terminals/state.json` holds layouts and directories, `terminals/<pane>.log`
// each pane's output.

/// One terminal pane's shell as last seen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedShell {
	pub cwd: Option<PathBuf>,
	/// Raw terminal output, replayed into the pane.
	pub history: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedTerminals {
	/// Panel layout per `Workspace::id`.
	pub layouts: std::collections::HashMap<String, serde_json::Value>,
	/// Keyed by pane id.
	pub shells: std::collections::HashMap<u32, SavedShell>,
}

#[derive(Serialize, Deserialize)]
struct TerminalStateFile {
	layouts: std::collections::HashMap<String, serde_json::Value>,
	cwds: std::collections::HashMap<u32, PathBuf>,
}

pub fn save_terminals(saved: &SavedTerminals) {
	write_terminals(&terminals_dir(), saved);
}

pub fn load_terminals() -> SavedTerminals {
	read_terminals(&terminals_dir())
}

fn write_terminals(dir: &std::path::Path, saved: &SavedTerminals) {
	if let Err(e) = fs::create_dir_all(dir) {
		tracing::warn!(error = %e, "Failed to create the terminals dir");
		return;
	}
	for (id, shell) in &saved.shells {
		if let Err(e) = fs::write(dir.join(format!("{id}.log")), &shell.history) {
			tracing::warn!(error = %e, id, "Failed to write terminal output");
		}
	}
	// Output of panes closed since the last save.
	for (id, path) in terminal_logs(dir) {
		if !saved.shells.contains_key(&id) {
			let _ = fs::remove_file(path);
		}
	}
	let state = TerminalStateFile {
		layouts: saved.layouts.clone(),
		cwds: saved
			.shells
			.iter()
			.filter_map(|(id, shell)| Some((*id, shell.cwd.clone()?)))
			.collect(),
	};
	let path = dir.join("state.json");
	match serde_json::to_string(&state) {
		Ok(s) => {
			if let Err(e) = write_atomic(&path, &s) {
				tracing::warn!(error = %e, "Failed to write terminal state");
			}
		}
		Err(e) => tracing::warn!(error = %e, "Failed to serialize terminal state"),
	}
}

fn read_terminals(dir: &std::path::Path) -> SavedTerminals {
	let Some(state) = fs::read_to_string(dir.join("state.json"))
		.ok()
		.and_then(|s| serde_json::from_str::<TerminalStateFile>(&s).ok())
	else {
		return SavedTerminals::default();
	};
	let mut shells: std::collections::HashMap<u32, SavedShell> = state
		.cwds
		.into_iter()
		.map(|(id, cwd)| {
			let shell = SavedShell {
				cwd: Some(cwd),
				history: Vec::new(),
			};
			(id, shell)
		})
		.collect();
	for (id, path) in terminal_logs(dir) {
		match fs::read(&path) {
			Ok(history) => shells.entry(id).or_default().history = history,
			Err(e) => tracing::warn!(error = %e, id, "Failed to read terminal output"),
		}
	}
	SavedTerminals {
		layouts: state.layouts,
		shells,
	}
}

/// `<pane>.log` files in `dir`, by pane id.
fn terminal_logs(dir: &std::path::Path) -> Vec<(u32, PathBuf)> {
	let Ok(entries) = fs::read_dir(dir) else {
		return Vec::new();
	};
	entries
		.flatten()
		.map(|entry| entry.path())
		.filter(|path| path.extension().is_some_and(|ext| ext == "log"))
		.filter_map(|path| {
			let id = path.file_stem()?.to_str()?.parse::<u32>().ok()?;
			Some((id, path))
		})
		.collect()
}

fn terminals_dir() -> PathBuf {
	base_dir().join("octoweb").join("terminals")
}

/// How remote agents reach one workspace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceTunnel {
	/// Its port for the tunnel. Stays the same over restarts.
	pub port: u16,
	/// The user's own domain for it, as they typed it.
	pub domain: String,
	/// Start the tunnel for that domain with Octoweb. On from Start until Stop.
	pub on: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Config {
	/// URL to load on startup
	pub home_page: String,
	/// Search engine URL — `{}` is replaced with the encoded query
	pub search_engine: String,
	/// Max history entries to keep in memory
	pub max_history: usize,
	/// Initial window width
	pub window_width: u32,
	/// Initial window height
	pub window_height: u32,
	/// AI sidebar width in logical pixels
	#[serde(default = "default_sidebar_width")]
	pub sidebar_width: u32,
	/// Notes column width in logical pixels
	#[serde(default = "default_notes_width")]
	pub notes_width: u32,
	/// Terminal panel height in logical pixels
	#[serde(default = "default_terminal_height")]
	pub terminal_height: u32,
	/// Light, dark, or follow macOS — for the chrome and every page alike
	#[serde(default)]
	pub appearance: Appearance,
	/// The terminal panel follows `appearance`, or stays light or dark
	#[serde(default)]
	pub terminal_appearance: TerminalAppearance,
	/// ⌥ in the terminal sends Meta (ESC-prefixed keys) for the shell's word
	/// keys, rather than typing ⌥ characters such as ƒ
	#[serde(default = "default_terminal_option_as_meta")]
	pub terminal_option_as_meta: bool,
	/// Copy nonempty terminal selections to the system clipboard.
	#[serde(default)]
	pub terminal_copy_on_selection: bool,
	/// The sidebar's account card shows usage details, not just its row
	#[serde(default)]
	pub account_expanded: bool,
	/// ⌘⇧F link hints stay up through clicks, scrolling and page loads in
	/// their tab until the chord is pressed again.
	#[serde(default)]
	pub link_hints_sticky: bool,
	/// Auto-hide inline AI edit modal after submitting (show loading cursor instead)
	#[serde(default)]
	pub ai_edit_auto_hide: bool,
	/// Max prompt history entries to keep for inline AI edit (⌘⇧E)
	#[serde(default = "default_max_prompt_history")]
	pub max_prompt_history: usize,
	/// Max prompt history entries to keep for AI sidebar assistant
	#[serde(default = "default_max_ai_prompt_history")]
	pub max_ai_prompt_history: usize,
	/// Max persisted messages to keep per ACP chat session — older messages
	/// are dropped from disk (FIFO) once a session exceeds this cap.
	#[serde(default = "default_max_acp_session_messages")]
	pub max_acp_session_messages: usize,
	/// Enable proactive background learning from browsing history.
	///
	/// Off by default: it runs an agent that reads the user's open tabs, history
	/// and page text every 30 minutes and writes durable inferences about them.
	/// That is a reasonable thing to opt into and not a reasonable thing to have
	/// happen without being asked. Turn it on in Settings (⌘,).
	#[serde(default)]
	pub proactive_learning: bool,
	/// How often to run the learning agent, in minutes
	#[serde(default = "default_learning_interval")]
	pub learning_interval_min: u64,
	/// Use the legacy aggressive hibernation curve (sqrt scaling). When false
	/// (default) the modern-laptop friendly curve is used — tabs survive longer
	/// on 16 GB+ machines. Turn on for tight-RAM setups or eager reclamation.
	#[serde(default)]
	pub aggressive_hibernation: bool,
	/// Max open tabs. Least-recently-used tabs above the cap are closed
	/// automatically — their pages remain reachable via history. 0 disables.
	#[serde(default = "default_max_tabs")]
	pub max_tabs: usize,
	/// Days a "save for later" item stays in the queue before it drops out.
	/// Its page text remains searchable in page memory. 0 keeps items forever.
	#[serde(default = "default_later_days")]
	pub later_days: usize,
	/// Whether the first-run page has been shown. Internal flag.
	#[serde(default)]
	pub first_run_completed: bool,
	/// Whether the user was told once that macOS has notifications off. Internal flag.
	#[serde(default)]
	pub notification_hint_shown: bool,
	/// What agents connected through the MCP tunnel may use. They control the browser
	/// unless this is on; then they only get the tools that read.
	#[serde(default)]
	pub mcp_remote_read_only: bool,
	/// Share the workspace's mail with them
	#[serde(default)]
	pub mcp_remote_mail: bool,
	/// Share the workspace's calendars with them
	#[serde(default)]
	pub mcp_remote_calendar: bool,
	/// Share the workspace's tasks with them
	#[serde(default)]
	pub mcp_remote_tasks: bool,
	/// Let them upload files from this Mac to websites
	#[serde(default)]
	pub mcp_remote_uploads: bool,
	/// How remote agents reach each workspace, by workspace id
	#[serde(default)]
	pub mcp_tunnels: std::collections::BTreeMap<String, WorkspaceTunnel>,
	/// Hold back remote images in mail until allowed per message or sender.
	/// Off by default: mail renders as its sender designed it.
	#[serde(default)]
	pub mail_block_images: bool,
	/// Add the Octoweb footer when an outgoing message is queued.
	#[serde(default = "default_true")]
	pub mail_footer: bool,
	/// The few sounds the app makes: mail sent, done, AI draft ready, new
	/// Important mail. Off is silent mode.
	#[serde(default = "default_sounds")]
	pub sounds: bool,
	/// Mail AI features (summaries, drafts, brief, task extraction). Off until
	/// the user turns them on: mail text then goes to the configured agent.
	#[serde(default)]
	pub mail_ai: bool,
	/// One-line AI summaries of Important conversations as they arrive.
	#[serde(default)]
	pub mail_ai_summaries: bool,
	/// Ask the assistant for the daily brief each morning.
	#[serde(default)]
	pub mail_brief_morning: bool,
	/// Local date (`YYYY-MM-DD`) of the last morning brief. Internal.
	#[serde(default)]
	pub mail_brief_last: String,
	/// Minutes before a meeting its alert shows, with Join; 0 alerts at the
	/// start. `None` in Settings turns alerts off (stored as -1).
	#[serde(default = "default_calendar_alert_min")]
	pub calendar_alert_min: i32,
	/// Calendars (keys) the pane and alerts leave out.
	#[serde(default)]
	pub calendar_hidden: Vec<String>,
	/// Calendar (key) new events go to, the last one picked.
	#[serde(default)]
	pub calendar_default: String,
	/// Working hours shared availability is offered in, as minutes of the day.
	#[serde(default = "default_calendar_day_start")]
	pub calendar_day_start: u32,
	#[serde(default = "default_calendar_day_end")]
	pub calendar_day_end: u32,
	/// Subscribed calendars (ICS feeds, `webcal://`). A TOML array of tables:
	/// after every plain value.
	#[serde(default)]
	pub calendar_feeds: Vec<CalendarFeed>,
	/// Mail accounts (Settings → Mail). Before `proxies`: both are TOML
	/// arrays of tables, which must follow every plain value.
	#[serde(default)]
	pub mail_accounts: Vec<MailAccount>,
	/// Sites whose links, opened from another app, go to a set workspace
	/// (Settings → General → Links from other apps).
	#[serde(default)]
	pub link_routes: Vec<LinkRoute>,
	/// Per-site proxies (Settings → Proxies). Kept last: TOML emits it as
	/// `[[proxies]]` tables, which must follow every plain value.
	#[serde(default)]
	pub proxies: Vec<ProxyRule>,
}

/// The sites whose links open in one workspace when another app opens them.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct LinkRoute {
	/// `Workspace::id`.
	pub workspace: String,
	/// Domains or pasted URLs; each also covers its subdomains.
	pub sites: Vec<String>,
}

/// One proxy and the sites whose tabs go through it. See `site_proxy`.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ProxyRule {
	/// Random, assigned once by the settings UI. Seeds this proxy's
	/// WKWebsiteDataStore id and Keychain entry, so it never changes.
	pub id: [u8; 16],
	/// Label in Settings; empty shows the server instead.
	#[serde(default)]
	pub name: String,
	pub enabled: bool,
	pub kind: ProxyKind,
	/// SOCKS5/HTTP proxy host. Unused for SSH — the tunnel listens on 127.0.0.1.
	pub host: String,
	/// SOCKS5/HTTP proxy port; for SSH, the tunnel's local port.
	pub port: u16,
	/// SSH destination as given to `ssh`: `user@server`,
	/// `ssh://user@server:2222` or a `~/.ssh/config` host.
	#[serde(default)]
	pub ssh: String,
	/// An SSH password is stored in the Keychain (see `ssh_tunnel`).
	#[serde(default)]
	pub has_password: bool,
	/// Password typed in Settings, moved to the Keychain on arrival;
	/// `Some("")` forgets it. Never persisted.
	#[serde(default, skip_serializing)]
	pub password: Option<String>,
	/// Domains or pasted URLs; each also covers its subdomains.
	pub sites: Vec<String>,
}

/// A subscribed calendar: an ICS feed, read-only, refreshed in the
/// background (spec 002-calendar SUB-*).
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct CalendarFeed {
	/// Random, assigned once; keys its cache.
	pub id: [u8; 16],
	/// `https://…`; `webcal://` is stored as given and fetched over HTTPS.
	pub url: String,
	/// Shown name; empty takes the feed's own.
	#[serde(default)]
	pub name: String,
	#[serde(default)]
	pub color: String,
	#[serde(default)]
	pub scope: crate::extension_store::Scope,
}

/// One mail account. Servers come from `provider`'s preset unless it is
/// `Other`; the password lives in the Keychain (see `mail::save_password`).
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct MailAccount {
	/// Random, assigned once by the settings UI; keys the Keychain entry and
	/// the account's local mail.
	pub id: [u8; 16],
	pub provider: MailProvider,
	pub address: String,
	/// Display name on sent mail.
	#[serde(default)]
	pub name: String,
	/// Dot shown on its messages, `#rrggbb`.
	#[serde(default)]
	pub color: String,
	#[serde(default)]
	pub signature: String,
	/// Other addresses this mailbox receives at and may send from (ACC-6).
	#[serde(default)]
	pub aliases: Vec<MailAlias>,
	/// Address new mail goes out from; empty for the account's own.
	#[serde(default)]
	pub default_from: String,
	#[serde(default)]
	pub gatekeeper: bool,
	#[serde(default)]
	pub scope: crate::extension_store::Scope,
	/// `Other` only: servers and login.
	#[serde(default)]
	pub imap_host: String,
	#[serde(default)]
	pub imap_port: u16,
	#[serde(default)]
	pub smtp_host: String,
	#[serde(default)]
	pub smtp_port: u16,
	#[serde(default)]
	pub smtp_security: SmtpSecurity,
	/// Login name when it is not the address.
	#[serde(default)]
	pub login: String,
	/// Folder Done moves mail to; empty finds it on the server.
	#[serde(default)]
	pub archive_folder: String,
	#[serde(default)]
	pub auth: MailAuth,
	/// Show this account's calendars in the Calendar tab.
	#[serde(default = "default_true")]
	pub calendar: bool,
	/// CalDAV server when the provider's own can't be found.
	#[serde(default)]
	pub caldav_url: String,
	/// The user's own OAuth client (Gmail, Outlook).
	#[serde(default)]
	pub oauth_client_id: String,
	/// The OAuth client secret is stored in the Keychain.
	#[serde(default)]
	pub has_client_secret: bool,
	/// Typed in Settings, moved to the Keychain on arrival. Never persisted.
	#[serde(default, skip_serializing)]
	pub client_secret: Option<String>,
	#[serde(default)]
	pub has_password: bool,
	/// Typed in Settings, moved to the Keychain on arrival. Never persisted.
	#[serde(default, skip_serializing)]
	pub password: Option<String>,
}

/// Another address of a mail account. An empty name or signature is the
/// account's.
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct MailAlias {
	pub address: String,
	#[serde(default)]
	pub name: String,
	#[serde(default)]
	pub signature: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MailProvider {
	Gmail,
	Icloud,
	Privateemail,
	/// Outlook.com and Microsoft 365: OAuth only, Microsoft turned off passwords.
	Outlook,
	Other,
}

/// How an account signs in.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MailAuth {
	/// A password or app password.
	#[default]
	Password,
	/// The user's own OAuth client; the refresh token takes the password's
	/// place in the Keychain (see `mail_oauth`).
	Oauth,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
	/// Implicit TLS, usually port 465.
	#[default]
	Tls,
	/// STARTTLS, usually port 587.
	Starttls,
	/// No encryption: allowed only to this machine (a local bridge or test server).
	Plain,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
	/// Follow the macOS appearance.
	#[default]
	Auto,
	Light,
	Dark,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TerminalAppearance {
	/// Follow `Config::appearance`.
	#[default]
	General,
	Light,
	Dark,
}

impl TerminalAppearance {
	/// `Some(dark)` when locked, `None` when it follows `Config::appearance`.
	pub fn locked_dark(self) -> Option<bool> {
		match self {
			Self::General => None,
			Self::Light => Some(false),
			Self::Dark => Some(true),
		}
	}
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
	Socks5,
	Http,
	/// `ssh -D` tunnel run by octoweb, used as a local SOCKS5 proxy.
	Ssh,
}

fn default_max_prompt_history() -> usize {
	50
}

fn default_sidebar_width() -> u32 {
	440
}

fn default_notes_width() -> u32 {
	360
}

fn default_true() -> bool {
	true
}

fn default_calendar_alert_min() -> i32 {
	1
}

fn default_calendar_day_start() -> u32 {
	9 * 60
}

fn default_calendar_day_end() -> u32 {
	18 * 60
}

fn default_terminal_height() -> u32 {
	320
}

fn default_terminal_option_as_meta() -> bool {
	true
}

fn default_sounds() -> bool {
	true
}

fn default_max_ai_prompt_history() -> usize {
	50
}

fn default_max_acp_session_messages() -> usize {
	500
}

fn default_later_days() -> usize {
	14
}

fn default_max_tabs() -> usize {
	500
}

fn default_learning_interval() -> u64 {
	30
}

impl Default for Config {
	fn default() -> Self {
		Self {
			home_page: "https://www.google.com".into(),
			search_engine: "https://www.google.com/search?q={}".into(),
			max_history: 1000,
			window_width: 1280,
			window_height: 800,
			sidebar_width: default_sidebar_width(),
			notes_width: default_notes_width(),
			terminal_height: default_terminal_height(),
			appearance: Appearance::Auto,
			terminal_appearance: TerminalAppearance::General,
			terminal_option_as_meta: default_terminal_option_as_meta(),
			terminal_copy_on_selection: false,
			account_expanded: false,
			link_hints_sticky: false,
			ai_edit_auto_hide: false,
			max_prompt_history: 50,
			max_ai_prompt_history: 50,
			max_acp_session_messages: 500,
			proactive_learning: false,
			learning_interval_min: 30,
			aggressive_hibernation: false,
			max_tabs: 500,
			later_days: 14,
			first_run_completed: false,
			notification_hint_shown: false,
			mail_ai: false,
			mail_ai_summaries: false,
			mcp_remote_read_only: false,
			mcp_remote_mail: false,
			mcp_remote_calendar: false,
			mcp_remote_tasks: false,
			mcp_remote_uploads: false,
			mcp_tunnels: std::collections::BTreeMap::new(),
			mail_block_images: false,
			mail_footer: true,
			sounds: true,
			mail_brief_morning: false,
			mail_brief_last: String::new(),
			calendar_alert_min: default_calendar_alert_min(),
			calendar_hidden: Vec::new(),
			calendar_default: String::new(),
			calendar_day_start: default_calendar_day_start(),
			calendar_day_end: default_calendar_day_end(),
			calendar_feeds: Vec::new(),
			mail_accounts: Vec::new(),
			link_routes: Vec::new(),
			proxies: Vec::new(),
		}
	}
}

impl Config {
	pub fn load() -> Self {
		let path = config_path();

		if !path.exists() {
			let cfg = Config::default();
			cfg.save();
			return cfg;
		}
		Self::read_or_set_aside(&path)
	}

	/// The config at `path`. One that cannot be read is copied next to it before
	/// the defaults take over: the first save would otherwise erase the user's
	/// accounts and settings over one typo.
	fn read_or_set_aside(path: &Path) -> Self {
		let parsed = fs::read_to_string(path)
			.map_err(|e| e.to_string())
			.and_then(|raw| toml::from_str::<Config>(&raw).map_err(|e| e.to_string()));
		match parsed {
			Ok(mut cfg) => {
				// Floor matches the settings UI — a zero/tiny interval would make
				// the learning agent run back-to-back, continuously spending tokens.
				cfg.learning_interval_min = cfg.learning_interval_min.max(5);
				cfg
			}
			Err(error) => {
				let backup = path.with_extension("toml.invalid");
				match fs::copy(path, &backup) {
					Ok(_) => tracing::error!(%error, backup = %backup.display(), "Invalid config, using defaults"),
					Err(e) => tracing::error!(%error, copy_error = %e, "Invalid config, and it could not be copied"),
				}
				Config::default()
			}
		}
	}

	pub fn save(&self) {
		let path = config_path();
		if let Some(parent) = path.parent() {
			let _ = fs::create_dir_all(parent);
		}
		match toml::to_string_pretty(self) {
			Ok(s) => {
				// A config kept elsewhere through a symlink stays one: the
				// atomic rename has to replace the file, not the link.
				let target = fs::canonicalize(&path).unwrap_or(path);
				if let Err(e) = write_atomic(&target, &s) {
					tracing::warn!(error = %e, "Failed to write config");
				}
			}
			Err(e) => tracing::warn!(error = %e, "Failed to serialize config"),
		}
	}
}

fn config_path() -> PathBuf {
	base_dir().join("octoweb").join("config.toml")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_restored_window_always_opens_on_a_saved_tab() {
		let session = |tabs: &[&str], active: &str| WorkspaceSession {
			id: "default".into(),
			name: String::new(),
			color: String::new(),
			data_store_id: None,
			tabs: tabs
				.iter()
				.map(|url| SessionTab {
					url: url.to_string(),
					title: String::new(),
					block_autoplay: false,
				})
				.collect(),
			active_tab_url: active.into(),
		};
		assert_eq!(session(&["a", "b"], "b").tab_to_show(), Some("b"));
		assert_eq!(
			session(&["a", "b"], "").tab_to_show(),
			Some("a"),
			"a private tab was active"
		);
		assert_eq!(session(&["a"], "gone").tab_to_show(), Some("a"));
		assert_eq!(session(&[], "b").tab_to_show(), None, "the home page opens");
	}

	fn chat(id: u64, title: &str) -> AcpSessionSnapshot {
		AcpSessionSnapshot {
			id,
			title: title.into(),
			tag: "octoweb".into(),
			acp_session_id: None,
			messages: vec![AcpMessage {
				role: "user".into(),
				text: format!("hello from {title}"),
				..Default::default()
			}],
			usage: None,
			closed_at: 0,
		}
	}

	fn chat_store(name: &str) -> (PathBuf, ChatStore) {
		let profile = std::env::temp_dir().join(format!("octoweb-chats-{name}-{}", std::process::id()));
		let _ = fs::remove_dir_all(&profile);
		fs::create_dir_all(&profile).unwrap();
		let store = ChatStore::at(&profile);
		(profile, store)
	}

	fn titles(chats: &[AcpSessionSnapshot]) -> Vec<&str> {
		chats.iter().map(|c| c.title.as_str()).collect()
	}

	fn open(chats: Vec<AcpSessionSnapshot>, active: u64) -> AcpHistoryUpdate {
		AcpHistoryUpdate {
			sessions: Some((chats, active)),
			closed: None,
		}
	}

	fn closed(chats: Vec<AcpSessionSnapshot>) -> AcpHistoryUpdate {
		AcpHistoryUpdate {
			sessions: None,
			closed: Some(chats),
		}
	}

	#[test]
	fn a_history_update_touches_only_its_part() {
		let (profile, store) = chat_store("update");
		assert!(store.load().is_none(), "a new profile");
		// A closed stack saved before any chat.
		store.update("a", &closed(vec![chat(9, "old")])).unwrap();
		store
			.update("a", &open(vec![chat(1, "one"), chat(2, "two")], 2))
			.unwrap();
		store.update("b", &open(vec![chat(3, "three")], 3)).unwrap();
		let modified = |id| fs::metadata(store.chat_path("a", id)).unwrap().modified().unwrap();
		let untouched = modified(2);
		std::thread::sleep(std::time::Duration::from_millis(20));
		store
			.update("a", &open(vec![chat(2, "two"), chat(1, "renamed")], 1))
			.unwrap();
		assert_eq!(modified(2), untouched, "only the chat that changed is written");
		let history = store.load().unwrap();
		let (a, b) = (&history.workspaces["a"], &history.workspaces["b"]);
		assert_eq!((titles(&a.sessions), a.active_id), (vec!["two", "renamed"], 1));
		assert_eq!(titles(&a.closed), ["old"]);
		assert_eq!(titles(&b.sessions), ["three"]);
		assert_eq!(b.sessions[0].messages[0].text, "hello from three");

		// Closing a chat moves it, and one dropped from both lists is deleted.
		store.update("a", &open(vec![chat(1, "renamed")], 1)).unwrap();
		store.update("a", &closed(vec![chat(2, "two")])).unwrap();
		let history = store.load().unwrap();
		assert_eq!(titles(&history.workspaces["a"].closed), ["two"]);
		assert!(!store.chat_path("a", 9).exists());

		// Quitting without a workspace keeps its chats, deleting it does not.
		let mut all = history;
		all.workspaces.remove("b");
		store.save(&all).unwrap();
		assert_eq!(titles(&store.load().unwrap().workspaces["b"].sessions), ["three"]);
		store.forget("b").unwrap();
		assert!(!store.dir.join("b").exists() && store.chat_path("a", 2).exists());

		// A file that went missing is written again though nothing changed.
		fs::remove_file(store.chat_path("a", 2)).unwrap();
		store.save(&all).unwrap();
		assert!(store.chat_path("a", 2).exists());
		fs::remove_dir_all(&profile).unwrap();
	}

	#[test]
	fn chats_from_the_single_file_all_move_and_it_stays() {
		let (profile, store) = chat_store("move");
		// Two chats once had the same id: both must survive in files by id.
		let old = serde_json::json!({ "workspaces": {
			"a": { "sessions": [chat(1, "one"), chat(2, "two")], "active_id": 2, "closed": [chat(2, "twin"), chat(5, "five")] },
			"b": { "sessions": [], "active_id": 0 },
		}})
		.to_string();
		fs::write(&store.single_file, &old).unwrap();
		for run in ["moving", "from the store"] {
			let history = store.load().unwrap();
			let a = &history.workspaces["a"];
			assert_eq!((titles(&a.sessions), a.active_id), (vec!["one", "two"], 2), "{run}");
			assert_eq!(titles(&a.closed), ["twin", "five"], "{run}");
			assert_eq!(a.closed[0].messages[0].text, "hello from twin");
			assert!(history.workspaces["b"].sessions.is_empty());
		}
		store.update("a", &open(vec![chat(1, "later")], 1)).unwrap();
		assert_eq!(titles(&store.load().unwrap().workspaces["a"].sessions), ["later"]);
		assert_eq!(fs::read_to_string(&store.single_file).unwrap(), old, "never written");
		fs::remove_dir_all(&profile).unwrap();

		// The shape from before workspaces keeps its chats as the default one's,
		// also when the first thing to happen is a save.
		let (profile, store) = chat_store("legacy");
		let legacy = serde_json::json!({ "sessions": [chat(4, "legacy")], "active_id": 4 });
		fs::write(&store.single_file, legacy.to_string()).unwrap();
		store.update("b", &open(vec![], 0)).unwrap();
		assert_eq!(
			titles(&store.load().unwrap().workspaces["default"].sessions),
			["legacy"]
		);
		fs::remove_dir_all(&profile).unwrap();
	}

	#[test]
	fn chats_survive_a_failed_move_and_damaged_files() {
		let (profile, store) = chat_store("damage");
		let old = serde_json::json!({ "workspaces": { "a": { "sessions": [chat(1, "one")], "active_id": 1 } } });
		fs::write(&store.single_file, old.to_string()).unwrap();
		// Something in the way of the folder.
		fs::write(&store.dir, "").unwrap();
		assert_eq!(titles(&store.load().unwrap().workspaces["a"].sessions), ["one"]);
		assert!(store.update("a", &open(vec![], 0)).is_err());
		fs::remove_file(&store.dir).unwrap();
		assert_eq!(titles(&store.load().unwrap().workspaces["a"].sessions), ["one"]);
		assert!(store.index_path().exists());

		// Without a readable index the files say what there is.
		let closed_at = |id, title, at| AcpSessionSnapshot {
			closed_at: at,
			..chat(id, title)
		};
		store
			.update("a", &closed(vec![closed_at(7, "earlier", 5), closed_at(3, "later", 6)]))
			.unwrap();
		fs::write(store.index_path(), "").unwrap();
		let history = store.load().unwrap();
		assert_eq!(titles(&history.workspaces["a"].sessions), ["one"]);
		assert_eq!(titles(&history.workspaces["a"].closed), ["earlier", "later"]);
		assert!(!history.incomplete);

		// A damaged chat is kept aside, and the others load.
		fs::write(store.chat_path("a", 7), "{").unwrap();
		let history = store.load().unwrap();
		assert_eq!(titles(&history.workspaces["a"].sessions), ["one"]);
		store.save(&history).unwrap();
		assert_eq!(fs::read_to_string(profile.join("chats/a/7.json.invalid")).unwrap(), "{");
		assert!(store.load().unwrap().incomplete, "its images are kept, too");
		fs::remove_dir_all(&profile).unwrap();

		// One bad byte in the single file costs no chat.
		let (profile, store) = chat_store("bad-byte");
		let mut bytes = old.to_string().into_bytes();
		let at = bytes.windows(5).position(|w| w == b"hello").unwrap();
		bytes[at] = 0xff;
		fs::write(&store.single_file, bytes).unwrap();
		assert_eq!(titles(&store.load().unwrap().workspaces["a"].sessions), ["one"]);
		fs::remove_dir_all(&profile).unwrap();

		// So is a damaged single file, and new chats are saved.
		let (profile, store) = chat_store("damaged-single");
		fs::write(&store.single_file, "{\"workspaces\": {").unwrap();
		assert!(store.load().is_none());
		store.update("a", &open(vec![chat(1, "new")], 1)).unwrap();
		assert_eq!(titles(&store.load().unwrap().workspaces["a"].sessions), ["new"]);
		assert!(store.load().unwrap().incomplete);
		fs::remove_dir_all(&profile).unwrap();
	}

	/// Moves the `acp_history.json` in the profile folder named by
	/// `OCTOWEB_CHATS_TEST` (a copy, never the live one), to compare from outside.
	#[test]
	#[ignore]
	fn move_a_real_history() {
		let profile = PathBuf::from(std::env::var("OCTOWEB_CHATS_TEST").unwrap());
		let store = ChatStore::at(&profile);
		let started = std::time::Instant::now();
		let moved = store.load().unwrap();
		let moving = started.elapsed();
		let again = store.load().unwrap();
		println!("moved in {moving:?}, loaded in {:?}", started.elapsed() - moving);
		assert!(serde_json::to_value(&moved).unwrap() == serde_json::to_value(&again).unwrap());
		store.save(&again).unwrap();
	}

	#[test]
	fn an_invalid_config_is_kept_beside_the_defaults() {
		let dir = std::env::temp_dir().join(format!("octoweb-invalid-config-{}", std::process::id()));
		fs::create_dir_all(&dir).unwrap();
		let path = dir.join("config.toml");
		let broken = "home_page = \"https://mine.example\nmax_history = 5\n";
		fs::write(&path, broken).unwrap();
		assert_eq!(Config::read_or_set_aside(&path).home_page, Config::default().home_page);
		assert_eq!(fs::read_to_string(dir.join("config.toml.invalid")).unwrap(), broken);

		let valid = dir.join("valid.toml");
		fs::write(&valid, toml::to_string_pretty(&Config::default()).unwrap()).unwrap();
		Config::read_or_set_aside(&valid);
		assert!(!dir.join("valid.toml.invalid").exists());
		fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn mail_footer_defaults_on_and_preserves_opt_out() {
		let defaults = Config::default();
		let mut legacy = toml::Value::try_from(&defaults).unwrap();
		legacy.as_table_mut().unwrap().remove("mail_footer");
		let loaded: Config = legacy.try_into().unwrap();
		assert!(loaded.mail_footer, "existing profiles should default on");
		assert!(defaults.mail_footer, "new profiles should default on");

		let opted_out = Config {
			mail_footer: false,
			..defaults
		};
		let saved = toml::to_string_pretty(&opted_out).unwrap();
		assert!(!toml::from_str::<Config>(&saved).unwrap().mail_footer);
	}

	#[test]
	fn closed_chats_get_ids_of_their_own() {
		let chat = |id: u64| -> AcpSessionSnapshot {
			serde_json::from_value(serde_json::json!({ "id": id, "title": "", "tag": "" })).unwrap()
		};
		let mut history = AcpHistory::default();
		history.workspaces.insert(
			"work".into(),
			WorkspaceAcpHistory {
				sessions: vec![chat(3)],
				active_id: 3,
				// Oldest first: 3 was closed and its id minted again for the open
				// chat; 5 was closed twice the same way.
				closed: vec![chat(3), chat(5), chat(4), chat(5)],
			},
		);
		let mut next = 10;
		history.separate_closed_ids(|| {
			next += 1;
			next
		});
		let work = &history.workspaces["work"];
		assert_eq!(work.sessions[0].id, 3);
		// The newest closed 5 keeps its id; the older one and the 3 get new ones.
		let closed: Vec<u64> = work.closed.iter().map(|s| s.id).collect();
		assert_eq!(closed, vec![12, 11, 4, 5]);
	}

	#[test]
	fn terminals_round_trip_and_drop_closed_panes() {
		let dir = std::env::temp_dir().join(format!("octoweb-terminals-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		// Output of a pane closed since the last save.
		fs::write(dir.join("7.log"), b"gone").unwrap();
		let saved = SavedTerminals {
			layouts: [("ws".to_string(), serde_json::json!({ "active": 0, "tabs": [] }))].into(),
			shells: [
				(
					1,
					SavedShell {
						cwd: Some(PathBuf::from("/tmp")),
						history: b"$ ls\r\n".to_vec(),
					},
				),
				(2, SavedShell::default()),
			]
			.into(),
		};
		write_terminals(&dir, &saved);
		assert_eq!(read_terminals(&dir), saved);
		assert!(!dir.join("7.log").exists());
		fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn write_atomic_creates_file_and_leaves_no_tmp_file() {
		let dir = std::env::temp_dir().join(format!("octoweb-write-atomic-create-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		let file_name = "data.json";
		let path = dir.join(file_name);
		let contents = r#"{"saved":1}"#;

		write_atomic(&path, contents).unwrap();
		let files: Vec<_> = fs::read_dir(&dir)
			.unwrap()
			.map(|entry| entry.unwrap().file_name())
			.collect();
		assert_eq!(files, [file_name]);
		assert_eq!(fs::read_to_string(&path).unwrap(), contents);
		fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn write_atomic_replaces_existing_contents() {
		let dir = std::env::temp_dir().join(format!("octoweb-write-atomic-replace-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		let file_name = "data.json";
		let path = dir.join(file_name);
		// First write
		let first = r#"{"version":"0.1"}"#;
		write_atomic(&path, first).unwrap();
		assert_eq!(fs::read_to_string(&path).unwrap(), first);
		use std::os::unix::fs::PermissionsExt;
		fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
		// Second write
		let second = r#"{"ver":"0.2"}"#;
		write_atomic(&path, second).unwrap();
		assert_eq!(fs::read_to_string(&path).unwrap(), second);
		assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
		// Through a link: the link stays, what it points to changes.
		let link = dir.join("link.json");
		std::os::unix::fs::symlink(&path, &link).unwrap();
		write_atomic(&link, "3").unwrap();
		assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
		assert_eq!(fs::read_to_string(&path).unwrap(), "3");
		fs::remove_dir_all(&dir).unwrap();
	}

	#[test]
	fn write_atomic_concurrent_writes() {
		let dir = std::env::temp_dir().join(format!("octoweb-write-atomic-concurrent-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		let file_name = "data.json";
		let path = dir.join(file_name);
		let one = "1".repeat(1 << 20);
		let two = "2".repeat(1 << 20);
		let barrier = std::sync::Barrier::new(2);
		std::thread::scope(|s| {
			s.spawn(|| {
				barrier.wait();
				write_atomic(&path, &one).unwrap();
			});
			s.spawn(|| {
				barrier.wait();
				write_atomic(&path, &two).unwrap();
			});
		});
		let files: Vec<_> = fs::read_dir(&dir)
			.unwrap()
			.map(|entry| entry.unwrap().file_name())
			.collect();
		// No temp files left by either writer
		assert_eq!(files, [file_name]);
		let content = fs::read_to_string(&path).unwrap();
		assert!(content == one || content == two, "file holds a mix of both writes");
		fs::remove_dir_all(&dir).unwrap();
	}
}
