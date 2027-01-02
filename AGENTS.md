# Octoweb Developer Guide

Lightweight macOS browser built on wry/tao. Performance-first, minimal footprint. AI assistant via one shared `octomind server` (WebSocket). MCP server for external AI tool control.

## Architecture

```
main.rs                      ← App entry, event loop, WebView pool, keyboard (CGEventTap)
   │
   ├── browser.rs            ← TabManager (tabs, history, active state, visit counts)
   ├── config.rs             ← Config, session persistence, favicon cache, prompt history
   ├── notes.rs              ← Per-workspace notes file and its tasks (specs/003-tasks): task lines and the notes indented under them, 📅 dates, meeting sections
   ├── agent.rs              ← Assistant sessions over the octomind WebSocket (sidebar, learning, editor, mail)
   ├── octomind_server.rs    ← The single `octomind server` process: lazy start, token, restart, shutdown
   ├── mcp.rs                ← MCP server — 48 browser, mail, calendar and tasks tools over HTTP JSON-RPC
   ├── mcp/tunnel.rs         ← Runs cloudflared for remote agents: temporary address or the user's own domain
   ├── mcp/connect.rs        ← "Connect to Octomind": address check, one-time code, `/connect`
   ├── mcp/output.rs         ← What each tool returns: the typed results, their readable text, the schema clean-up
   ├── tab_nav.rs            ← Per-tab navigation counters, and `Trip`: when a call that waits for a page is answered
   ├── agent_tabs.rs         ← MCP-driven tabs: kept rendering off-screen, exempt from hibernation; tabs hidden for 30 s leave the window
   │
   ├── calendar.rs           ← Calendar engine (specs/002-calendar): store, sync thread, next meeting, availability
   ├── calendar_google.rs    ← Google Calendar API v3 (Gmail accounts)
   ├── calendar_graph.rs     ← Microsoft Graph calendars (Outlook / 365)
   ├── calendar_dav.rs       ← CalDAV + iCalendar + RRULE expansion, .ics split/import, ICS feeds
   ├── calendar_quick.rs     ← Quick add: plain English → event draft
   ├── calendar_time.rs      ← Civil dates, local time, IANA zones via NSTimeZone
   ├── calendar_html.rs      ← Calendar pane tab (⌘⇧G): next meeting, list/day/week, details, form
   ├── http.rs               ← HTTPS via /usr/bin/curl with the request on stdin (no secrets in argv)
   │
   ├── url.rs                ← URL resolution (user input → navigable URL)
   ├── webview_utils.rs      ← Injected JS scripts, favicon cache lookup, overlay data
   ├── macos.rs              ← macOS-specific: dock icon, MRU list, external URLs
   ├── menu_bar.rs           ← Menu bar: the keymap's actions under menu titles, plus the Edit, Hide and Window commands
   ├── updates.rs            ← Sparkle auto-updates: framework loaded at runtime, delegate, settings (docs/auto-updates.md)
   ├── nav_error_patch.rs    ← WKWebView navigation error callbacks (ObjC runtime patch)
   ├── site_permissions.rs   ← Camera/mic/location: per-origin decisions, held prompts, live capture pause/stop
   ├── system_permissions.rs ← macOS-level permissions (default browser, notifications, location, camera, mic, Full Disk Access): live status, ask, System Settings links
   ├── geolocation.rs        ← CoreLocation → WebKit geolocation provider (WKWebView on macOS has none)
   ├── content_rules.rs      ← WKContentRuleList (ad/tracker blocking)
   ├── crash_report.rs       ← WebContent process termination tracking
   ├── cold_open.rs          ← First-run setup, URL scheme handler (kAEGetURL)
   ├── hibernation.rs        ← Session save/restore (tabs, URLs)
   ├── tab_stats.rs          ← Per-tab CPU/RSS stats from WebContent XPC process
   ├── quickslots.rs         ← Fast-access slot logic (⌘⇧1–0 save, ⌘1–0 open)
   ├── prompt_history_js.rs  ← Shared JS module: prompt history nav, Ctrl+R search, ghost text
   │
   ├── history_import.rs     ← History from another browser (Chromium, Firefox, Safari SQLite files, read from a copy)
   ├── page_index.rs         ← Full-text index of visited page text (palette `/query`, MCP search tool)
   ├── later.rs              ← Save-for-later queue (⌘⇧L) — decays after later_days, per workspace
   ├── markdown_js.rs        ← Page → markdown walker for ⌥⌘C
   ├── overlay_html.rs       ← Command palette (⌘⇧P) — fuzzy search tabs/history, `/` searches page text
   ├── sidebar_html.rs       ← AI assistant sidebar (⌘⇧A) — chat UI
   ├── address_bar_html.rs   ← Address bar with URL display + AI button
   ├── inline_edit_html.rs   ← Inline AI edit modal (⌘⇧E) — text transformation
   ├── settings_html.rs      ← Settings modal (⌘,)
   ├── shortcuts_html.rs     ← Keyboard shortcuts overlay (⌘/)
   ├── newtab_html.rs        ← New tab page (quick slots, search)
   ├── onboarding_html.rs    ← First-run page: default browser, history import, key shortcuts (no macOS prompts)
   ├── find_bar_html.rs      ← Find-in-page bar (⌘F)
   ├── quickslots_html.rs    ← Quick slots footer bar UI
   ├── notification_html.rs  ← Toast notification UI
   ├── error_page_html.rs    ← Custom error page for load failures
   └── progress_bar_html.rs  ← Top-of-screen page load progress bar
```

## Key Subsystems

### Assistant sessions — one `octomind server` (`agent.rs`, `octomind_server.rs`)

Every assistant runs as a session on ONE `octomind server` process, reached over its WebSocket protocol:

1. **Sidebar chats** (`octoweb` or any tag) — resumable, one per sidebar tab, per workspace
2. **Background learner** (`octoweb:learning`), **inline edit** (`octoweb:editor`), **mail jobs**
   (`octoweb:mail-reader` / `octoweb:mail-writer`) — one-shot sessions, unloaded when done

**Server (`octomind_server.rs`):**
- Started lazily by the first session: `octomind server octoweb --port 0 --sandbox`, cwd
  `~/.local/share/octoweb` (loads `.env` there); the bound address is read from its stdout
- `OCTOMIND_SERVER_TOKEN` (per-run secret) authenticates every connection; `OCTOWEB_MCP_TOKEN` is the
  MCP agent-server token (see MCP below); `OCTOMIND_MEDIA_ROOT` holds pasted images
- Dead server → sessions error → main loop reconnect → `endpoint()` starts a new one; sessions resume from disk
- `shutdown()` on quit; a pid file reaps a server orphaned by a crash
- Debug: launch with `OCTOWEB_OCTOMIND_TOKEN=<secret>` to attach your own WS client to the app's server
  (`Authorization: Bearer <secret>`; address in the `octomind server ready url=…` log line)

**Session (`agent.rs`):**
- `AgentHandle::connect(AgentSpec, wake)` — one WS connection per session, on a shared 2-thread runtime
- Bind: `{type: session, session_id, cwd, role}` — `cwd` = `agent_workspace::prepare(workspace, role)`, so each
  workspace's assistant gets its own directory; `role` applies to a newly created session only
- New sessions get an octoweb-chosen id (`octoweb-<hex>`), reported via `AgentEvent::Connected` and persisted
- Frames → `AgentEvent`s; a turn ends on its `cost` frame (`Done`/`Cancelled`), a failed turn is `TurnError`
  (session stays usable), a dead connection is `Error` (reconnect)
- `/…` prompts run as `command` frames; `cancel()` sends a `cancel` frame; `close()` unloads the session
- A prompt refused because the session's own background turn holds it ("busy") is resent after that turn's `cost`

**Idle timeout:** 20 min without any frame while a turn is outstanding.

**Reconnection:** Exponential backoff (1s→2s→4s→8s→16s→30s), max 5 retries. Generation counter invalidates stale timers.

### MCP — Browser Control Server (`mcp.rs`)

HTTP JSON-RPC on `localhost:3434/mcp` (`OCTOWEB_MCP_PORT` overrides; `OCTOWEB_CONFIG_DIR` isolates the profile for side-by-side instances). External AI agents control the browser via 48 tools:

| Category | Tools |
|----------|-------|
| Navigation | `browser_navigate` (always background), `browser_go_back`, `browser_go_forward`, `browser_reload`, `browser_wait` |
| Tab management | `browser_get_tabs`, `browser_get_current_tab`, `browser_switch_tab`, `browser_close_tab` |
| Page content | `browser_snapshot`, `browser_get_page_info`, `browser_get_page_content`, `browser_execute_js`, `browser_screenshot`, `browser_control_animations`, `browser_start_video`, `browser_stop_video` |
| Interaction | `browser_click`, `browser_hover`, `browser_type`, `browser_fill_form`, `browser_scroll`, `browser_press_key`, `browser_select_option`, `browser_dismiss_overlay` |
| Dialogs & uploads | `browser_handle_dialog`, `browser_upload_file` (arm before the triggering click), `browser_receive_file` (brings a file from the agent's machine: HTTP PUT to `/upload/{ticket}`, `mcp/receive.rs`) |
| Diagnostics | `browser_console_messages`, `browser_network_requests` |
| History & media | `browser_get_history`, `browser_search_history_content`, `browser_get_later`, `browser_get_playing_tabs` |
| Mail (workspace's accounts; never sends, archives or deletes) | `mail_list_inbox`, `mail_search`, `mail_read_thread`, `mail_create_draft`, `mail_show`, `mail_set_summaries`, `mail_add_tasks` |
| Calendar (workspace's accounts; never creates, edits or answers) | `calendar_list_events`, `calendar_get_event`, `calendar_find_free_time`, `calendar_draft_event` (opens a filled form for the user) |
| Tasks (workspace notes; never ticks or deletes) | `tasks_list`, `tasks_add` |
| Sidebar UI | `render_ui` (A2UI surface; blocks until the user answers) |

Interactions run through an actionability harness (`dom_actions.rs`): resolve with retry, bounding-box stability, occlusion detection, then trusted native events (`native_input.rs`). Async scripts evaluate via `callAsyncJavaScript` (`async_eval.rs`) so Promises are actually awaited. End-to-end suite: `test_mcp.py` + `tests/fixtures/`, against a live instance.

**Waiting for a page (`tab_nav.rs`, `arrivals` in `main.rs`):** a call that leads its tab to another page is answered there. Every such
call (navigate, reload, back, forward, and actions that turn out to load a page) is an `Arrival` with a `Trip`, and the event loop asks
each `Trip::step` what to do. Keep it the only place that decides: WebKit reports no end for a `#hash` move, a 204, a download or a link
for another app, and an error can arrive before or after the reply is registered.
- A failed load is an error of the tools that open pages, and `navigated.status: "failed"` for an action
- Every call is answered before its caller gives up (`Origin::deadline`), with status `loading` if the page is still on its way
- Actions in one tab run one after another (`Turn` in `mcp.rs`); a stopped caller drops the rest of its work (`context.ct` in `call_tool`)

**Cards that wait (`a2uiWaits`, `renderWaiting` in `sidebar_html.rs`):** a `render_ui` card with a button that sends an event stands
above the message box until the user answers or skips it, one card at a time; a line in the chat holds its place.
- A skip ends the waiting call with `skipped: true`. With no call waiting it starts no turn: the next prompt tells the agent (`skipped_cards_note`)
- Text typed while the chat's own turn is blocked on a card (`holds_turn`) goes back as `reply`; attachments and slash commands queue
- An answered or skipped card is locked. New components or a new `await_events` open it again, a data update alone does not (`a2uiClosedAfter`)

**Typing (`dom_actions::TypeMode`):** the assistant uses a site the way its user does, so `browser_type` and
`browser_fill_form` type key by key with trusted events at 500–700 characters a minute, and suggestions, input masks and
as-you-type checks run. Keep these rules:
- A field with line breaks, tabs or more than 300 characters is filled at once: a typed Enter could submit or send too early
- Focus is checked before every key (`type_paced` in `main.rs`): typing stops and says so rather than land in another field
- Known gaps: scrolling sends no wheel events, and `<select>` values are set by script

**Typed results (`mcp/output.rs`):** every tool declares an `outputSchema` and sends `structuredContent`, so an agent
that writes scripts (octomind's `code` tool, Claude Code) can filter one result and pass it to the next call without
reading text. The readable text goes out beside it. The rules for a result type are at the top of `mcp/output.rs`:
- The root is an object; a list sits in a named field; objects nest at most three levels deep
- A field named like a parameter fits it (`tab_id`, `account`, `thread`, `key`); an element's `ref` goes in as `selector`
- A field with nothing to say is left out, never `null`; times are RFC 3339 in local time
- Long text by others (page text, mail bodies, event and task notes) keeps the `<untrusted>` wrapper; short fields are plain
- Keep types small: octomind prints them all with every request, and past its `mcp_response_tokens_threshold` it sends no
  list at all, so agents have to search for tools
- Every tool sets a title and all four hints; `readOnlyHint` decides what a read-only session may call

**Architecture:**
- `McpServer` tool handlers → `McpCommand` enum → `mpsc` channel → main event loop
- Main loop drains commands synchronously (WebView is not thread-safe)
- Responses via `oneshot` channels: 30 s, longer for typing (by text length) and page scripts, 30 minutes for a `render_ui` that waits for the user
- `send_command<T>()` sends a command and waits; its `Err` text becomes a tool error the model reads
- Pause: `mcp::AGENTS_PAUSED` (toggled by the address bar's agent chip, `AppEvent::ToggleAgentPause`) makes
  `call_tool` refuse every call; the chip and the palette's `Agent` pill come from `AgentTabs::awake`
- Scoping: the `X-Octoweb-Workspace` header token names the caller's workspace (and chat). The shared octomind
  server sends one agent-server token for all its sessions; `call_tool` then reads the calling octomind session from
  `_meta["io.modelcontextprotocol/clientCapabilities"].experimental.session.session_id` and resolves it through
  `route_agent_session` (set by `agent.rs` before binding) to that session's own token

- Tunnel: a listener per workspace for remote agents (`McpHandle::open_remote`), each with its own port and secret, so
  each workspace can go to another account. The port (`mcp_tunnels`) and the secret (Keychain) stay over restarts. `mcp/tunnel.rs` runs `cloudflared` per workspace, only for a listener that is bound: the port could be another
  program's. `mcp/connect.rs` is "Connect to Octomind": it checks that the address leads here, opens the panel with a
  one-time code, and answers `/connect`, where Octomind's server trades the code for the secret. The secret never stands
  in a web address. `RemoteAccess::allows` (`mcp/auth.rs`) decides per
  request which tools they get, from the `mcp_remote_*` switches: the browser by default, mail, calendar, tasks and
  uploads when switched on, only reading tools with `mcp_remote_read_only`

**Adding a new MCP tool:**
1. Add the result type to `mcp/output.rs`, with a comment on each field that needs one: it becomes the description
2. Add `McpCommand` variant with `response: Reply<T>`
3. Add request type with `#[derive(Deserialize, schemars::JsonSchema)]` + `#[schemars(description)]` on each field
4. Add `#[tool(title, description, annotations(...))]` method in `#[tool_router] impl McpServer` — use `send_command()`
5. Handle the command in `main.rs` MCP drain loop
6. Decide in `RemoteAccess::allows` whether remote agents get it: every new `browser_` tool is shared unless named there
7. `cargo test every_tool_is_typed_and_annotated` checks the schema and the hints

### Keyboard Shortcuts (CGEventTap in `main.rs`)

Global shortcuts intercepted at the system level via `CGEventTap`:
- **⌘ combos**: K (overlay), ⇧A (sidebar), ⇧E (inline edit), ⇧I (mail), ⌥I (devtools), R (reload), W (close tab), etc.
- **Ctrl combos**: P/N (prev/next tab), D/U (scroll), T/B (top/bottom)
- Keys go by what the keyboard layout types with ⌘ (`Keymap::set_layout`), not by US position; the digit row stays by position
- Guards: overlay, inline edit, and sidebar visibility atomics prevent conflicts
- When sidebar is visible, Ctrl+P/N/R/E/U pass through to sidebar JS (prompt history navigation)

### Proactive Learning (`main.rs` timer + `octoweb:learning` formula)

Background agent that periodically analyzes browsing activity and memorizes user patterns.

**Flow:**
1. Timer fires every `learning_interval_min` (default 30 min)
2. Extracts active tab's `innerText` via async JS callback → `LearningReady(text)` event
3. Builds token-budgeted prompt (~16K chars): open tabs + recent history + active page text
4. Starts a one-shot `octoweb:learning` session on the shared server
5. Agent calls `remember` (check existing), then `memorize` (new insights) or skips
6. Handle dropped on Done/Error, waits for next interval

**Config:** `proactive_learning: bool` (default true), `learning_interval_min: u64` (default 30)

### Prompt History (`prompt_history_js.rs`)

Shared JS module used by both the inline edit modal and the AI sidebar:
- `createPromptHistory(inputEl, ghostEl, placeholder, onResize)` — factory function
- **Ctrl+P/N**: Navigate older/newer prompts (MRU order)
- **Ctrl+R**: Reverse incremental search through history
- **Ctrl+E**: Accept ghost text autocomplete
- **Ctrl+U**: Clear input to cursor start

History stored per-context: `prompt_history.json` (editor), `ai_prompt_history.json` (sidebar).

## Where to Look

| Area | Entry point |
|------|-------------|
| App entry & event loop | `main.rs` → `main()` |
| Tab management | `browser.rs` → `TabManager` |
| History & visit tracking | `browser.rs` → `history()`, `update_url()`, `visit_count()` |
| Config & persistence | `config.rs` → `Config::load()`, `save()` |
| Session save/restore | `config.rs` → `save_session()`, `load_session()` |
| Prompt history (editor) | `config.rs` → `save_prompt_history()`, `load_prompt_history()` |
| Prompt history (sidebar) | `config.rs` → `save_ai_prompt_history()`, `load_ai_prompt_history()` |
| Favicon cache | `config.rs` → `save_favicons()`, `load_favicons()` |
| Assistant sessions | `agent.rs` → `AgentHandle`, `AgentSpec`, `AgentEvent` |
| octomind server process | `octomind_server.rs` → `endpoint()`, `shutdown()` |
| MCP (AI tool server) | `mcp.rs` → `McpServer`, `McpCommand`, `send_command()` |
| MCP results | `mcp/output.rs` → `Json`, `ActionOutcome`, `lean_schema()` |
| Calendar sync & store | `calendar.rs` → `Engine`, `source()`, `next_meeting()`, `free_slots()`; providers in `calendar_{google,graph,dav}.rs` |
| Calendar pane | `calendar_html.rs` (`window.__cal`), `main.rs` → `mount_calendar!`, `AppEvent::Calendar`, meeting clock (`meeting_check_at`) |
| Quick add parsing | `calendar_quick.rs` → `parse()` |
| URL resolution | `url.rs` → `resolve_url()`, `is_external_scheme()` |
| Injected JS scripts | `webview_utils.rs` → `FAVICON_FETCH_SCRIPT`, `MEDIA_TRACK_SCRIPT` |
| Overlay data builder | `webview_utils.rs` → `build_items_json()` |
| macOS dock icon | `macos.rs` → `set_app_icon()` |
| macOS menu bar | `menu_bar.rs` → `MENUS`; a picked item runs through `KeyboardFocus::menu_event()` in `main.rs` |
| Auto-updates (Sparkle) | `updates.rs` → `start()`, `menu_item()`, `settings_script()`; release: `release.sh`, `docs/auto-updates.md` |
| MRU tab ordering | `macos.rs` → `mru_push()` |
| Nav error handling | `nav_error_patch.rs` → `register()`, `inject_from_webview()` |
| Keyboard shortcuts | `main.rs` → CGEventTap block (`K_KEYCODE`, etc.) |
| Quick slots | `quickslots.rs` → `load()`, `save()`, `QuickSlot` |
| Content blocking | `content_rules.rs` → rule list injection |
| Crash reports | `crash_report.rs` → `log_exit_trigger()`, `log_clean_shutdown()` |
| Cold open / URL scheme | `cold_open.rs` → `install_early()`, `install()` |
| Tab CPU/RSS stats | `tab_stats.rs` → `TabStatsSample` |

## Config Fields (`config.rs` → `Config`)

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `home_page` | `String` | `https://www.google.com` | URL loaded on startup |
| `search_engine` | `String` | `https://www.google.com/search?q={}` | Search URL (`{}` = query) |
| `max_history` | `usize` | `1000` | Max browsing history entries |
| `window_width` | `u32` | `1280` | Window width until the window is first resized or moved (AppKit keeps the frame after that) |
| `window_height` | `u32` | `800` | Window height, likewise |
| `ai_edit_auto_hide` | `bool` | `false` | Auto-hide inline edit modal after submit |
| `max_prompt_history` | `usize` | `50` | Editor prompt history size |
| `max_ai_prompt_history` | `usize` | `50` | Sidebar prompt history size |
| `proactive_learning` | `bool` | `true` | Enable background browsing pattern learning |
| `learning_interval_min` | `u64` | `30` | Minutes between learning runs |
| `mcp_remote_read_only` | `bool` | `false` | Agents behind the MCP tunnel get only the tools that read |
| `mcp_remote_mail` / `_calendar` / `_tasks` / `_uploads` | `bool` | `false` | What those agents get besides the browser |
| `mcp_tunnels` | `BTreeMap<String, WorkspaceTunnel>` | `{}` | By workspace id: `port` for its tunnel, the user's own `domain` as typed, `on` to start that tunnel with Octoweb (from Start until Stop) |
| `calendar_alert_min` | `i32` | `1` | Minutes before a meeting its alert shows; `-1` off |
| `calendar_hidden` | `Vec<String>` | `[]` | Calendar keys left out of the pane and alerts |
| `calendar_default` | `String` | `""` | Calendar key new events go to |
| `calendar_day_start` / `calendar_day_end` | `u32` | `540` / `1080` | Working hours (minutes) for shared availability |

`link_routes`: sites whose links, opened by another app, go to a workspace (`workspace` id, `sites`); matched by
`workspace::workspace_for_link` in the `AppEvent::OpenExternalLink` handler.

Per mail account: `calendar` (bool, default true), `caldav_url` (CalDAV server override), `aliases` (`address`, `name`,
`signature`; empty ones fall back to the account's) and `default_from` (address new mail goes out from, empty = the account's own).
Read them through `mail::identities()` / `mail::default_identity()`.
`calendar_feeds`: subscribed ICS feeds (`id`, `url`, `name`, `color`, `scope`), run as read-only sources keyed `feed<hex id>`.

Calendar interchange: `.ics` import (`calendar::import`, Google `events.import`, Graph POST with mapped recurrence,
CalDAV PUT per UID), `webcal://` links intercepted in tab navigation (`is_webcal` → `AppEvent::CalendarSubscribeLink`),
and mail invitations (`mail::PageRequest::Invite` → `mail::Event::Invite` → `calendar::invitation()` matched by UID →
`window.__mail.invite`).

All fields use `#[serde(default)]` for backward compatibility — new fields are automatically filled with defaults when loading old config files.

## Code Quality Rules

**Build & lint — run after every change:**
```bash
cargo check                              # fast syntax check
cargo clippy -- -D warnings              # must pass clean
cargo build --release                    # for actual testing
```

**Logging — use `tracing`, never `println!`/`eprintln!`:**
```rust
tracing::debug!(url = %url, tab_id, "navigating to URL");
tracing::warn!(error = %e, "config parse failed, using defaults");
```

**Tracing levels:**
- `error!` — something broke, needs attention
- `warn!` — degraded but recoverable
- `info!` — significant lifecycle events (app start, MCP server bound, learning run)
- `debug!` — operational detail (navigation, tab switch, MCP commands)
- `trace!` — verbose internals (IPC messages, JS injection)

Run with `RUST_LOG=debug cargo run` to see debug output. Default is `warn`.

## Adding a New Feature

1. **State** → Add to `TabManager` or `Config` depending on persistence needs
2. **UI event** → Add to `AppEvent` enum in `main.rs`
3. **Handler** → Match in main event loop, update state, call WebView scripts
4. **Persistence** → If needed, add to `Config::save()` / `load()`
5. **Settings UI** → Add row to `settings_html.rs` AI/General section
6. **Settings handler** → Add match arm in `UpdateConfig` handler in `main.rs`

**Where to put new code:**
- URL/input parsing → `url.rs`
- Injected JS scripts or favicon/overlay helpers → `webview_utils.rs`
- macOS-specific (dock, system APIs) → `macos.rs`; a browser command also gets a line in `menu_bar.rs` (a test checks)
- MCP tool for AI control → `mcp.rs` (add `McpCommand` + `#[tool]` method), its result type in `mcp/output.rs`
- New HTML component → new `*_html.rs` file (pattern: `pub fn html() -> &'static str` or `-> String`)
- Shared JS between HTML modules → `prompt_history_js.rs` pattern (const fn returning `&'static str`)
- Keep `main.rs` for event loop wiring only — extract logic into modules

## Key Patterns

**Tab lifecycle:**
- `TabManager::open()` → returns new tab ID
- `TabManager::close()` → removes tab, caller removes WebView from HashMap
- `TabManager::switch()` → changes active tab
- WebView created/destroyed in `main.rs`, NOT in `TabManager`; every way a tab goes ends in `drop_tab!`, which clears
  all that is kept per tab: a new per-tab map is cleared there
- A tab hidden for 30 s (`agent_tabs::DETACH_AFTER`) is taken out of the window, which frees what WebKit drew for it
  (about 50 MB). wry unwraps the window in `set_bounds` and `focus`: call `TabPresentation::apply` first. The palette,
  settings, shortcuts and workspace windows do the same with their page (`macos::attach_window_page` before showing), and
  so do the assistant, terminal, notes, mail and calendar panes (`macos::attach_pane`, which `layout_terminal!` calls)

**History:**
- Pushed on every URL change via `update_url()`
- Title backfilled via `update_title()` after page load
- Bounded by `max_history` (set at TabManager creation)

**Agent session lifecycle:**
- `AgentHandle::connect(AgentSpec::chat(..) | AgentSpec::one_shot(..), wake)` → binds the session, returns handle
- `send_prompt(text, images)` → queues prompt, returns false if the session task exited
- `poll()` → drains pending `AgentEvent`s (non-blocking)
- Handle dropped → disconnects (chat stays loaded for a resume; one-shot is unloaded); `close()` → unloads
- Closing a sidebar chat (⌘W) pushes its snapshot onto `Workspace::closed_acp_sessions` (persisted as `closed` in
  `chats/`, last 50); ⌘⇧T in the sidebar (`AcpSessionReopen`) puts it back and resumes its octomind session

**MCP tool pattern:**
```rust
// In mcp.rs — tool handler. The return type must be spelled `Json<T>`: the macro reads the schema from it.
#[tool(title = "...", description = "...", annotations(read_only_hint = true, ...))]
async fn browser_X(&self, Parameters(req): Parameters<XRequest>) -> Result<Json<X>, String> {
    self.send_command(|response| McpCommand::X { ..., response }).await.map(Json::new)
}

// In main.rs — command handler:
McpCommand::X { ..., response } => {
    // Execute on WebView (main thread only)
    let _ = response.send(Ok(...));
}
```

**HTML modules return types:**
- `-> &'static str` for pure static HTML (progress bar, error page)
- `-> String` when embedding shared JS via `.replace("/* PLACEHOLDER */", js_code)` (sidebar, inline edit)

**CGEventTap guard atomics:**
- `overlay_hotkey_visible`, `inline_edit_hotkey_visible`, `sidebar_hotkey_visible`
- All Ctrl+key shortcuts check these to avoid intercepting keys meant for focused UI components

## Debugging Starting Points

Run with `RUST_LOG=debug cargo run` to see all debug-level tracing output.

| Problem | Where to start |
|---------|----------------|
| Tab not switching | `main.rs` → `AppEvent::SwitchTab` handler |
| History not saving | `browser.rs` → `update_url()`, `config.rs` → `save_session()` |
| Favicon not showing | `webview_utils.rs` → `FAVICON_FETCH_SCRIPT`, `cached_favicon()` |
| Assistant not connecting | `octomind_server.rs` → `start()` (startup stderr is in the error), `agent.rs` → `run()` / `bind()` |
| Calendar not syncing | Pane → Calendars menu shows each account's state; `RUST_LOG=octoweb::calendar=debug`; CalDAV e2e: `OCTOWEB_DAV_TEST=<url> cargo test --bin octoweb dav_round_trip -- --ignored` |
| Meeting alert / ⌘J not firing | `main.rs` → meeting clock (`meeting_check_at`), `calendar::next_meeting()`, `meeting_joinable` atomic |
| Assistant turn never ends | `agent.rs` → `on_cost()` / `on_error()` routing; `RUST_LOG=octoweb=debug` |
| Tool call acts on wrong workspace | `mcp.rs` → `call_tool()` agent-server token + `_meta` session routing (`route_agent_session`) |
| MCP tools not working | `mcp.rs` → tool methods, `main.rs` → `McpCommand` drain loop |
| URL not resolving | `url.rs` → `resolve_url()` |
| Keyboard not working | `main.rs` → CGEventTap block, check hotkey guard atomics |
| Ctrl+P/N in sidebar | `main.rs` → `sidebar_hotkey_visible` atomic must be true |
| Learning not running | Check `proactive_learning` config, `RUST_LOG=info` for "starting proactive learning" |
| Nav error (blank page) | `nav_error_patch.rs` → `inject_from_webview()` |
| WebView crash | `crash_report.rs` → `WebContentTerminated` event |
| Updates off / not offered | `RUST_LOG=octoweb::updates=debug`; `docs/auto-updates.md` → Troubleshooting |
| No log output | Set `RUST_LOG=debug` or `RUST_LOG=trace` env var |

## Module Organization Rules

**`main.rs` is the event loop — not a dumping ground.**
- Only event matching, WebView wiring, and window management belong here
- Extract reusable logic into the appropriate module

**Keep modules focused:**
| Module | Owns | Does NOT own |
|--------|------|-------------|
| `url.rs` | URL parsing, scheme detection, search URL | Navigation logic |
| `webview_utils.rs` | Injected JS, favicon lookup, overlay data | WebView creation |
| `macos.rs` | Dock icon, MRU list | Window management |
| `menu_bar.rs` | Menu titles and order, shown shortcuts | What an action does (in main.rs) |
| `updates.rs` | Sparkle loading, updater delegate, update settings | Release publishing (`release.sh`) |
| `config.rs` | Disk persistence (config, session, favicons, prompt history) | In-memory caches |
| `browser.rs` | Tab state, history, visit counts | WebView instances |
| `mcp.rs` | MCP protocol, tool definitions, `send_command` helper | Command execution (in main.rs) |
| `mcp/output.rs` | Result types, their text, schema clean-up | Collecting the data (main.rs, mail.rs, calendar.rs, snapshot_js.rs) |
| `agent.rs` | Session protocol, `AgentHandle`, turn routing, idle timeout | UI updates (in main.rs) |
| `octomind_server.rs` | The server process: start, token, restart, shutdown | Session state |
| `prompt_history_js.rs` | Shared JS factory for prompt history | Per-component wiring |
| `nav_error_patch.rs` | ObjC runtime patching | Error page rendering |
| `quickslots.rs` | Slot storage, persistence | UI rendering |
| `content_rules.rs` | WKContentRuleList JSON | Rule application |
| `calendar.rs` | Calendar store, sync thread, provider dispatch, availability | Pane UI, alerts (in main.rs) |
| `http.rs` | curl-backed HTTPS with secrets on stdin | Provider semantics |
