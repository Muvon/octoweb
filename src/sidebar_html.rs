/// Returns the full HTML for the ACP agent sidebar panel.
///
/// Multi-session UI: a strip of session tabs lives in the header. Each tab owns its
/// own message-log container kept in a JS Map (`sessionContainers`); only the active
/// session's container is mounted in `#messages`, the rest are detached fragments.
///
/// JS API (called from Rust via `evaluate_script` — all per-session APIs take a
/// numeric `sid` matching the Rust-side `AcpSession::id`):
///   window.__addSession(sid, title, tag, status)  — mount a new session tab
///   window.__removeSession(sid)                   — unmount a session tab
///   window.__renameSession(sid, title)            — update title text
///   window.__updateSessionTag(sid, tag)           — update agent tag (for set-agent)
///   window.__switchSession(sid)                   — swap active session
///   window.__setSessionStatus(sid, st)            — 'ready'|'connecting'|'thinking'|'error'
///   window.__appendChunk(sid, text)               — append streaming MD chunk
///   window.__appendSpecialist(sid, text)          — message injected by the agent runtime: a bubble, or a folded card
///   window.__appendImage(sid, mime, b64)          — append image to current bubble
///   window.__toolStart(sid, id, title, kind, ri, locs, startedMsAgo?) — start tool row
///   window.__toolUpdate(sid, id, title, status, ro, scriptCalls?) — update tool row; `scriptCalls` = a `code` step's call rows
///   window.__setThinking(sid, bool, elapsedMs?)   — show/hide activity feed
///   window.__appendError(sid, text)               — show an error bubble
///   window.__setAvailableCommands(sid, json)      — populate slash-command list
///   window.__setAgents(list)                      — agent tags for create-panel autocomplete
///   window.__setShortcuts(data)                   — update live control titles
///   window.__a2uiUpdate(sid, fileId, payload, live, ts) — render / update an A2UI surface
///   window.__a2uiResolved(sid, fileId, payload)   — surface was resolved (gray it out)
///   window.__setAccount(sid, json)                — account card from octomind's /usage output
///   window.__loginPending(sid, code)              — sign-in started; show the device code
///   window.__setUsage(sid, json)                  — session totals (cost, tokens) → header chip + tab tooltip
///   window.__setModel(sid, model)                 — model name for the header chip
///   window.__setEffort(sid, effort)               — reasoning effort for the header chip
///   window.__setTurnUsage(sid, json, turnMs, attachNow) — usage footer under the turn's agent bubble (json = the turn's delta; attachNow skips the stash-until-finish wait)
///   window.__appendThinking(sid, text)            — live reasoning (collapsed block, grows with each call)
///   window.__showRetry(sid, text)                 — transient retry notice in the live feed
///   window.__setPendingWork(sid, on)              — pulsing tab dot while background work runs
///   window.__setClosedSessions(json)              — past-sessions list [{index, closed_at, title, tag, messages, cost}]
///   window.__setWorkflows(sid, json)              — tap workflows for the `/workflow` dropdown
///   window.__setRoutines(sid, text)               — `/schedule list` output → routines chip count
///   window.__replayMessages(sid, msgs)            — render the persisted message log
///   window.__setHistory(arr)                      — global prompt history (Ctrl+P/N)
///   window.__clearMessages(sid)                   — empty a session's chat
///   window.__appendUserMsg(sid, text)             — user bubble synthesized by Rust
///   window.__scrollMessages(where)                — scroll the message list
///   window.__openChatSearch()                     — toggle ⌘F chat search
///   window.__openCreatePanel()                    — open the new-session panel
///   window.__injectPrompt(text)                   — send text as a prompt in the active session
///   window.__setSidebarFullscreen(on)             — fullscreen icon state
///   window.__setWindowCovered(on)                 — pause animations while other windows cover the browser
///
/// IPC messages sent to Rust (all session-scoped messages include `session_id`):
///   { type: "acp_prompt",    session_id, text, images }
///   { type: "acp_cancel",    session_id }
///   { type: "acp_set_agent", session_id, tag }
///   { type: "acp_session_create", title, tag }
///   { type: "acp_session_close",  session_id }
///   { type: "acp_session_switch", session_id }
///   { type: "acp_session_rename", session_id, title }
///   { type: "acp_session_reopen_at", index, closed_at }  — reopen a past session picked in the past-sessions panel
///   { type: "sidebar_close" }
///   { type: "sidebar_resize", width }                    — apply logical width while dragging
///   { type: "sidebar_resize_end", width }                — apply and persist logical width
///   { type: "sidebar_resize_reset" }                     — restore the default width
///   { type: "a2ui_resolve",  file_id, sid, action }     — A2UI v1.0 action event → unblocks the waiting render_ui call
///   { type: "a2ui_skip",     file_id, sid }             — card closed without an answer → unblocks the waiting render_ui call
///   { type: "a2ui_reply",    file_id, sid, text }       — answer typed in the message box while the turn waits on a card
///   { type: "a2ui_open_url", url }                       — A2UI openUrl → open in a browser tab
///   { type: "acp_signin", session_id }                   — start Octomind sign-in
///   { type: "acp_refresh_account", session_id }          — re-read /usage for the account card
///   { type: "account_dashboard" }                        — open the Octomind usage page
///   { type: "account_expanded", expanded }               — remember the account card state
pub fn html(max_ai_prompt_history: usize, account_expanded: bool) -> String {
	let prompt_history_js = crate::prompt_history_js::prompt_history_js();
	let keybindings_json = crate::keybindings::Keymap::load().ui_json().to_string();
	r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
/*@@THEME@@*/
  *, *::before, *::after { box-sizing: border-box; margin: 0; padding: 0; }

  /* ── Tahoe Liquid Glass tokens ─────────────────────────────────────────── */
  :root {
    --glass-solid:     rgb(235, 235, 240);
    --glass-bg:        rgba(235, 235, 240, 0.72);
    --glass-border:    rgba(255, 255, 255, 0.55);
    --glass-inner:     rgba(255, 255, 255, 0.38);
    --glass-shadow:    0 8px 40px rgba(0,0,0,0.13), 0 1.5px 6px rgba(0,0,0,0.07);

    --user-bg:         color-mix(in srgb, var(--accent) 11%, transparent);
    --user-border:     color-mix(in srgb, var(--accent) 22%, transparent);
    --agent-bg:        rgba(255, 255, 255, 0.46);
    --agent-border:    rgba(0, 0, 0, 0.07);
    --error-bg:        rgba(255, 59, 48, 0.09);
    --error-border:    rgba(255, 59, 48, 0.22);
    --error-text:      #bf2114;

    --input-bg:        rgba(255, 255, 255, 0.60);
    --input-border:    rgba(0, 0, 0, 0.10);
    --input-focus-border: color-mix(in srgb, var(--accent) 55%, transparent);
    --input-shadow:    inset 0 1px 3px rgba(0,0,0,0.05);

    --text-primary:    var(--label);
    --text-secondary:  var(--label-2);
    --text-tertiary:   var(--label-3);

    --accent-hover:    color-mix(in srgb, var(--accent) 85%, #000);

    --dot-ok:          var(--ok);
    --dot-wait:        var(--warn);
    --dot-err:         var(--err);

    --divider:         rgba(0, 0, 0, 0.07);
    --scrollbar:       rgba(0, 0, 0, 0.13);
    --hover-bg:        rgba(0, 0, 0, 0.05);

    /* Liquid Glass material: specular rim (light catches the top edge),
       inner card highlight, floating depth shadow, springy motion. */
    --rim-hi:          rgba(255, 255, 255, 0.75);
    --rim-lo:          rgba(255, 255, 255, 0.20);
    --card-hi:         rgba(255, 255, 255, 0.50);
    --float-shadow:    0 8px 24px rgba(0, 0, 0, 0.10), 0 2px 6px rgba(0, 0, 0, 0.05);

    /* Markdown content tokens */
    --md-code-bg:      rgba(0, 0, 0, 0.055);
    --md-code-border:  rgba(0, 0, 0, 0.08);
    --md-pre-bg:       rgba(0, 0, 0, 0.04);
    --md-blockquote:   color-mix(in srgb, var(--accent) 18%, transparent);
    --md-hr:           rgba(0, 0, 0, 0.09);
    --md-table-border: rgba(0, 0, 0, 0.09);
    --md-table-head:   rgba(0, 0, 0, 0.04);
  }

  @media (prefers-color-scheme: dark) {
    :root {
      --glass-solid:     rgb(30, 30, 34);
      --glass-bg:        rgba(30, 30, 34, 0.78);
      --glass-border:    rgba(255, 255, 255, 0.10);
      --glass-inner:     rgba(255, 255, 255, 0.05);
      --glass-shadow:    0 8px 48px rgba(0,0,0,0.55), 0 1.5px 6px rgba(0,0,0,0.30);

      --user-bg:         color-mix(in srgb, var(--accent) 16%, transparent);
      --user-border:     color-mix(in srgb, var(--accent) 28%, transparent);
      --agent-bg:        rgba(255, 255, 255, 0.07);
      --agent-border:    rgba(255, 255, 255, 0.09);
      --error-bg:        rgba(255, 69, 58, 0.13);
      --error-border:    rgba(255, 69, 58, 0.28);
      --error-text:      rgba(255, 105, 97, 0.95);

      --input-bg:        rgba(255, 255, 255, 0.08);
      --input-border:    rgba(255, 255, 255, 0.12);
      --input-focus-border: color-mix(in srgb, var(--accent) 60%, transparent);
      --input-shadow:    inset 0 1px 3px rgba(0,0,0,0.25);

      --accent-hover:    color-mix(in srgb, var(--accent) 80%, #fff);

      --divider:         rgba(255, 255, 255, 0.07);
      --scrollbar:       rgba(255, 255, 255, 0.13);
      --hover-bg:        rgba(255, 255, 255, 0.07);

      --rim-hi:          rgba(255, 255, 255, 0.28);
      --rim-lo:          rgba(255, 255, 255, 0.06);
      --card-hi:         rgba(255, 255, 255, 0.08);
      --float-shadow:    0 8px 24px rgba(0, 0, 0, 0.45), 0 2px 6px rgba(0, 0, 0, 0.30);

      --md-code-bg:      rgba(255, 255, 255, 0.08);
      --md-code-border:  rgba(255, 255, 255, 0.10);
      --md-pre-bg:       rgba(0, 0, 0, 0.28);
      --md-blockquote:   color-mix(in srgb, var(--accent) 22%, transparent);
      --md-hr:           rgba(255, 255, 255, 0.10);
      --md-table-border: rgba(255, 255, 255, 0.10);
      --md-table-head:   rgba(255, 255, 255, 0.05);
    }
  }

  /* ── Base ───────────────────────────────────────────────────────────────── */
  html, body {
    width: 100%; height: 100%; overflow: hidden;
    font-family: -apple-system, "SF Pro Text", "Helvetica Neue", sans-serif;
    -webkit-font-smoothing: antialiased;
    font-size: 13px;
    line-height: 1.5;
    background: transparent;
    color: var(--text-primary);
  }

  /* ── Liquid Glass panel ─────────────────────────────────────────────────── */
  #sidebar {
    display: flex;
    flex-direction: column;
    height: 100vh;
    /* Solid opaque fallback — prevents see-through when WKWebView
       backdrop-filter degrades through two transparent window layers. */
    background: var(--glass-solid);
    border-left: 1px solid var(--glass-border);
    box-shadow: var(--glass-shadow);
    position: relative;
    /* Match macOS window corner radius (16pt logical = 32px physical on 2x Retina).
       Right-side corners rounded to align with the window frame.
       Measured via NSThemeFrame _cornerRadius on macOS 26 Tahoe. */
    border-radius: 0 16px 16px 0;
    overflow: hidden;
  }
  #sidebar::before {
    content: "";
    position: absolute;
    inset: 0;
    pointer-events: none;
    /* Glass layer + inner highlight on top of solid fallback */
    background: var(--glass-bg);
    backdrop-filter: blur(48px) saturate(180%);
    -webkit-backdrop-filter: blur(48px) saturate(180%);
    z-index: 0;
    border-radius: inherit;
  }
  #sidebar::after {
    content: "";
    position: absolute;
    inset: 0;
    pointer-events: none;
    background: linear-gradient(135deg, var(--glass-inner) 0%, transparent 50%);
    z-index: 0;
    border-radius: inherit;
  }
  #sidebar > * { position: relative; z-index: 1; }

  #resize-handle {
    position: fixed;
    top: 0;
    bottom: 0;
    left: 0;
    width: 6px;
    z-index: 30;
    cursor: col-resize;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
  }
  #resize-handle::after {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 0;
    width: 2px;
    background: var(--accent);
    opacity: 0;
  }
  #resize-handle:hover::after,
  #resize-handle.active::after { opacity: 1; }
  #resize-handle:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  #sidebar.fullscreen #resize-handle { display: none; }
  body.sidebar-resizing,
  body.sidebar-resizing * {
    cursor: col-resize !important;
    user-select: none !important;
    -webkit-user-select: none !important;
  }
  body.window-covered *,
  body.window-covered *::before,
  body.window-covered *::after { animation-play-state: paused !important; }

  /* Specular rim — 1px gradient ring that reads as refracted light on glass.
     Applied to floating elements; they must be position:relative with a
     border-radius (the ring inherits it). */
  #input-row::before,
  .tool-group.expanded::before,
  #attach-menu::before {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    padding: 1px;
    background: linear-gradient(165deg,
      var(--rim-hi) 0%, var(--rim-lo) 38%, transparent 62%, var(--rim-lo) 100%);
    -webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0);
    -webkit-mask-composite: xor;
    mask-composite: exclude;
    pointer-events: none;
    z-index: 1;
  }

  /* ── Header ─────────────────────────────────────────────────────────────── */
  #header {
    display: flex;
    align-items: center;
    gap: 4px;
    height: 32px;
    padding: 0 10px;
    box-shadow: 0 0.5px 0 var(--hairline);
    flex-shrink: 0;
    min-width: 0;
  }

  #header-logo {
    line-height: 0;
    flex-shrink: 0;
    cursor: default;
    color: var(--brand);
  }
  #header-logo svg { width: 16px; height: 16px; display: block; }

  /* ── Account card — Octomind sign-in and usage under the header ─────────────── */
  #account {
    flex-shrink: 0;
    background: var(--fill);
    box-shadow: 0 0.5px 0 var(--hairline);
  }
  #account.hidden { display: none; }
  #account [hidden] { display: none !important; }
  #account.over-quota { background: color-mix(in srgb, var(--err) 10%, transparent); }
  #account-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px 3px 4px;
  }
  #account-toggle {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 26px;
    padding: 0 6px;
    border: none;
    border-radius: var(--r-ctl);
    background: transparent;
    color: var(--label);
    font: inherit;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease);
  }
  #account-toggle:hover { background: var(--fill-hover); }
  #account-toggle:active { background: var(--fill-press); }
  #account.pending #account-toggle { cursor: default; background: transparent; }
  .account-dot {
    width: 6px; height: 6px; border-radius: 50%;
    flex-shrink: 0;
    background: var(--label-2);
  }
  #account.signed-in  .account-dot { background: var(--ok); }
  #account.signed-out .account-dot,
  #account.over-quota .account-dot { background: var(--err); }
  #account.pending    .account-dot {
    background: var(--accent);
    animation: acct-pulse 1.2s ease-in-out infinite;
  }
  @keyframes acct-pulse { 0%,100% { opacity: 0.35; } 50% { opacity: 1; } }
  #account-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  #account-plan {
    flex-shrink: 0;
    padding: 1px 6px;
    border-radius: var(--r-capsule);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  #account-plan:empty { display: none; }
  .account-spacer { flex: 1; }
  #account-meter {
    flex: 0 0 44px;
    height: 4px;
    overflow: hidden;
    border-radius: 999px;
    background: var(--divider);
  }
  #account-meter-fill {
    display: block;
    width: 0;
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
  }
  #account-meter-fill.warn { background: #ff9500; }
  #account-meter-fill.err { background: #ff3b30; }
  #account-pct {
    flex-shrink: 0;
    font-size: 11px;
    color: var(--label-2);
    font-variant-numeric: tabular-nums;
  }
  .account-chev {
    flex-shrink: 0;
    color: var(--label-2);
    transition: transform var(--t-fast) var(--ease);
  }
  #account.open .account-chev { transform: rotate(90deg); }
  #account.signed-out .account-chev,
  #account.pending .account-chev { display: none; }
  /* Rows animate from 0fr to 1fr so the details slide open at their natural height. */
  #account-details {
    display: grid;
    grid-template-rows: 0fr;
    transition: grid-template-rows var(--t-pop) var(--ease);
  }
  #account.open #account-details { grid-template-rows: 1fr; }
  #account-details-inner { min-height: 0; overflow: hidden; }
  #account-body { padding: 4px 14px 0 18px; }
  .account-line {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    font-size: 11px;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
  }
  .account-foot {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 6px 8px 6px 18px;
    font-size: 11px;
    color: var(--label-2);
  }
  #account-updated { flex: 1; min-width: 0; }
  .account-foot button {
    height: 22px;
    padding: 0 8px;
    border: none;
    border-radius: var(--r-ctl);
    background: transparent;
    color: var(--label-2);
    font: inherit;
    cursor: pointer;
  }
  .account-foot button:hover { background: var(--fill-hover); color: var(--label); }
  .account-foot button:active { background: var(--fill-press); }
  #account-action {
    flex-shrink: 0;
    padding: 2px 10px;
    border-radius: 11px;
    border: none;
    background: var(--accent);
    color: var(--on-accent);
    min-height: 22px;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
  }
  #account-action:hover { opacity: 0.88; }
  #account-action:active { opacity: 0.76; }
  #account-dismiss {
    flex-shrink: 0;
    width: 22px; height: 22px;
    display: flex; align-items: center; justify-content: center;
    border: none; background: transparent;
    color: var(--label-2);
    cursor: pointer; font-size: 13px; line-height: 1; border-radius: 6px;
  }
  #account-dismiss:hover { background: var(--fill-hover); color: var(--label); }
  #account-dismiss:active { background: var(--fill-press); }

  /* ── Session tabs strip ─────────────────────────────────────────────────── */
  #session-strip {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }
  #session-strip::-webkit-scrollbar { display: none; }

  .session-tab {
    display: flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 10px;
    border-radius: var(--r-capsule);
    background: var(--fill);
    border: none;
    font-size: 13px;
    font-weight: 500;
    color: var(--label);
    cursor: pointer;
    transition: background var(--t-fast), color var(--t-fast);
    flex-shrink: 0;
    max-width: 140px;
    min-width: 0;
    user-select: none;
    -webkit-user-select: none;
  }
  .session-tab:hover {
    background: var(--fill-hover);
    color: var(--label);
  }
  .session-tab.active {
    max-width: 240px;
    background: color-mix(in srgb, var(--accent) 15%, transparent);
    color: var(--label);
  }
  .session-tab.active:hover {
    background: color-mix(in srgb, var(--accent) 15%, transparent);
    color: var(--label);
  }

  .session-tab .session-dot {
    width: 6px; height: 6px;
    border-radius: 50%;
    background: var(--ok);
    box-shadow: none;
    flex-shrink: 0;
    transition: background 0.3s, box-shadow 0.3s;
  }
  .session-tab .session-dot.connecting {
    background: var(--warn);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--warn) 20%, transparent);
    animation: pulse 1.4s ease-in-out infinite;
  }
  .session-tab .session-dot.thinking {
    background: var(--accent);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 20%, transparent);
    animation: pulse 1.4s ease-in-out infinite;
  }
  .session-tab .session-dot.error {
    background: var(--err);
    box-shadow: none;
  }
  /* Background work (workflows, routines, agents) running for this chat */
  .session-tab .session-dot.pending {
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 35%, transparent);
    animation: pulse 1.4s ease-in-out infinite;
  }

  .session-tab .session-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  /* Inline rename input replaces the title span when editing */
  .session-tab .session-rename {
    background: var(--fill);
    border: 1px solid var(--hairline);
    border-radius: var(--r-ctl);
    padding: 1px 4px;
    font-size: 13px;
    font-weight: 500;
    color: var(--label);
    outline: none;
    width: 90px;
    min-width: 0;
    font-family: inherit;
  }
  .session-tab.active .session-rename {
    background: var(--fill);
    color: var(--label);
  }
  .session-tab .session-rename:focus-visible {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 18%, transparent);
  }

  .session-tab .session-close {
    position: relative;
    width: 18px; height: 18px;
    margin: 0 2px;
    border-radius: var(--r-capsule);
    border: none;
    background: transparent;
    color: var(--label-2);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    flex-shrink: 0;
    opacity: 0;
    pointer-events: none;
    transition: background 0.12s, opacity 0.12s;
  }
  .session-tab .session-close::before {
    content: "";
    position: absolute;
    inset: -2px;
  }
  .session-tab:hover .session-close,
  .session-tab:focus-within .session-close {
    opacity: 1;
    pointer-events: auto;
  }
  .session-tab .session-close:hover {
    background: var(--fill-hover);
    opacity: 1;
  }
  .session-tab .session-close:active { background: var(--fill-press); }

  /* Header controls */
  #session-add-btn, #sessions-btn, #routines-btn, #fullscreen-btn, #close-btn {
    width: 24px; height: 24px;
    border-radius: var(--r-ctl);
    border: none;
    background: transparent;
    color: var(--label-2);
    cursor: pointer;
    display: flex; align-items: center; justify-content: center;
    flex-shrink: 0;
    padding: 0;
    transition: background var(--t-fast), color var(--t-fast);
  }
  #session-add-btn svg, #sessions-btn svg, #routines-btn svg, #fullscreen-btn svg, #close-btn svg {
    width: 14px;
    height: 14px;
  }
  #routines-btn { width: auto; padding: 0 6px; gap: 3px; font-size: 11px; }
  #routines-btn.hidden, #sessions-btn.hidden { display: none; }
  /* Model · effort and running cost of the active chat, under the input */
  #usage-chip {
    display: flex; align-items: center; gap: 4px;
    min-width: 0;
  }
  #usage-chip.hidden { display: none; }
  #usage-model {
    min-width: 0; padding: 0 4px; margin-left: -4px;
    border: none; border-radius: var(--r-ctl); background: transparent;
    color: inherit; font: inherit; cursor: pointer;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
    transition: background var(--t-fast);
  }
  #usage-model:hover { background: var(--fill-hover); }
  #usage-model:empty { display: none; }
  #usage-total { flex-shrink: 0; white-space: nowrap; font-variant-numeric: tabular-nums; }
  #session-add-btn:hover:not(:disabled),
  #sessions-btn:hover,
  #routines-btn:hover, #fullscreen-btn:hover, #close-btn:hover {
    background: var(--fill-hover);
    color: var(--label-2);
  }
  #session-add-btn:active:not(:disabled),
  #sessions-btn:active,
  #fullscreen-btn:active, #close-btn:active {
    background: var(--fill-press);
  }
  #session-add-btn:focus-visible,
  #sessions-btn:focus-visible,
  #fullscreen-btn:focus-visible, #close-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  #session-add-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  /* ── Create-session inline panel (drops down from header) ───────────────── */
  #session-create-panel {
    display: none;
    position: relative;
    /* Above the later `#sidebar > *` siblings (all z-index: 1), or #messages
       paints over the tag suggestions that overhang it. */
    z-index: 20;
    align-items: flex-start;
    gap: 6px;
    padding: 7px 10px;
    background: transparent;
    box-shadow: 0 0.5px 0 var(--hairline);
    flex-shrink: 0;
  }
  #session-create-panel.visible { display: flex; }
  #session-create-panel input {
    height: 28px;
    background: var(--fill);
    border: none;
    border-radius: var(--r-ctl);
    padding: 0 8px;
    font: 400 13px/1 var(--font-text);
    color: var(--label);
    outline: none;
    box-shadow: 0 0 0 0.5px var(--hairline);
    min-width: 0;
  }
  #session-create-panel input::placeholder { color: var(--label-2); }
  #session-create-panel input:focus-visible {
    box-shadow: 0 0 0 1px var(--accent),
                0 0 0 3px color-mix(in srgb, var(--accent) 18%, transparent);
  }
  #session-create-panel #sc-title  { flex: 0 0 110px; }
  #session-create-panel .sc-agent-field {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  #session-create-panel #sc-tag { width: 100%; }
  #sc-tag-meta {
    min-height: 14px;
    padding: 0 8px;
    color: var(--label-2);
    font-size: 11px;
    line-height: 1.25;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  #session-create-panel button {
    height: 28px;
    border: none;
    background: var(--accent);
    color: var(--on-accent);
    cursor: pointer;
    border-radius: var(--r-ctl);
    padding: 0 12px;
    font-family: var(--font-text);
    font-size: 13px;
    font-weight: 500;
    transition: opacity var(--t-fast), color var(--t-fast), background var(--t-fast);
    flex-shrink: 0;
  }
  #session-create-panel #sc-create:hover { opacity: 0.88; }
  #session-create-panel #sc-create:active { opacity: 0.76; }
  #session-create-panel button.secondary {
    background: transparent;
    color: var(--label-2);
    padding: 0 4px;
  }
  #session-create-panel button.secondary:hover {
    background: var(--fill-hover);
    color: var(--label);
  }
  #session-create-panel button.secondary:active { background: var(--fill-press); }

  /* Agent tag autocomplete — same sheet as the slash-command dropdown, but
     dropping down from the tag input instead of up from the prompt box. */
  #sc-suggest {
    display: none;
    position: absolute;
    top: 100%;
    left: 126px; right: 10px;
    margin-top: 4px;
    max-height: 240px;
    overflow-y: auto;
    background: var(--glass);
    border-radius: var(--r-card);
    box-shadow: var(--shadow-float), var(--glass-shine);
    z-index: 10;
    padding: 4px;
  }
  #sc-suggest.visible { display: block; animation: menu-pop 0.25s var(--spring); }
  #sc-suggest::-webkit-scrollbar { width: 3px; }
  #sc-suggest::-webkit-scrollbar-thumb { background: var(--label-4); border-radius: 2px; }
  #sc-suggest .cmd-name { font-family: var(--font-text); font-size: 13px; }
  #sc-suggest .cmd-desc { color: var(--label-2); font-size: 11px; }
  #sc-suggest .cmd-item.active {
    background: color-mix(in srgb, var(--accent) 15%, transparent);
    color: var(--label);
  }
  #sc-suggest .cmd-item.active .cmd-name { color: var(--label); }
  #sc-suggest .cmd-item.active .cmd-desc { color: var(--label-2); }
  #sc-suggest .cmd-item:hover:not(.active) { background: var(--fill-hover); }

  @keyframes pulse {
    0%, 100% { opacity: 1; }
    50%       { opacity: 0.25; }
  }

  #fullscreen-btn.active {
    color: var(--accent);
    background: color-mix(in srgb, var(--accent) 15%, transparent);
  }

  /* ── Copy button — macOS frosted pill, top-right of bubble ───────────────── */
  .msg-bubble { position: relative; }
  .msg-copy {
    position: absolute;
    top: 6px; right: 6px;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 3px 7px;
    border: none;
    border-radius: 20px;
    background: rgba(255,255,255,0.72);
    -webkit-backdrop-filter: blur(8px);
    backdrop-filter: blur(8px);
    box-shadow: 0 1px 3px rgba(0,0,0,0.12), 0 0 0 0.5px rgba(0,0,0,0.08);
    color: rgba(60,60,67,0.75);
    font-size: 10px;
    font-weight: 500;
    letter-spacing: 0.01em;
    cursor: pointer;
    opacity: 0;
    transition: opacity 0.15s, background 0.12s, color 0.12s;
    pointer-events: none;
  }
  .msg-copy:hover { background: rgba(255,255,255,0.92); color: rgba(60,60,67,1); }
  @media (prefers-color-scheme: dark) {
    .msg-copy {
      background: rgba(58,58,60,0.82);
      box-shadow: 0 1px 3px rgba(0,0,0,0.35), 0 0 0 0.5px rgba(255,255,255,0.08);
      color: rgba(235,235,245,0.65);
    }
    .msg-copy:hover { background: rgba(72,72,74,0.92); color: rgba(235,235,245,0.9); }
  }
  .msg.agent:hover .msg-copy,
  .msg.user:hover  .msg-copy { opacity: 1; pointer-events: auto; }
  /* User bubbles can be tiny ("ok") — icon-only circle so the pill never
     dwarfs the bubble. */
  .msg.user .msg-copy { padding: 5px; border-radius: 50%; }
  .msg.user .msg-copy span { display: none; }
  .msg-copy.copied { color: var(--dot-ok); opacity: 1; }
  /* Agent bubbles carry Reply next to Copy: the pair sits where Copy alone sits
     on user bubbles. The row lets clicks through until its pills show. */
  .msg-actions {
    position: absolute;
    top: 6px; right: 6px;
    display: flex;
    gap: 4px;
    pointer-events: none;
  }
  .msg-actions .msg-copy { position: static; }

  /* Show more button below collapsed bubbles */
  .msg-bubble.collapsed {
    max-height: 220px;
    overflow: hidden;
    mask-image: linear-gradient(to bottom, black 55%, transparent 100%);
    -webkit-mask-image: linear-gradient(to bottom, black 55%, transparent 100%);
  }
  .msg-show-more {
    align-self: flex-start;
    background: none;
    border: none;
    color: var(--accent);
    font-size: 11.5px;
    cursor: pointer;
    padding: 2px 4px;
    border-radius: 5px;
    transition: background 0.12s;
  }
  .msg-show-more:hover { background: rgba(0,0,0,0.06); }
  @media (prefers-color-scheme: dark) {
    .msg-show-more:hover { background: rgba(255,255,255,0.08); }
  }

  /* ── Messages ───────────────────────────────────────────────────────────── */
  #messages {
    flex: 1;
    overflow-y: auto;
    padding: 14px 12px 6px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    scroll-behavior: smooth;
    overscroll-behavior: contain;
  }

  #messages::-webkit-scrollbar { width: 3px; }
  #messages::-webkit-scrollbar-track { background: transparent; }
  #messages::-webkit-scrollbar-thumb {
    background: var(--scrollbar);
    border-radius: 2px;
  }
  .session-messages {
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-height: 100%;
  }

  /* ── Chat search (⌘F) ───────────────────────────────────────────────────── */
  #chat-search, #past-sessions {
    display: flex;
    flex-direction: column;
    border-bottom: 1px solid var(--divider);
    flex-shrink: 0;
  }
  #chat-search.hidden, #past-sessions.hidden { display: none; }
  #cs-bar, #ps-bar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 10px;
    color: var(--text-secondary);
  }
  #cs-input, #ps-input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: transparent;
    font: inherit;
    font-size: 12.5px;
    color: var(--text-primary);
    padding: 2px 0;
  }
  #cs-count {
    font-size: 11px;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
  }
  #cs-bar button, #ps-bar button {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    cursor: pointer;
    border-radius: 5px;
    width: 20px;
    height: 20px;
    line-height: 1;
    font-size: 12px;
    flex-shrink: 0;
  }
  #cs-bar button:hover, #ps-bar button:hover { background: var(--hover-bg); color: var(--text-primary); }
  #cs-results, #ps-results {
    max-height: 220px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  #cs-results::-webkit-scrollbar, #ps-results::-webkit-scrollbar { width: 3px; }
  #cs-results::-webkit-scrollbar-thumb, #ps-results::-webkit-scrollbar-thumb { background: var(--scrollbar); border-radius: 2px; }
  #cs-results:empty, #ps-results:empty { display: none; }
  .cs-hit {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 6px 10px;
    cursor: pointer;
    border-top: 1px solid var(--divider);
  }
  .cs-hit:hover, .cs-hit.active { background: var(--hover-bg); }
  .cs-hit-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 10.5px;
    color: var(--text-secondary);
  }
  .cs-hit-chat {
    max-width: 40%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--accent);
  }
  .cs-hit-snippet {
    font-size: 12px;
    color: var(--text-primary);
    line-height: 1.4;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .cs-hit-snippet mark {
    background: var(--accent);
    color: #fff;
    border-radius: 2px;
    padding: 0 1px;
  }
  #cs-empty, #ps-empty {
    padding: 10px;
    font-size: 12px;
    color: var(--text-secondary);
    text-align: center;
  }

  /* Sentinel at the top of a partially-mounted log. */
  /* `.session-messages` is a plain block, so this centers by margin rather
     than align-self. */
  .msg-more {
    display: block;
    width: fit-content;
    margin: 0 auto 10px;
    border: none;
    font: inherit;
    font-size: 11px;
    color: var(--text-secondary);
    padding: 4px 10px;
    border-radius: var(--r-capsule);
    background: var(--hover-bg);
    cursor: pointer;
  }
  .msg-more:hover { color: var(--text-primary); }

  /* Brief flash on the message a search hit jumped to. */
  @keyframes chat-hit-flash {
    0%   { background: color-mix(in srgb, var(--accent) 28%, transparent); }
    100% { background: transparent; }
  }
  .chat-hit {
    animation: chat-hit-flash 1.6s ease-out;
    border-radius: 10px;
  }

  /* ── Welcome screen (empty session) ─────────────────────────────────────── */
  #welcome {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    flex: 1;
    padding: 28px 20px 20px;
    text-align: center;
    gap: 6px;
    opacity: 1;
    transition: opacity 0.25s ease;
  }
  #welcome.hidden { opacity: 0; pointer-events: none; position: absolute; }
  #welcome-icon { margin-bottom: 8px; line-height: 0; color: var(--brand); }
  #welcome-icon svg { width: 40px; height: 40px; }
  #welcome-title {
    font-family: -apple-system, "SF Pro Display", "Helvetica Neue", sans-serif;
    font-size: 21px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--text-primary);
    margin-bottom: 2px;
  }
  #welcome-desc {
    font-size: 12px;
    line-height: 1.5;
    color: var(--text-secondary);
    max-width: 250px;
    margin-bottom: 16px;
  }
  #welcome-suggestions {
    display: flex;
    flex-direction: column;
    gap: 7px;
    width: 100%;
    max-width: 270px;
    margin-bottom: 20px;
  }
  /* Glass capsule chips — float on hover with a springy lift */
  .suggestion-btn {
    display: block;
    width: 100%;
    padding: 9px 14px;
    border: none;
    border-radius: 16px;
    background: var(--input-bg);
    box-shadow: 0 0 0 0.5px var(--input-border), inset 0 1px 0 var(--card-hi),
                0 1px 4px rgba(0,0,0,0.04);
    color: var(--text-secondary);
    font-size: 12px;
    line-height: 1.4;
    text-align: left;
    cursor: pointer;
    transition: transform 0.3s var(--spring), box-shadow 0.2s ease, color 0.15s, background 0.15s;
  }
  .suggestion-btn:hover {
    background: rgba(0, 122, 255, 0.08);
    color: var(--text-primary);
    transform: translateY(-1px);
    box-shadow: 0 0 0 0.5px rgba(0,122,255,0.30), inset 0 1px 0 var(--card-hi),
                0 4px 14px rgba(0,0,0,0.08);
  }
  .suggestion-btn:active { transform: translateY(0) scale(0.98); }
  #welcome-shortcuts {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11px;
    color: var(--text-tertiary);
  }
  .shortcut-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .shortcut-row kbd {
    display: inline-block;
    min-width: 42px;
    padding: 1px 6px;
    border-radius: 6px;
    background: var(--md-code-bg);
    box-shadow: 0 0 0 0.5px var(--md-code-border), inset 0 1px 0 var(--card-hi);
    font-family: inherit;
    font-size: 10px;
    text-align: center;
    color: var(--text-secondary);
  }
  .shortcut-row span { color: var(--text-tertiary); }

  .msg { display: flex; flex-direction: column; gap: 3px; }

  .msg-label {
    display: flex;
    align-items: baseline;
    gap: 6px;
    padding: 0 4px;
  }
  .msg-label .msg-who {
    font-size: 11px;
    font-weight: 600;
    letter-spacing: -0.005em;
    color: var(--label-2);
  }
  .msg-label .msg-time {
    font-size: 11px;
    font-weight: 400;
    letter-spacing: 0.01em;
    color: var(--label-2);
    font-variant-numeric: tabular-nums;
  }
  .msg.user  .msg-label { justify-content: flex-end; }
  .msg.user .msg-label .msg-who,
  .msg.error .msg-label .msg-who,
  .msg.specialist .msg-label .msg-who { color: var(--label-2); opacity: 1; }

  /* Bubbles — solid material cards (HIG: no glass stacked on glass), depth
     comes from a specular inner top edge + soft ambient shadow. */
  .msg-bubble {
    padding: 9px 13px;
    border-radius: 18px;
    line-height: 1.55;
    word-break: break-word;
    font-size: 13px;
  }

  .msg.user .msg-bubble {
    background: var(--user-bg);
    border-bottom-right-radius: 6px;
    color: var(--text-primary);
    align-self: flex-end;
    max-width: 90%;
    white-space: pre-wrap;
    box-shadow: inset 0 0 0 1px var(--user-border), inset 0 1px 0 rgba(255,255,255,0.25);
    transition: box-shadow 0.15s, background 0.15s;
  }
  .msg.user .msg-bubble blockquote {
    margin: 6px 0;
    border-inline-start: 3px solid var(--accent);
    padding: 3px 0 3px 10px;
    color: var(--text-secondary);
  }
  .msg.user .msg-bubble blockquote:first-child { margin-top: 0; }
  .msg.user .msg-bubble:hover {
    box-shadow: inset 0 0 0 1px var(--user-border), inset 0 1px 0 rgba(255,255,255,0.25),
                0 2px 8px rgba(0,122,255,0.13);
  }

  .msg.agent .msg-bubble {
    background: var(--agent-bg);
    border-bottom-left-radius: 6px;
    color: var(--text-primary);
    align-self: flex-start;
    max-width: 100%;
    box-shadow: inset 0 0 0 1px var(--agent-border), inset 0 1px 0 var(--card-hi),
                0 1px 4px rgba(0,0,0,0.04);
    transition: box-shadow 0.15s, background 0.15s;
    /* no white-space: pre-wrap — markdown renders HTML */
  }
  .msg.agent .msg-bubble:hover {
    box-shadow: inset 0 0 0 1px var(--agent-border), inset 0 1px 0 var(--card-hi),
                0 3px 12px rgba(0,0,0,0.08);
  }
  @media (prefers-color-scheme: dark) {
    .msg.agent .msg-bubble       { box-shadow: inset 0 0 0 1px var(--agent-border), inset 0 1px 0 var(--card-hi), 0 1px 4px rgba(0,0,0,0.20); }
    .msg.agent .msg-bubble:hover { box-shadow: inset 0 0 0 1px var(--agent-border), inset 0 1px 0 var(--card-hi), 0 3px 12px rgba(0,0,0,0.35); }
  }

  .msg.error .msg-bubble {
    background: var(--error-bg);
    border: 1px solid var(--error-border);
    border-radius: 12px;
    color: var(--error-text);
    font-size: 12px;
    white-space: pre-wrap;
  }

  /* ── Markdown content inside agent bubbles ──────────────────────────────── */
  .msg.agent .msg-bubble p { margin: 0 0 8px; }
  .msg.agent .msg-bubble p:last-child { margin-bottom: 0; }
  .play-video {
    font: inherit; color: var(--accent); text-decoration: underline; cursor: pointer;
    padding: 0; border: 0; background: transparent;
  }
  .play-video:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  /* Markdown images: fit the bubble, keep aspect ratio, small images stay native size */
  .msg.agent .msg-bubble img {
    max-width: 100%;
    height: auto;
  }

  .msg.agent .msg-bubble h1,
  .msg.agent .msg-bubble h2,
  .msg.agent .msg-bubble h3,
  .msg.agent .msg-bubble h4 {
    font-weight: 600;
    line-height: 1.3;
    margin: 12px 0 5px;
    color: var(--text-primary);
  }
  .msg.agent .msg-bubble h1:first-child,
  .msg.agent .msg-bubble h2:first-child,
  .msg.agent .msg-bubble h3:first-child { margin-top: 0; }
  .msg.agent .msg-bubble h1 { font-size: 15px; }
  .msg.agent .msg-bubble h2 { font-size: 14px; }
  .msg.agent .msg-bubble h3 { font-size: 13px; }
  .msg.agent .msg-bubble h4 { font-size: 12.5px; }

  .msg.agent .msg-bubble ul,
  .msg.agent .msg-bubble ol {
    margin: 4px 0 8px 18px;
    padding: 0;
  }
  .msg.agent .msg-bubble li { margin: 2px 0; }
  .msg.agent .msg-bubble li p { margin: 0; }

  /* Inline code */
  .msg.agent .msg-bubble code {
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    font-size: 11.5px;
    background: var(--md-code-bg);
    border: 1px solid var(--md-code-border);
    border-radius: 4px;
    padding: 1px 5px;
  }

  /* Code blocks */
  .msg.agent .msg-bubble pre {
    background: var(--md-pre-bg);
    border: 1px solid var(--md-code-border);
    border-radius: 8px;
    padding: 10px 12px;
    margin: 6px 0 8px;
    overflow-x: auto;
  }
  .msg.agent .msg-bubble pre::-webkit-scrollbar { height: 3px; }
  .msg.agent .msg-bubble pre::-webkit-scrollbar-thumb {
    background: var(--scrollbar);
    border-radius: 2px;
  }
  .msg.agent .msg-bubble pre code {
    background: none;
    border: none;
    padding: 0;
    font-size: 11.5px;
    line-height: 1.6;
    color: var(--text-primary);
  }

  /* Code block wrapper (custom renderer) */
  .msg.agent .msg-bubble .code-block {
    position: relative;
    margin: 6px 0 8px;
  }
  .msg.agent .msg-bubble .code-block .code-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 3px 6px 3px 12px;
    background: var(--md-code-border);
    border-radius: 8px 8px 0 0;
    border: 1px solid var(--md-code-border);
    border-bottom: none;
    min-height: 22px;
  }
  .code-lang {
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, monospace;
    font-size: 10px;
    font-weight: 500;
    color: var(--text-secondary);
  }
  .code-copy {
    display: flex;
    align-items: center;
    gap: 3px;
    margin-left: auto;
    padding: 2px 6px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-tertiary);
    font-size: 10px;
    font-weight: 500;
    cursor: pointer;
    opacity: 0;
    transition: opacity 0.15s, color 0.12s, background 0.12s;
  }
  .code-block:hover .code-copy { opacity: 1; }
  .code-copy:hover { background: var(--md-code-bg); color: var(--text-primary); }
  .code-copy.copied { color: #34c759; opacity: 1; }
  /* pre inside code-block: top corners handled by header */
  .msg.agent .msg-bubble .code-block pre {
    margin: 0;
    border-radius: 0 0 8px 8px;
    border-top: none;
  }

  /* Blockquote */
  .msg.agent .msg-bubble blockquote {
    border-left: 3px solid var(--md-blockquote);
    margin: 6px 0;
    padding: 2px 0 2px 10px;
    color: var(--text-secondary);
  }

  /* Horizontal rule */
  .msg.agent .msg-bubble hr {
    border: none;
    border-top: 1px solid var(--md-hr);
    margin: 10px 0;
  }

  /* Tables */
  .msg.agent .msg-bubble table {
    border-collapse: collapse;
    width: 100%;
    font-size: 12px;
    margin: 6px 0 8px;
  }
  .msg.agent .msg-bubble th,
  .msg.agent .msg-bubble td {
    border: 1px solid var(--md-table-border);
    padding: 5px 9px;
    text-align: left;
  }
  .msg.agent .msg-bubble th {
    background: var(--md-table-head);
    font-weight: 600;
  }

  /* Links */
  .msg.agent .msg-bubble a {
    color: var(--accent);
    text-decoration: none;
  }
  .msg.agent .msg-bubble a:hover { text-decoration: underline; }

  /* Strong / em */
  .msg.agent .msg-bubble strong { font-weight: 600; }
  .msg.agent .msg-bubble em     { font-style: italic; }

  /* ── A2UI surface bubble ──────────────────────────────────────────────── */
  /* Inline UI surfaces rendered from `render_ui` envelopes. Per A2UI v0.9 the
     surface persists across events — a button click only unblocks the agent's
     current `render_ui` call; the bubble stays alive until the agent emits
     `deleteSurface`. While the agent is processing the event we briefly lock
     interaction and show a "processing" overlay; the next envelope clears it. */
  .msg.ui .msg-bubble {
    background: var(--agent-bg);
    border: 1px solid var(--agent-border);
    border-radius: 14px;
    padding: 0;
    overflow: hidden;
    align-self: stretch;
    max-width: 100%;
    transition: opacity 0.2s, filter 0.2s;
  }
  /* In-flight: agent has the event, hasn't pushed an update yet. Dim slightly,
     suspend pointer events, show a non-modal "Processing…" pill. Lifts as soon
     as the next envelope for this surface arrives. */
  .msg.ui.resolved .msg-bubble { opacity: 0.96; }
  .msg.ui.resolved .a2ui-body { pointer-events: none; position: relative; }
  .msg.ui.resolved .a2ui-body::after {
    content: "Processing…";
    position: absolute;
    top: 10px;
    right: 12px;
    padding: 3px 10px;
    background: rgba(0, 0, 0, 0.55);
    color: #fff;
    border-radius: var(--r-capsule);
    font-size: var(--fs-caption);
    font-weight: 500;
    letter-spacing: 0.02em;
    pointer-events: none;
    z-index: 5;
    animation: a2ui-pulse 1.4s ease-in-out infinite;
  }
  @media (prefers-color-scheme: light) {
    .msg.ui.resolved .a2ui-body::after { background: rgba(0, 0, 0, 0.7); }
  }
  @keyframes a2ui-pulse {
    0%, 100% { opacity: 0.85; }
    50% { opacity: 0.55; }
  }
  .msg.ui.resolved .a2ui-btn,
  .msg.ui.resolved .a2ui-chip,
  .msg.ui.resolved .a2ui-tab,
  .msg.ui.resolved .a2ui-modal-close { opacity: 0.7; }
  .msg.ui.resolved .a2ui-field input,
  .msg.ui.resolved .a2ui-field textarea { opacity: 0.85; }
  /* An open popup covers the whole sidebar, so it must close even when its card
     locks under it. Only its content is locked. */
  .msg.ui.resolved .a2ui-modal-overlay { pointer-events: auto; }
  .msg.ui.resolved .a2ui-modal-panel > :not(.a2ui-modal-close) { pointer-events: none; }

  /* ── Cards that wait for the user ───────────────────────────────────────── */
  /* A card with an unanswered question stands above the message box, one at a
     time, until it is answered or skipped. A line in the chat holds its place. */
  #waiting {
    display: flex;
    flex-direction: column;
    flex-shrink: 0;
    max-height: 40vh;
    border-top: 2px solid var(--accent);
    outline: none;
  }
  #waiting[hidden] { display: none; }
  #waiting:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  #waiting-head {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    padding: 6px 12px 2px;
    font-size: var(--fs-caption);
  }
  #waiting-title { flex: 1; min-width: 0; font-weight: 600; color: var(--text-primary); }
  #waiting-count { color: var(--text-secondary); font-variant-numeric: tabular-nums; }
  #waiting-head .a2ui-btn { padding: 3px 10px; font-size: var(--fs-caption); }
  #waiting.single .waiting-step { display: none; }
  #waiting-card { min-height: 0; overflow-y: auto; overscroll-behavior: contain; }
  #waiting-card .msg-label { display: none; }
  #waiting-card .msg-bubble { border: none; border-radius: 0; background: none; box-shadow: none; }
  #waiting-card .a2ui-body { padding-top: 6px; }
  .ask-pointer {
    align-self: flex-start;
    max-width: 100%;
    padding: 5px 10px;
    border: 1px solid var(--agent-border);
    border-radius: 10px;
    background: none;
    color: var(--text-secondary);
    font: inherit;
    font-size: var(--fs-caption);
    text-align: start;
    overflow-wrap: anywhere;
    cursor: pointer;
  }
  .ask-pointer:hover, .ask-pointer:focus-visible { border-color: var(--accent); }
  .ask-pointer span { color: var(--text-primary); }
  .a2ui-body { padding: 12px 14px; }
  .a2ui-resolved-note {
    padding: 5px 10px;
    border-top: 1px solid var(--divider);
    font-size: 10.5px;
    color: var(--text-secondary);
    background: var(--fill);
  }
  .a2ui-card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 9px 10px;
    border-radius: 10px;
    border: 1px solid var(--hairline);
    background: var(--fill);
  }
  .a2ui-body > .a2ui-card {
    border: none;
    background: none;
    border-radius: 0;
    padding: 0;
  }
  .a2ui-col { display: flex; flex-direction: column; gap: 8px; }
  .a2ui-row { display: flex; flex-direction: row; flex-wrap: wrap; gap: 6px; align-items: center; }
  .a2ui-text { font-size: var(--fs-body); line-height: 1.55; color: var(--text-primary); white-space: pre-wrap; }
  .a2ui-loading { color: var(--text-secondary); font-size: 12px; }
  .a2ui-md { font-size: var(--fs-body); line-height: 1.55; color: var(--text-primary); }
  .a2ui-md h1, .a2ui-md h2, .a2ui-md h3, .a2ui-md h4 {
    margin: 0 0 4px;
    font-weight: 600;
    line-height: 1.3;
    color: var(--text-primary);
  }
  .a2ui-md h1 { font-size: 16px; }
  .a2ui-md h2 { font-size: 14.5px; }
  .a2ui-md h3 { font-size: 13.5px; }
  .a2ui-md h4 { font-size: 12.5px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-secondary); }
  .a2ui-md p { margin: 0 0 6px; }
  .a2ui-md p:last-child { margin-bottom: 0; }
  .a2ui-md code,
  .a2ui-md-code {
    font-family: var(--font-mono);
    font-size: 11.5px;
    background: var(--md-code-bg);
    border: 1px solid var(--md-code-border);
    border-radius: 4px;
    padding: 1px 5px;
  }
  .a2ui-md pre,
  .a2ui-md-pre {
    background: var(--md-pre-bg);
    border: 1px solid var(--md-code-border);
    border-radius: var(--r-ctl);
    padding: 8px 10px;
    margin: 5px 0;
    overflow-x: auto;
    font-size: 11.5px;
  }
  .a2ui-md pre code,
  .a2ui-md-pre code {
    background: none;
    border: none;
    padding: 0;
    font-size: inherit;
  }
  .a2ui-md a { color: var(--accent); text-decoration: none; }
  .a2ui-md ul, .a2ui-md ol { margin: 4px 0 6px 18px; padding: 0; }
  .a2ui-md li { margin: 2px 0; }
  .a2ui-md blockquote,
  .a2ui-md-quote {
    border-left: 3px solid var(--md-blockquote);
    margin: 6px 0;
    padding: 3px 0 3px 10px;
    color: var(--text-secondary);
  }
  .a2ui-md a:hover { text-decoration: underline; }
  .a2ui-img { max-width: 100%; border-radius: 6px; display: block; }
  .a2ui-field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: var(--fs-body);
  }
  .a2ui-label {
    font-size: var(--fs-body);
    font-weight: 500;
    color: var(--text-secondary);
  }
  .a2ui-field input[type="text"],
  .a2ui-field input[type="email"],
  .a2ui-field input[type="password"],
  .a2ui-field input[type="number"],
  .a2ui-field input[type="tel"],
  .a2ui-field input[type="date"],
  .a2ui-field input[type="datetime-local"],
  .a2ui-field input[type="time"],
  .a2ui-field input[type="search"],
  .a2ui-field textarea {
    padding: 6px 9px;
    border-radius: 7px;
    border: 1px solid var(--input-border);
    background: var(--input-bg);
    color: var(--text-primary);
    font-family: inherit;
    font-size: var(--fs-body);
    outline: none;
    box-shadow: var(--input-shadow);
    transition: border-color var(--t-fast), box-shadow var(--t-fast);
  }
  .a2ui-field textarea { resize: vertical; min-height: 60px; }
  .a2ui-field input:focus,
  .a2ui-field textarea:focus {
    border-color: var(--input-focus-border);
    box-shadow: 0 0 0 2.5px color-mix(in srgb, var(--accent) 13%, transparent);
  }
  .a2ui-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    font-size: var(--fs-body);
    color: var(--text-primary);
  }
  .a2ui-check[hidden] { display: none; }
  .a2ui-check input { margin: 0; cursor: pointer; }
  .a2ui-slider-row { display: flex; align-items: center; gap: 8px; }
  .a2ui-slider-row input[type="range"] { flex: 1; accent-color: var(--accent); }
  .a2ui-slider-val {
    font-variant-numeric: tabular-nums;
    color: var(--text-secondary);
    font-size: var(--fs-caption);
    min-width: 24px;
    text-align: right;
  }
  .a2ui-list { display: flex; gap: 6px; }
  .a2ui-list-vertical { flex-direction: column; }
  .a2ui-list-horizontal {
    flex-direction: row;
    overflow-x: auto;
    scrollbar-width: none;
    padding-bottom: 2px;
  }
  .a2ui-list-horizontal::-webkit-scrollbar { display: none; }
  .a2ui-list-horizontal > * { flex: 0 0 auto; max-width: 220px; }
  .a2ui-divider { background: var(--divider); margin: 4px 0; }
  .a2ui-divider-horizontal { height: 1px; width: 100%; }
  .a2ui-divider-vertical { width: 1px; align-self: stretch; min-height: 16px; margin: 0 4px; }
  .a2ui-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    vertical-align: middle;
    color: inherit;
  }
  /* A name outside the catalog has no glyph, so its text shows as a quiet chip. */
  .a2ui-icon.missing {
    min-width: 16px;
    padding: 0 5px;
    height: 16px;
    border-radius: 4px;
    border: 1px solid var(--divider);
    color: var(--text-tertiary);
    font-size: 9.5px;
    font-weight: 500;
    letter-spacing: 0.01em;
  }
  .a2ui-video, .a2ui-audio audio { width: 100%; max-width: 100%; border-radius: var(--r-ctl); display: block; }
  .a2ui-audio { display: flex; flex-direction: column; gap: 4px; }
  /* Text variants (catalog: caption, body) */
  .a2ui-text-caption { font-size: var(--fs-caption); color: var(--text-secondary); line-height: 1.4; }
  .a2ui-text-body { font-size: var(--fs-body); line-height: 1.55; color: var(--text-primary); }
  /* Image variants */
  .a2ui-img-icon { width: 16px; height: 16px; }
  .a2ui-img-avatar { width: 36px; height: 36px; border-radius: 50%; object-fit: cover; }
  .a2ui-img-smallFeature  { max-height: 80px;  width: auto; }
  .a2ui-img-mediumFeature { max-height: 160px; width: auto; }
  .a2ui-img-largeFeature  { max-height: 240px; width: auto; }
  .a2ui-img-header { width: 100%; max-height: 180px; object-fit: cover; }
  /* Choice variants */
  .a2ui-choice .a2ui-check-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 6px 8px;
    border-radius: var(--r-ctl);
    border: 1px solid var(--input-border);
    background: var(--input-bg);
  }
  .a2ui-chip-row { display: flex; flex-wrap: wrap; gap: 6px; }
  .a2ui-chip {
    padding: 4px 10px;
    border-radius: var(--r-capsule);
    border: 1px solid var(--input-border);
    background: var(--input-bg);
    color: var(--text-primary);
    font-size: var(--fs-body);
    cursor: pointer;
    transition: background var(--t-fast), border-color var(--t-fast), color var(--t-fast);
  }
  .a2ui-chip:hover { border-color: var(--input-focus-border); }
  .a2ui-chip.on {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent);
  }
  /* Tabs */
  .a2ui-tabs { display: flex; flex-direction: column; gap: 6px; }
  .a2ui-tabs-bar {
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--r-ctl);
    background: var(--fill);
    border: 1px solid var(--hairline);
    overflow-x: auto;
    scrollbar-width: thin;
  }
  .a2ui-tab {
    flex: 1 0 auto;
    white-space: nowrap;
    padding: 5px 10px;
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-family: inherit;
    font-size: var(--fs-body);
    font-weight: 600;
    border-radius: 6px;
    cursor: pointer;
    transition: background var(--t-fast), color var(--t-fast);
  }
  .a2ui-tab:hover { color: var(--text-primary); }
  .a2ui-tab.active {
    background: var(--glass-solid);
    color: var(--text-primary);
    box-shadow: 0 0 0 0.5px var(--hairline), 0 1px 3px rgba(0,0,0,0.08);
  }
  .a2ui-tabs-pane { padding: 4px 2px; }
  /* Modal */
  .a2ui-modal-trigger-wrap { display: inline-flex; }
  .a2ui-modal-overlay {
    position: fixed;
    inset: 0;
    background: rgba(0,0,0,0.50);
    z-index: 9998;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    animation: a2ui-modal-fade 0.18s ease-out;
  }
  /* An overlay's z-index counts only inside the layers around it. The dimmed
     card would put later messages over the popup, and #messages the composer. */
  .msg.ui.resolved .msg-bubble:has(.a2ui-modal-overlay) { opacity: 1; }
  #messages:has(.a2ui-modal-overlay), #waiting:has(.a2ui-modal-overlay) { z-index: 2; }
  @keyframes a2ui-modal-fade { from { opacity: 0; } to { opacity: 1; } }
  .a2ui-modal-panel {
    position: relative;
    max-width: 560px;
    width: 100%;
    max-height: 80vh;
    overflow: auto;
    border-radius: 14px;
    background: var(--glass-solid);
    border: 1px solid var(--glass-border);
    box-shadow: var(--glass-shadow);
    padding: 16px 16px 14px;
  }
  .a2ui-modal-close {
    position: absolute;
    top: 6px;
    right: 8px;
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 50%;
    background: transparent;
    color: var(--text-tertiary);
    font-size: 18px;
    line-height: 1;
    cursor: pointer;
  }
  .a2ui-modal-close:hover { background: var(--md-code-bg); color: var(--text-primary); }
  .a2ui-btn {
    padding: 6px 13px;
    border-radius: var(--r-ctl);
    border: 1px solid transparent;
    font-family: inherit;
    font-size: var(--fs-body);
    font-weight: 600;
    cursor: pointer;
    transition: filter var(--t-fast), box-shadow var(--t-fast), transform 0.08s;
    color: var(--on-accent);
  }
  .a2ui-btn:active:not(:disabled) { transform: translateY(0.5px); }
  .a2ui-btn .a2ui-text,
  .a2ui-btn .a2ui-md,
  .a2ui-btn .a2ui-icon { color: inherit; background: none; font-size: inherit; font-weight: inherit; }
  .a2ui-btn .a2ui-md p { margin: 0; }
  .a2ui-btn:disabled { opacity: 0.4; cursor: not-allowed; }
  .a2ui-btn.primary { background: var(--accent); }
  .a2ui-btn.primary:hover:not(:disabled) { filter: brightness(1.07); box-shadow: 0 1px 6px color-mix(in srgb, var(--accent) 22%, transparent); }
  /* The catalog's standard control: a real Tahoe fill, not the flat grey of a
     code block, so an ordinary button never reads as a disabled one. */
  .a2ui-btn.default {
    background: var(--fill-hover);
    border-color: var(--input-border);
    color: var(--text-primary);
  }
  .a2ui-btn.default:hover:not(:disabled) { background: var(--fill-press); }
  .a2ui-btn.default:active:not(:disabled) { background: var(--fill-press); }
  .a2ui-btn.borderless {
    background: transparent;
    border-color: transparent;
    color: var(--accent);
    padding: 4px 6px;
  }
  .a2ui-btn.borderless:hover:not(:disabled) { text-decoration: underline; }

  .oauth-cards { display: flex; flex-direction: column; gap: 6px; }
  .oauth-cards:empty { display: none; }
  .oauth-card {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    padding: 6px 10px;
    border: 1px solid var(--agent-border);
    border-radius: 10px;
    background: var(--agent-bg);
    color: var(--text-primary);
    font-size: var(--fs-caption);
    overflow-wrap: anywhere;
  }
  .oauth-card .oauth-text { flex: 1 1 14em; min-width: 0; }
  .oauth-card .a2ui-btn { padding: 3px 10px; font-size: var(--fs-caption); }
  .oauth-card [hidden] { display: none; }
  .oauth-card button[aria-disabled="true"] { opacity: 0.55; cursor: default; }
  .oauth-card button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .session-tab[data-oauth] .session-dot {
    box-shadow: 0 0 0 2px var(--warn);
  }
  .a2ui-check-msg {
    display: block;
    margin-top: 3px;
    font-size: var(--fs-caption);
    line-height: 1.35;
    color: var(--error-text);
  }
  .a2ui-choice-filter {
    margin-bottom: 4px;
    font-family: inherit;
    font-size: var(--fs-body);
  }
  /* Text renders Markdown per the v1.0 catalog, so it can't also pre-wrap. */
  .a2ui-text.a2ui-md { white-space: normal; }
  .a2ui-unknown {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 7px;
    padding: 8px 10px;
    border-radius: var(--r-ctl);
    background: var(--error-bg);
    color: var(--error-text);
    font-size: var(--fs-body);
  }
  .a2ui-toast {
    position: fixed;
    left: 50%;
    bottom: 24px;
    transform: translateX(-50%);
    padding: 7px 13px;
    border-radius: var(--r-ctl);
    background: rgba(0,0,0,0.82);
    color: white;
    font-size: 12px;
    z-index: 9999;
    box-shadow: 0 4px 16px rgba(0,0,0,0.32);
    pointer-events: none;
    opacity: 0;
    transition: opacity 0.18s;
  }
  .a2ui-toast.show { opacity: 1; }

  /* ── Activity feed — live tool stream during a turn ─────────────────────── */
  .activity-feed {
    display: none;
    flex-direction: column;
    gap: 1px;
    padding: 4px 0 6px;
  }
  .activity-feed.visible { display: flex; }

  /* Tahoe-style header: 3-dot bounce + shimmer label + turn elapsed. It is
     the whole feed by default, like a collapsed steps group; a click lists
     the steps. */
  .activity-header {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 2px 4px 5px;
    border-radius: 11px;
    cursor: pointer;
    user-select: none;
    -webkit-user-select: none;
    transition: background 0.12s;
  }
  .activity-header:hover { background: var(--hover-bg); }
  .activity-steps {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--text-tertiary);
  }
  .activity-feed.expanded .tool-group-chevron { transform: rotate(90deg); }
  .activity-feed:not(.expanded) > .tool-item { display: none; }
  .activity-dots {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .activity-dots span {
    width: 5px; height: 5px;
    border-radius: 50%;
    background: var(--text-tertiary);
    animation: dot-bounce 1.3s ease-in-out infinite;
  }
  .activity-dots span:nth-child(2) { animation-delay: 0.20s; }
  .activity-dots span:nth-child(3) { animation-delay: 0.40s; }
  @keyframes dot-bounce {
    0%, 80%, 100% { transform: translateY(0);    opacity: 0.30; }
    40%           { transform: translateY(-4px); opacity: 0.90; }
  }
  .activity-label {
    font-size: 11px;
    font-weight: 500;
    background: linear-gradient(90deg,
      var(--text-tertiary) 30%, var(--text-primary) 50%, var(--text-tertiary) 70%);
    background-size: 200% 100%;
    -webkit-background-clip: text;
    background-clip: text;
    -webkit-text-fill-color: transparent;
    animation: label-shimmer 2.4s linear infinite;
  }
  @keyframes label-shimmer {
    from { background-position: 200% 0; }
    to   { background-position: -200% 0; }
  }
  .activity-elapsed {
    font-size: 10px;
    color: var(--text-tertiary);
    font-variant-numeric: tabular-nums;
    margin-left: 2px;
    opacity: 0.7;
  }

  /* Tool item = row + the calls a `code` script made + inline expandable
     detail (live feed and steps group) */
  .tool-item { display: flex; flex-direction: column; min-width: 0; }
  .tool-row {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 3px 5px;
    font-size: 11px;
    color: var(--text-secondary);
    animation: tool-in 0.25s ease-out;
    overflow: hidden;
    cursor: pointer;
    border-radius: 6px;
    transition: background 0.12s;
  }
  .tool-row:hover {
    background: var(--hover-bg);
  }
  @keyframes tool-in {
    from { opacity: 0; transform: translateY(4px); }
    to   { opacity: 1; transform: translateY(0); }
  }
  .tool-row.done {
    opacity: 0.55;
    transition: opacity 0.3s ease, background 0.12s;
  }
  .tool-row.failed {
    color: var(--error-text);
    opacity: 0.8;
  }

  /* Kind icon — tinted rounded square with stroke glyph (Tahoe) */
  .tool-kind {
    width: 16px; height: 16px;
    border-radius: 5px;
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    color: #8e8e93;
    background: rgba(142, 142, 147, 0.14);
  }
  .tool-kind svg { width: 10px; height: 10px; display: block; }
  .tool-kind.read    { color: #34c759; background: rgba(52, 199, 89, 0.14); }
  .tool-kind.edit    { color: #ff9500; background: rgba(255, 149, 0, 0.14); }
  .tool-kind.delete  { color: #ff3b30; background: rgba(255, 59, 48, 0.14); }
  .tool-kind.search  { color: #5856d6; background: rgba(88, 86, 214, 0.14); }
  .tool-kind.execute { color: #007aff; background: rgba(0, 122, 255, 0.14); }
  .tool-kind.think   { color: #af52de; background: rgba(175, 82, 222, 0.14); }
  .tool-kind.fetch   { color: #30b0c7; background: rgba(48, 176, 199, 0.14); }
  .tool-kind.move    { color: #ff2d55; background: rgba(255, 45, 85, 0.14); }
  @media (prefers-color-scheme: dark) {
    .tool-kind.read    { color: #30d158; }
    .tool-kind.edit    { color: #ff9f0a; }
    .tool-kind.delete  { color: #ff453a; }
    .tool-kind.search  { color: #5e5ce6; }
    .tool-kind.execute { color: #0a84ff; }
    .tool-kind.think   { color: #bf5af2; }
    .tool-kind.fetch   { color: #40c8e0; }
    .tool-kind.move    { color: #ff375f; }
  }
  .tool-row.running .tool-kind { animation: kind-pulse 1.4s ease-in-out infinite; }
  @keyframes kind-pulse {
    0%, 100% { opacity: 1; }
    50%      { opacity: 0.4; }
  }

  .tool-title {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* MCP server name of a tool (`kind` carries it) — muted prefix before the title */
  .tool-server {
    flex-shrink: 0;
    max-width: 30%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-tertiary);
    font-size: 10px;
  }
  /* Transient API-retry notice in the live feed — not a step, never persisted */
  .tool-row.retry-row { color: var(--warn); cursor: default; }
  .tool-row.retry-row:hover { background: transparent; }
  .tool-kind.retry {
    color: var(--warn);
    background: color-mix(in srgb, var(--warn) 14%, transparent);
    font-size: 10px;
    font-weight: 700;
  }
  .tool-time {
    flex-shrink: 0;
    font-variant-numeric: tabular-nums;
    color: var(--text-tertiary);
    font-size: 10px;
  }
  .tool-check, .tool-fail {
    flex-shrink: 0;
    width: 11px; height: 11px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    line-height: 0;
  }
  .tool-check svg, .tool-fail svg { width: 100%; height: 100%; }
  .tool-check { color: var(--dot-ok); }
  .tool-fail  { color: var(--dot-err); }
  /* A `tap` step carries its run's role and status (specialist.js); `order`
     keeps the badge between the title and the time. */
  .tool-row[data-run]::after {
    content: attr(data-run);
    flex-shrink: 0;
    max-width: 55%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-tertiary);
    font-size: 10px;
  }
  .tool-row[data-run] .tool-time,
  .tool-row[data-run] .tool-check,
  .tool-row[data-run] .tool-fail { order: 1; }
  .tool-row.run-failed::after { color: var(--error-text); }
  .tool-row.run-live::after { animation: kind-pulse 1.4s ease-in-out infinite; }
  .tap-run-log {
    font-size: 11px;
    line-height: 1.45;
    color: var(--text-primary);
    word-break: break-word;
  }
  .tap-run-log p { margin: 0 0 6px; }
  .tap-run-log p:last-child { margin-bottom: 0; }

  /* Inline expandable detail under a tool row — inset well, no hairline box */
  .tool-detail {
    display: none;
    margin: 1px 5px 5px 28px;
    padding: 8px 10px;
    background: var(--md-pre-bg);
    border-radius: 10px;
    box-shadow: inset 0 1px 2px rgba(0,0,0,0.05);
    min-width: 0;
    animation: tool-in 0.25s var(--spring);
  }
  .tool-item.expanded .tool-detail { display: block; }
  .tool-detail-title {
    font-size: 10px;
    font-weight: 600;
    color: var(--text-tertiary);
    margin: 8px 0 3px;
  }
  .tool-detail-title:first-child { margin-top: 0; }
  .tool-detail pre {
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, monospace;
    font-size: 10px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 180px;
    overflow-y: auto;
    color: var(--text-primary);
  }
  .tool-detail pre::-webkit-scrollbar { width: 3px; }
  .tool-detail pre::-webkit-scrollbar-thumb { background: var(--scrollbar); border-radius: 2px; }
  .tool-loc {
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, monospace;
    font-size: 10px;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* A code step's Script / Output fold under the rows of calls it made */
  .tool-detail summary.tool-detail-title { cursor: pointer; list-style: none; user-select: none; }
  .tool-detail summary.tool-detail-title::-webkit-details-marker { display: none; }
  .tool-detail summary.tool-detail-title::before {
    content: '▸';
    display: inline-block;
    margin-right: 4px;
    color: var(--text-tertiary);
    transition: transform 0.15s ease;
  }
  .tool-detail details[open] > summary.tool-detail-title::before { transform: rotate(90deg); }
  /* Calls a `code` script made, listed under its row */
  .tool-calls { margin: 0 5px 2px 28px; min-width: 0; }
  .tool-calls:empty { display: none; }
  .tool-call {
    display: flex;
    align-items: baseline;
    gap: 5px;
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, monospace;
    font-size: 10px;
    line-height: 1.5;
    color: var(--text-secondary);
  }
  .tool-call-arrow { color: var(--text-tertiary); }
  .tool-call-args { min-width: 0; color: var(--text-tertiary); word-break: break-word; }
  .tool-call-mark { margin-left: auto; display: inline-flex; align-items: center; color: var(--ok); }
  .tool-call.failed .tool-call-mark { color: var(--error-text); }
  /* Only under a step that is still running: in a finished or restored step
     a call without a result was interrupted. */
  .tool-row.running + .tool-calls .tool-call.running .tool-call-arrow { animation: kind-pulse 1.4s ease-in-out infinite; }

  /* ── Steps group — quiet inline disclosure while collapsed; becomes a
     floating glass capsule only when expanded ──────────────────────────── */
  .tool-group {
    position: relative;
    align-self: flex-start;
    max-width: 100%;
    min-width: 0;
    background: transparent;
    border-radius: 14px;
    overflow: hidden;
    transition: background 0.25s ease, box-shadow 0.25s ease;
  }
  .tool-group.expanded {
    background: var(--agent-bg);
    box-shadow: 0 0 0 0.5px var(--agent-border), 0 3px 12px rgba(0,0,0,0.08);
    align-self: stretch;
    overflow: visible;
    margin-bottom: 5px;
    z-index: 1;
  }
  .tool-group-header {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 10px 3px 6px;
    border-radius: 11px;
    font-size: 11px;
    color: var(--text-tertiary);
    cursor: pointer;
    user-select: none;
    -webkit-user-select: none;
    transition: background 0.12s, color 0.12s;
  }
  .tool-group-header:hover { color: var(--text-secondary); background: var(--hover-bg); }
  .tool-group.expanded .tool-group-header {
    border-radius: 0;
    padding: 5px 11px 5px 9px;
    color: var(--text-secondary);
  }
  .tool-group.expanded .tool-group-header:hover { background: var(--hover-bg); }
  .tool-group-chevron {
    display: flex;
    color: var(--text-tertiary);
    transition: transform 0.3s var(--spring);
  }
  .tool-group.expanded .tool-group-chevron { transform: rotate(90deg); }
  .tool-group-count { font-weight: 500; }
  .tool-group-fail { color: var(--dot-err); }
  .tool-group-time {
    color: var(--text-tertiary);
    font-variant-numeric: tabular-nums;
    font-size: 10px;
  }
  .tool-group-list {
    display: none;
    flex-direction: column;
    gap: 1px;
    padding: 3px 6px 6px;
    border-top: 1px solid var(--divider);
  }
  .tool-group.expanded .tool-group-list { display: flex; }

  /* ── Specialist reports — quiet native disclosure, collapsed by default ─ */
  .specialist-report {
    align-self: flex-start;
    width: 100%;
    max-width: 100%;
    min-width: 0;
  }
  .specialist-report-details {
    width: 100%;
    max-width: 100%;
  }
  .specialist-report-summary {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    padding: 3px 10px 3px 6px;
    border-radius: 11px;
    color: var(--text-tertiary);
    cursor: pointer;
    font-size: 11px;
    list-style: none;
    user-select: none;
    -webkit-user-select: none;
    transition: background 0.12s, color 0.12s;
  }
  .specialist-report-summary::-webkit-details-marker { display: none; }
  .specialist-report-summary:hover {
    color: var(--text-secondary);
    background: var(--hover-bg);
  }
  .specialist-report-chevron {
    display: flex;
    flex-shrink: 0;
    color: var(--text-tertiary);
    transition: transform 0.3s var(--spring);
  }
  .specialist-report-details[open] .specialist-report-chevron { transform: rotate(90deg); }
  .specialist-report-who {
    flex-shrink: 0;
    color: var(--label-2);
    font-size: 11px;
    font-weight: 600;
    letter-spacing: -0.005em;
  }
  .specialist-report-title {
    min-width: 0;
    overflow: hidden;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .specialist-report-details.failed .specialist-report-status { color: var(--error-text); }
  .specialist-report-preview {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: var(--text-tertiary);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .specialist-report-time {
    flex-shrink: 0;
    margin-left: auto;
    color: var(--label-2);
    font-size: 11px;
    font-weight: 400;
    font-variant-numeric: tabular-nums;
    letter-spacing: 0.01em;
  }
  .msg.agent .msg-bubble.specialist-report-body {
    margin-top: 3px;
    padding: 8px 11px;
    border-radius: 12px;
    font-size: 12px;
  }
  /* What the runtime wrote for the model (a job's output, a monitor's batch):
     shown as it arrived, never as Markdown. */
  .specialist-report-output {
    max-height: 240px;
    overflow-y: auto;
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, monospace;
    font-size: 11px;
    line-height: 1.45;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--text-secondary);
  }
  .specialist-report-output::-webkit-scrollbar { width: 3px; }
  .specialist-report-output::-webkit-scrollbar-thumb { background: var(--scrollbar); border-radius: 2px; }
  .specialist-report-input {
    margin-bottom: 8px;
    color: var(--text-secondary);
  }
  .specialist-report-input > summary {
    color: var(--text-tertiary);
    cursor: pointer;
    font-size: 10.5px;
    font-weight: 500;
  }
  .specialist-report-input-text {
    margin-top: 4px;
    padding: 6px 8px;
    border: 1px solid var(--md-code-border);
    border-radius: 8px;
    background: var(--md-pre-bg);
    color: var(--text-secondary);
    font-size: 11px;
    line-height: 1.45;
    white-space: pre-wrap;
    word-break: break-word;
  }
  /* Reasoning block body — the summary reuses the specialist-report look */
  .reasoning-body {
    max-height: 200px;
    overflow-y: auto;
    margin: 3px 0 4px 6px;
    padding: 6px 10px;
    border-radius: 10px;
    background: var(--md-pre-bg);
    color: var(--text-secondary);
    font-size: 11px;
    line-height: 1.45;
    white-space: pre-wrap;
    word-break: break-word;
  }
  /* Per-turn usage line under an agent message */
  .turn-usage {
    align-self: flex-start;
    padding: 0 6px;
    color: var(--text-tertiary);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }

  /* ── Input area ─────────────────────────────────────────────────────────── */
  #input-area {
    flex-shrink: 0;
    padding: 10px 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    position: relative;
  }
  #composer-meta {
    display: flex; justify-content: space-between; align-items: center; gap: 8px;
    padding: 0 10px;
    color: var(--label-2);
    font-size: 11px;
    line-height: 1.3;
  }
  #composer-hint { flex-shrink: 0; margin-left: auto; }

  /* ── Slash command dropdown — floating glass sheet with springy pop ──── */
  #cmd-dropdown {
    display: none;
    position: absolute;
    bottom: 100%;
    left: 4px; right: 4px;
    margin-bottom: 4px;
    max-height: 200px;
    overflow-y: auto;
    background: var(--glass-solid);
    border-radius: 14px;
    /* Inset rim instead of ::before ring — this element scrolls */
    box-shadow: var(--glass-shadow), inset 0 1px 0 var(--rim-hi), inset 0 0 0 0.5px var(--rim-lo);
    z-index: 10;
    padding: 4px;
  }
  #cmd-dropdown.visible { display: block; animation: menu-pop 0.25s var(--spring); }
  @keyframes menu-pop {
    from { opacity: 0; transform: translateY(5px) scale(0.97); }
    to   { opacity: 1; transform: translateY(0)   scale(1); }
  }
  #cmd-dropdown::-webkit-scrollbar { width: 3px; }
  #cmd-dropdown::-webkit-scrollbar-thumb { background: var(--scrollbar); border-radius: 2px; }

  .cmd-item {
    padding: 6px 10px;
    border-radius: 9px;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .cmd-item.active {
    background: var(--accent);
    color: #fff;
  }
  .cmd-item:hover:not(.active) {
    background: var(--input-border);
  }
  .cmd-name {
    font-size: 13px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  .cmd-item.active .cmd-name { color: #fff; }
  .cmd-desc {
    font-size: 11px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cmd-item.active .cmd-desc { color: rgba(255,255,255,0.75); }
  /* `>` picker rows are answer lines: prose, one line each. */
  .cmd-item.quote .cmd-name {
    font-weight: 400;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* ── Command output (Tahoe — minimal chrome, hairline dividers) ─── */
  .cmd-output {
    font-size: 11.5px;
    line-height: 1.45;
    color: var(--text-primary);
  }
  /* Subtle slash-tag, not a banner */
  .cmd-output-header {
    display: inline-block;
    font-family: 'SF Mono', Monaco, monospace;
    font-size: 10px;
    font-weight: 600;
    color: var(--text-tertiary);
    margin-bottom: 6px;
    letter-spacing: 0;
    text-transform: none;
  }
  /* Generic fallback table — flat, no borders */
  .cmd-output-table { width: 100%; border-collapse: collapse; margin: 0; }
  .cmd-output-table tr { border-bottom: 1px solid var(--divider); }
  .cmd-output-table tr:last-child { border-bottom: none; }
  .msg.agent .msg-bubble .cmd-output-table td {
    border: none;
    border-bottom: 0;
  }
  .msg.agent .msg-bubble .cmd-output-table .cmd-output-key {
    padding: 3px 10px 3px 0;
  }
  .msg.agent .msg-bubble .cmd-output-table .cmd-output-val {
    padding: 3px 0;
  }
  .cmd-output-key {
    padding: 3px 10px 3px 0;
    color: var(--text-tertiary);
    font-size: 11px;
    white-space: nowrap;
    vertical-align: top;
    width: 1%;
  }
  .cmd-output-val {
    padding: 3px 0;
    color: var(--text-primary);
    font-size: 11.5px;
    word-break: break-word;
  }
  .cmd-output-val.null { color: var(--text-tertiary); font-style: italic; }
  .cmd-output-val.bool-true { color: #34c759; }
  .cmd-output-val.bool-false { color: var(--text-tertiary); }
  .cmd-output-val.number { font-variant-numeric: tabular-nums; }
  .cmd-output-nested {
    margin: 2px 0;
    padding: 2px 0 2px 8px;
    border-left: 1px solid var(--divider);
    font-size: 11px;
    min-width: 0;
  }
  .cmd-output-pre {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: inherit;
    color: inherit;
  }
  .cmd-records { display: flex; flex-direction: column; }
  .cmd-record {
    min-width: 0;
    padding: 5px 0;
    border-bottom: 1px solid var(--divider);
  }
  .cmd-record:last-child { border-bottom: none; }
  .cmd-record > .cmd-output-table { margin: 0; }
  .cmd-record > .cmd-output-table > tbody > tr:last-child { border-bottom: none; }
  .cmd-output-list { margin: 0; padding-left: 16px; }
  .cmd-output-list li { margin: 1px 0; font-size: 11.5px; }
  .cmd-output-single-list { display: flex; flex-direction: column; gap: 2px; }
  .cmd-output-list-label {
    font-size: 11px;
    font-weight: 600;
    color: var(--text-tertiary);
  }

  /* Section title — quiet sentence-case group header */
  .cmd-section-title {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-secondary);
    margin: 10px 0 4px;
  }
  .cmd-section-title:first-child { margin-top: 0; }

  /* Switch — single inline line, no card */
  .cmd-switch {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    font-size: 11.5px;
  }
  .cmd-switch-label {
    font-size: 11px;
    font-weight: 600;
    color: var(--text-secondary);
    margin-right: 2px;
  }
  .cmd-arrow {
    color: var(--text-tertiary);
    font-size: 11px;
  }
  .cmd-current {
    font-size: 10px;
    color: var(--text-tertiary);
    margin-left: 2px;
    font-style: italic;
  }

  /* Pills — mono token highlights */
  .cmd-pill {
    display: inline-block;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--divider);
    color: var(--text-primary);
    font-size: 11px;
    font-weight: 500;
    font-family: 'SF Mono', Monaco, monospace;
  }
  .cmd-pill.accent {
    background: rgba(0, 122, 255, 0.12);
    color: var(--accent);
    font-weight: 600;
  }
  .cmd-pill.muted {
    background: transparent;
    color: var(--text-tertiary);
    text-decoration: line-through;
    text-decoration-color: var(--text-tertiary);
  }

  /* Stats — inline strip with vertical hairline separators */
  .cmd-stats {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    margin: 2px 0;
  }
  .cmd-stat {
    display: flex;
    flex-direction: column;
    justify-content: center;
    padding: 5px 8px;
    min-width: 0;
  }
  .cmd-stat:nth-child(odd) {
    padding-left: 0;
    border-right: 1px solid var(--divider);
  }
  .cmd-stat:nth-child(even) { padding-right: 0; }
  .cmd-stat:only-child { border: none; padding-left: 0; }
  .cmd-stat-label {
    font-size: 10.5px;
    font-weight: 500;
    color: var(--text-tertiary);
    line-height: 1.2;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cmd-stat-val {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
    font-variant-numeric: tabular-nums;
    line-height: 1.3;
    white-space: normal;
    overflow-wrap: anywhere;
    overflow: hidden;
  }
  .cmd-stat.accent .cmd-stat-val { color: var(--accent); }
  .cmd-stat.success .cmd-stat-val { color: #34c759; }
  .cmd-stat-sub {
    font-size: 9.5px;
    color: var(--text-tertiary);
    line-height: 1.2;
  }

  /* Chips — flat, mono, tight */
  .cmd-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
  }
  .cmd-chip {
    display: inline-block;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--divider);
    color: var(--text-secondary);
    font-size: 10.5px;
    font-family: 'SF Mono', Monaco, monospace;
    border: none;
  }
  .cmd-chip.active {
    background: rgba(0, 122, 255, 0.14);
    color: var(--accent);
    font-weight: 600;
  }

  /* Items — hairline rows, no card per item */
  .cmd-items {
    display: flex;
    flex-direction: column;
  }
  .cmd-item-row {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 4px 0;
    border-bottom: 1px solid var(--divider);
    font-size: 11.5px;
  }
  .cmd-item-row:last-child { border-bottom: none; }
  .cmd-item-row.stack {
    flex-direction: column;
    align-items: stretch;
    gap: 2px;
  }
  .cmd-item-head {
    display: flex;
    align-items: baseline;
    gap: 6px;
    flex-wrap: wrap;
  }
  .cmd-item-name {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-primary);
    font-family: 'SF Mono', Monaco, monospace;
    flex-shrink: 0;
  }
  .cmd-item-row:not(.stack) .cmd-item-name {
    min-width: 90px;
  }
  .cmd-item-desc {
    font-size: 11px;
    color: var(--text-secondary);
    line-height: 1.45;
    flex: 1;
  }
  .cmd-item-meta {
    font-size: 9.5px;
    color: var(--text-tertiary);
  }

  /* Agent runs — dense enough for the sidebar, with stable aligned columns. */
  .cmd-agent-row { padding: 6px 0; }
  .cmd-agent-row .cmd-item-head { align-items: center; }
  .cmd-agent-id {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font: 9.5px 'SF Mono', Monaco, monospace;
    color: var(--text-tertiary);
  }
  .cmd-agent-facts {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 8px;
    color: var(--text-secondary);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }
  .cmd-agent-path, .cmd-agent-action {
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: 10px;
    color: var(--text-tertiary);
  }
  .cmd-agent-action { color: var(--text-secondary); }
  .cmd-agent-action::before { content: '↳ '; color: var(--text-tertiary); }

  /* Quota rows used by /usage. */
  .cmd-quotas { display: flex; flex-direction: column; gap: 7px; }
  .cmd-quota-head {
    display: grid;
    grid-template-columns: minmax(62px, 1fr) auto;
    gap: 8px;
    align-items: baseline;
    margin-bottom: 3px;
    font-size: 10.5px;
  }
  .cmd-quota-name { color: var(--text-secondary); font-weight: 600; }
  .cmd-quota-value { color: var(--text-tertiary); font-variant-numeric: tabular-nums; }
  .cmd-quota-track {
    height: 4px;
    overflow: hidden;
    border-radius: 999px;
    background: var(--divider);
  }
  .cmd-quota-fill {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
  }
  .cmd-quota-fill.warn { background: #ff9500; }
  .cmd-quota-fill.err { background: #ff3b30; }

  /* Badges — small, flat */
  .cmd-badge {
    display: inline-block;
    padding: 0 6px;
    border-radius: 5px;
    font-size: 10px;
    font-weight: 600;
    line-height: 15px;
    vertical-align: middle;
  }
  .cmd-badge.ok      { background: rgba(52, 199, 89, 0.16);  color: #1f8f3a; }
  .cmd-badge.warn    { background: rgba(255, 149, 0, 0.16);  color: #b65b00; }
  .cmd-badge.err     { background: rgba(255, 59, 48, 0.16);  color: #c1271d; }
  .cmd-badge.info    { background: rgba(0, 122, 255, 0.14);  color: var(--accent); }
  .cmd-badge.muted   { background: var(--divider);           color: var(--text-tertiary); }
  @media (prefers-color-scheme: dark) {
    .cmd-badge.ok    { color: #69db7c; }
    .cmd-badge.warn  { color: #ffb454; }
    .cmd-badge.err   { color: #ff6961; }
  }

  /* Toast — inline glyph + text, no panel */
  .cmd-toast {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    color: var(--text-primary);
  }
  .cmd-toast-icon {
    color: #34c759;
    width: 13px; height: 13px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    line-height: 0;
    flex-shrink: 0;
  }
  .cmd-toast-icon svg { width: 100%; height: 100%; }
  .cmd-toast.err .cmd-toast-icon { color: #ff3b30; }
  .cmd-error-text { color: #c1271d; }
  @media (prefers-color-scheme: dark) {
    .cmd-error-text { color: #ff6961; }
  }

  /* Empty state — quiet hairline note */
  .cmd-empty {
    padding: 4px 0;
    color: var(--text-tertiary);
    font-size: 11px;
    font-style: italic;
  }

  /* Tool tags inline (mcp servers) */
  .cmd-tools-inline {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
  }
  .cmd-tool-tag {
    font-size: 9.5px;
    padding: 0 5px;
    border-radius: 3px;
    background: var(--divider);
    color: var(--text-tertiary);
    font-family: 'SF Mono', Monaco, monospace;
    line-height: 14px;
  }

  /* Markdown passthrough — tighter typography */
  .cmd-md {
    font-size: 11.5px;
    line-height: 1.5;
  }
  .cmd-md p { margin: 4px 0; }
  .cmd-md h1, .cmd-md h2, .cmd-md h3 {
    font-size: 12px;
    margin: 8px 0 4px;
    font-weight: 600;
  }
  .cmd-md table {
    width: 100%;
    border-collapse: collapse;
    font-size: 11px;
    margin: 4px 0;
  }
  .cmd-md th, .cmd-md td {
    padding: 3px 6px;
    border-bottom: 1px solid var(--divider);
    text-align: left;
    overflow-wrap: anywhere;
    vertical-align: top;
  }
  .msg.agent .msg-bubble .cmd-md th,
  .msg.agent .msg-bubble .cmd-md td {
    border: none;
    border-bottom: 1px solid var(--divider);
  }
  .cmd-md th {
    color: var(--text-secondary);
    font-weight: 600;
    font-size: 10.5px;
  }

  /* Floating glass capsule — no border, depth from shadow + specular rim */
  #input-row {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    background: var(--input-bg);
    border-radius: 22px;
    padding: 9px 9px 9px 11px;
    box-shadow: 0 0 0 0.5px var(--input-border), var(--float-shadow);
    transition: box-shadow 0.25s ease, transform 0.3s var(--spring);
  }

  #input-row:focus-within {
    transform: translateY(-1px);
    box-shadow: 0 0 0 1px var(--input-focus-border), var(--float-shadow),
                0 0 0 4px rgba(0, 122, 255, 0.12);
  }

  #prompt-input {
    flex: 1;
    background: transparent;
    border: none;
    outline: none;
    color: var(--text-primary);
    font-family: inherit;
    font-size: 13px;
    line-height: 1.5;
    resize: none;
    max-height: 120px;
    min-height: 20px;
    overflow-y: auto;
    caret-color: var(--accent);
  }
  #prompt-input::placeholder { color: var(--text-tertiary); }
  #prompt-input::-webkit-scrollbar { width: 3px; }
  #prompt-input::-webkit-scrollbar-thumb {
    background: var(--scrollbar);
    border-radius: 2px;
  }

  #prompt-ghost-wrap {
    position: relative;
    flex: 1;
    min-height: 20px;
  }
  #prompt-ghost-wrap #prompt-input {
    position: relative;
    z-index: 1;
    width: 100%;
    background: transparent;
  }
  #prompt-ghost {
    position: absolute;
    top: 0; left: 0; right: 0;
    min-height: 20px;
    font-family: inherit;
    font-size: 13px;
    line-height: 1.5;
    color: var(--text-tertiary);
    pointer-events: none;
    white-space: pre-wrap;
    word-wrap: break-word;
    overflow: hidden;
    z-index: 0;
    opacity: 0.5;
    max-height: 1.5em;
  }

  #attach-wrap {
    position: relative;
    flex-shrink: 0;
  }
  #attach-btn {
    width: 28px; height: 28px;
    border-radius: 50%;
    border: none;
    background: transparent;
    color: var(--label-2);
    cursor: pointer;
    display: flex; align-items: center; justify-content: center;
    transition: background 0.15s, color 0.15s;
    padding: 0;
  }
  #attach-btn:hover { background: var(--hover-bg); color: var(--text-primary); }
  #attach-btn:active { transform: scale(0.88); }

  #attach-menu {
    display: none;
    position: absolute;
    bottom: calc(100% + 8px);
    left: 0;
    background: var(--glass-bg);
    -webkit-backdrop-filter: blur(40px) saturate(1.6);
    backdrop-filter: blur(40px) saturate(1.6);
    border-radius: 14px;
    padding: 4px;
    box-shadow: 0 0 0 0.5px var(--input-border), var(--float-shadow);
    z-index: 10;
    min-width: 130px;
  }
  #attach-menu.visible { display: flex; flex-direction: column; animation: menu-pop 0.25s var(--spring); }
  .attach-option {
    display: flex; align-items: center; gap: 8px;
    padding: 7px 10px;
    border: none; background: transparent;
    color: var(--text-primary);
    font-family: inherit; font-size: 12px;
    border-radius: 7px;
    cursor: pointer;
    white-space: nowrap;
    transition: background 0.12s;
  }
  .attach-option:hover { background: var(--hover-bg); }
  .attach-option svg { color: var(--text-secondary); flex-shrink: 0; }

  .doc-chip {
    display: flex; align-items: center; gap: 4px;
    padding: 4px 8px;
    background: var(--input-border);
    border-radius: 8px;
    font-size: 11px;
    color: var(--text-secondary);
    max-width: 160px;
  }
  .doc-chip span {
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .doc-chip .rm {
    width: 22px; height: 22px; border-radius: 50%;
    background: rgba(0,0,0,0.15); color: var(--text-secondary);
    font-size: 11px; line-height: 22px; text-align: center;
    cursor: pointer; border: none; padding: 0; flex-shrink: 0;
  }

  #image-preview {
    display: none;
    gap: 6px;
    padding: 6px 8px 0;
    flex-wrap: wrap;
  }
  #image-preview.visible { display: flex; }
  .img-thumb {
    position: relative;
    width: 48px; height: 48px;
    border-radius: 8px;
    overflow: hidden;
    border: 1px solid var(--input-border);
  }
  .img-thumb img { width: 100%; height: 100%; object-fit: cover; }
  .img-thumb .rm {
    position: absolute; top: -1px; right: -1px;
    width: 22px; height: 22px; border-radius: 50%;
    background: rgba(0,0,0,0.6); color: var(--on-accent);
    font-size: 11px; line-height: 22px; text-align: center;
    cursor: pointer; border: none; padding: 0;
  }

  .msg-bubble img.chat-img {
    max-width: 100%;
    border-radius: 8px;
    margin-top: 6px;
    display: block;
  }

  /* Gel button: vertical gradient + specular top edge + accent glow */
  #send-btn {
    width: 28px; height: 28px;
    border-radius: 50%;
    border: none;
    background: linear-gradient(180deg, #2e9bff 0%, var(--accent) 55%, #0070e8 100%);
    box-shadow: inset 0 1px 0 rgba(255,255,255,0.45), 0 2px 8px rgba(0,122,255,0.35);
    color: var(--on-accent);
    cursor: pointer;
    display: flex; align-items: center; justify-content: center;
    flex-shrink: 0;
    transition: opacity 0.15s, transform 0.3s var(--spring), box-shadow 0.2s ease, filter 0.15s;
    opacity: 0.28;
    pointer-events: none;
  }
  #send-btn.active              { opacity: 1; pointer-events: auto; }
  #send-btn.active:hover        { filter: brightness(1.08); box-shadow: inset 0 1px 0 rgba(255,255,255,0.45), 0 3px 12px rgba(0,122,255,0.50); }
  #send-btn.active:active       { transform: scale(0.88); }
  /* Stop mode — red gel, pulsing */
  #send-btn.stop-mode {
    background: linear-gradient(180deg, #ff6259 0%, #ff3b30 55%, #e02d23 100%);
    box-shadow: inset 0 1px 0 rgba(255,255,255,0.40), 0 2px 8px rgba(255,59,48,0.40);
    border-radius: 50%;
    opacity: 1;
    pointer-events: auto;
    animation: stop-pulse 1.2s ease-in-out infinite;
  }
  #send-btn.stop-mode:hover     { filter: brightness(1.06); }
  #send-btn.stop-mode:active    { transform: scale(0.88); }
  #send-btn.stop-mode .send-icon { display: none; }
  #send-btn.stop-mode .stop-icon { display: block; }
  #send-btn .stop-icon          { display: none; }
  @keyframes stop-pulse {
    0%, 100% { opacity: 1; }
    50% { opacity: 0.7; }
  }

  /* ── Message queue ───────────────────────────────────────────────────────── */
  #queue-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .queue-item {
    display: flex;
    align-items: center;
    gap: 6px;
    background: var(--agent-bg);
    border: 1px solid var(--agent-border);
    border-radius: 10px;
    padding: 5px 8px 5px 10px;
    font-size: 11.5px;
    color: var(--text-secondary);
    animation: queue-in 0.15s ease;
    transition: background 0.12s, border-color 0.12s;
  }
  .queue-item:hover {
    background: rgba(0,0,0,0.04);
    border-color: rgba(0,0,0,0.11);
  }
  @media (prefers-color-scheme: dark) {
    .queue-item:hover {
      background: rgba(255,255,255,0.07);
      border-color: rgba(255,255,255,0.13);
    }
  }
  @keyframes queue-in {
    from { opacity: 0; transform: translateY(4px); }
    to   { opacity: 1; transform: translateY(0); }
  }
  .queue-item-text {
    flex: 1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    font-style: italic;
  }
  .queue-item-label {
    font-size: 10px;
    color: var(--text-tertiary);
    flex-shrink: 0;
  }
  .queue-remove {
    flex-shrink: 0;
    width: 16px; height: 16px;
    border: none;
    background: none;
    color: var(--text-tertiary);
    cursor: pointer;
    border-radius: 4px;
    display: flex; align-items: center; justify-content: center;
    padding: 0;
    transition: background 0.12s, color 0.12s;
  }
  .queue-remove:hover { background: rgba(0,0,0,0.07); color: var(--text-primary); }
  @media (prefers-color-scheme: dark) {
    .queue-remove:hover { background: rgba(255,255,255,0.10); }
  }
  /* Lock input when queue is full */
  #input-row.locked {
    opacity: 0.45;
    pointer-events: none;
    cursor: not-allowed;
  }
  #input-row.locked textarea {
    pointer-events: none;
    user-select: none;
    -webkit-user-select: none;
    cursor: not-allowed;
  }
</style>
</head>
<body>
<div id="sidebar">

  <div id="resize-handle" role="separator" aria-label="Resize sidebar" aria-orientation="vertical" tabindex="0"></div>

  <!-- Header — session tabs strip -->
  <div id="header">
    <span id="header-logo" title="Octopus" aria-hidden="true">/* ICON_OCTOPUS_BRAND */</span>
    <div id="session-strip" role="tablist" aria-label="ACP sessions"></div>
    <button id="session-add-btn" type="button" title="New session" aria-label="New session">
      <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
        <path d="M5 1v8M1 5h8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>
      </svg>
    </button>
    <button id="sessions-btn" class="hidden" type="button" title="Past sessions" aria-label="Past sessions">
      <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
        <path d="M1.5 5a3.5 3.5 0 1 0 1.1-2.55M1.2 1.2v1.8h1.8M5 3v2l1.2.8"
              stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
    </button>
    <button id="routines-btn" class="hidden" type="button" title="Scheduled routines — click to list" aria-label="Scheduled routines">
      <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
        <circle cx="5" cy="6" r="3" stroke="currentColor" stroke-width="1.4"/>
        <path d="M4 1h2M5 1v2M5 4.5V6l1 .75"
              stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
      <span id="routines-count"></span>
    </button>
    <button id="fullscreen-btn" type="button" title="Toggle fullscreen" aria-label="Toggle assistant fullscreen">
      <svg class="ic-enter" width="10" height="10" viewBox="0 0 10 10" fill="none">
        <path d="M1 4V1h3M9 4V1H6M1 6v3h3M9 6v3H6"
              stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
      <svg class="ic-exit" width="10" height="10" viewBox="0 0 10 10" fill="none" style="display:none">
        <path d="M4 1v3H1M6 1v3h3M4 9V6H1M6 9V6h3"
              stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
    </button>
    <button id="close-btn" type="button" title="Close sidebar" aria-label="Close sidebar">
      <svg width="8" height="8" viewBox="0 0 8 8" fill="none">
        <path d="M1 1L7 7M7 1L1 7" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>
      </svg>
    </button>
  </div>

  <!-- Account card — Octomind sign-in and usage (populated by __setAccount) -->
  <div id="account" class="hidden" role="region" aria-label="Octomind account">
    <div id="account-row">
      <button id="account-toggle" type="button" aria-expanded="false" aria-controls="account-details">
        <span class="account-dot" aria-hidden="true"></span>
        <span id="account-name"></span>
        <span id="account-plan"></span>
        <span class="account-spacer"></span>
        <span id="account-meter" aria-hidden="true" hidden><span id="account-meter-fill"></span></span>
        <span id="account-pct" hidden></span>
        <svg class="account-chev" width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
          <path d="M3.5 2l3 3-3 3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
        </svg>
      </button>
      <button id="account-action" type="button" hidden></button>
      <button id="account-dismiss" type="button" title="Dismiss" aria-label="Dismiss" hidden>×</button>
    </div>
    <div id="account-details" inert>
      <div id="account-details-inner">
        <div id="account-body" class="cmd-quotas"></div>
        <div class="account-foot">
          <span id="account-updated"></span>
          <button id="account-refresh" type="button">Refresh</button>
          <button id="account-dashboard" type="button">Usage page ↗</button>
        </div>
      </div>
    </div>
  </div>

  <!-- Inline create-session panel (toggled by + button) -->
  <div id="session-create-panel">
    <input id="sc-title" type="text" placeholder="Session name" aria-label="Session name" autocomplete="off" spellcheck="false" maxlength="32">
    <div class="sc-agent-field">
      <input id="sc-tag" type="text" placeholder="Agent" autocomplete="off" spellcheck="false" aria-label="Agent" aria-describedby="sc-tag-meta" role="combobox" aria-autocomplete="list" aria-controls="sc-suggest" aria-expanded="false">
      <span id="sc-tag-meta"></span>
    </div>
    <button id="sc-create" type="button">Create</button>
    <button id="sc-cancel" type="button" class="secondary">Cancel</button>
    <div id="sc-suggest" role="listbox" aria-label="Agents"></div>
  </div>

  <!-- Chat search (⌘F while the sidebar has focus) — searches every session's
       message log, including messages not currently mounted in the DOM -->
  <div id="chat-search" class="hidden">
    <div id="cs-bar">
      <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
        <circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.5"/>
        <path d="M10.5 10.5L14 14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
      </svg>
      <input id="cs-input" type="text" placeholder="Search all chats" autocomplete="off" spellcheck="false" aria-label="Search conversations">
      <span id="cs-count"></span>
      <button id="cs-prev" type="button" title="Previous (⇧⏎)" aria-label="Previous match">↑</button>
      <button id="cs-next" type="button" title="Next (⏎)" aria-label="Next match">↓</button>
      <button id="cs-close" type="button" title="Close (Esc)" aria-label="Close search">×</button>
    </div>
    <div id="cs-results" role="listbox"></div>
  </div>

  <!-- Past sessions (closed chats of this workspace) — same panel shape as chat search -->
  <div id="past-sessions" class="hidden">
    <div id="ps-bar">
      <svg width="12" height="12" viewBox="0 0 10 10" fill="none" aria-hidden="true">
        <path d="M1.5 5a3.5 3.5 0 1 0 1.1-2.55M1.2 1.2v1.8h1.8M5 3v2l1.2.8"
              stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
      <input id="ps-input" type="text" placeholder="Search past sessions" autocomplete="off" spellcheck="false" aria-label="Search past sessions">
      <button id="ps-close" type="button" title="Close (Esc)" aria-label="Close past sessions">×</button>
    </div>
    <div id="ps-results" role="listbox"></div>
  </div>

  <!-- Messages — host element; per-session containers mounted/swapped by JS -->
  <div id="messages"></div>

  <!-- Welcome screen — shown when a session has no messages yet -->
  <div id="welcome">
    <div id="welcome-icon" aria-hidden="true">/* ICON_OCTOPUS_BRAND */</div>
    <div id="welcome-title">How can I help?</div>
    <div id="welcome-desc">Ask questions, paste code, describe a bug, or attach a file. The assistant can browse and act on your behalf in the background.</div>
    <div id="welcome-suggestions">
      <button class="suggestion-btn" data-prompt="Summarize the current page">Summarize the current page</button>
      <button class="suggestion-btn" data-prompt="Explain this error and suggest a fix">Explain this error and suggest a fix</button>
      <button class="suggestion-btn" data-prompt="What are the key takeaways from this article?">Key takeaways from this article</button>
      <button class="suggestion-btn" data-prompt="Open the docs for this library and find the setup instructions">Find setup instructions in the docs</button>
    </div>
    <div id="welcome-shortcuts">
      <div class="shortcut-row"><kbd>⇧⌘A</kbd> <span>Toggle this panel</span></div>
      <div class="shortcut-row"><kbd>⇧⌘↩</kbd> <span>Fullscreen assistant</span></div>
      <div class="shortcut-row"><kbd>⌘T</kbd> <span>New session</span></div>
      <div class="shortcut-row"><kbd>⌘W</kbd> <span>Close session</span></div>
      <div class="shortcut-row"><kbd>Tab</kbd> <span>Switch session</span></div>
    </div>
  </div>

  <!-- Cards that wait for an answer, one at a time -->
  <section id="waiting" tabindex="-1" aria-label="Cards waiting for your answer" hidden>
    <div id="waiting-head">
      <span id="waiting-title" role="status">Waiting for your answer</span>
      <button id="waiting-prev" class="a2ui-btn default waiting-step" type="button" aria-label="Previous card">‹</button>
      <span id="waiting-count" class="waiting-step" aria-live="polite"></span>
      <button id="waiting-next" class="a2ui-btn default waiting-step" type="button" aria-label="Next card">›</button>
      <button id="waiting-skip" class="a2ui-btn default" type="button" title="Close without answering. The assistant will know you skipped it">Skip</button>
    </div>
    <div id="waiting-card"></div>
  </section>

  <!-- Input -->
  <div id="input-area">
    <div id="cmd-dropdown"></div>
    <div id="input-row">
      <input type="file" id="file-input-image" accept="image/*" multiple style="display:none">
      <input type="file" id="file-input-doc" accept=".pdf,.docx,.doc" multiple style="display:none">
      <div id="attach-wrap">
        <button id="attach-btn" title="Attach" aria-label="Attach">
          <svg width="12" height="12" viewBox="0 0 12 12" fill="none">
            <path d="M6 1v10M1 6h10" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>
          </svg>
        </button>
        <div id="attach-menu">
          <button class="attach-option" data-type="image">
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
              <rect x="1.5" y="1.5" width="13" height="13" rx="2" stroke="currentColor" stroke-width="1.3"/>
              <circle cx="5.5" cy="5.5" r="1.5" stroke="currentColor" stroke-width="1.2"/>
              <path d="M1.5 11l3-3 2 2 3-4 4 5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/>
            </svg>
            Image
          </button>
          <button class="attach-option" data-type="document">
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none">
              <path d="M4 1.5h5.5L13 5v9a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 3 14V3A1.5 1.5 0 0 1 4.5 1.5z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>
              <path d="M9.5 1.5V5H13" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
              <path d="M5.5 8.5h5M5.5 11h3" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>
            </svg>
            Document
          </button>
        </div>
      </div>
      <div id="prompt-ghost-wrap">
        <textarea
          id="prompt-input"
          rows="1"
          placeholder="Ask Octopus"
          autocomplete="off"
          spellcheck="false"
        ></textarea>
        <div id="prompt-ghost" aria-hidden="true"></div>
      </div>
      <button id="send-btn" title="Send (Return)" aria-label="Send">
        <svg class="send-icon" width="12" height="12" viewBox="0 0 12 12" fill="none">
          <path d="M6 10V2M2 6L6 2L10 6"
                stroke="currentColor" stroke-width="1.8"
                stroke-linecap="round" stroke-linejoin="round"/>
        </svg>
        <svg class="stop-icon" width="8" height="8" viewBox="0 0 8 8" fill="none">
          <rect x="1" y="1" width="6" height="6" rx="1.5" fill="currentColor"/>
        </svg>
      </button>
    </div>
    <div id="composer-meta">
      <div id="usage-chip" class="hidden">
        <button id="usage-model" type="button" aria-label="Change model"></button>
        <span id="usage-total"></span>
      </div>
      <div id="composer-hint">↵ send, ⇧↵ newline, &gt; quote</div>
    </div>
    <div id="image-preview"></div>
    <div id="queue-list"></div>
  </div>

</div>

<!-- marked.js — lightweight MD parser, served from embedded binary -->
<script src="octoweb-lib://localhost/marked.min.js"></script>
<!-- fuzzysort — fuzzy matcher for the new-session agent tag autocomplete -->
<script src="octoweb-lib://localhost/fuzzysort.min.js"></script>
<script>
  // Inline icon strings injected from src/icons.rs (Lucide stroke icons).
  const ICON_CHECK        = '/* ICON_CHECK */';
  const ICON_CHECK_CIRCLE = '/* ICON_CHECK_CIRCLE */';
  const ICON_X_CIRCLE     = '/* ICON_X_CIRCLE */';

  function isLocalMovie(target) {
    return !/^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(target.replace(/^file:\/\/\//i, '/')) &&
      /\.(mp4|m4v|mov)$/i.test(target);
  }

  // Configure marked with an explicit allowlist boundary. Agent Markdown is
  // untrusted: raw HTML is displayed as text, URLs are scheme-checked, and
  // every value inserted into generated HTML is escaped first.
  if (typeof marked !== 'undefined') {
    marked.setOptions({ breaks: true, gfm: true });
    const _copyIcon =
      '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" style="flex-shrink:0">' +
        '<rect x="4" y="4" width="7" height="7" rx="1.5" stroke="currentColor" stroke-width="1.4"/>' +
        '<path d="M3 8H2a1 1 0 0 1-1-1V2a1 1 0 0 1 1-1h5a1 1 0 0 1 1 1v1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>' +
      '</svg>';
    marked.use({ renderer: {
      code(text, lang) {
        const l = (lang || '').split(/\s+/)[0];
        const label = l ? '<span class="code-lang">' + escapeHtml(l) + '</span>' : '';
        return '<div class="code-block">' +
          '<div class="code-header">' + label +
            '<button class="code-copy" onclick="__copyCode(this)">' +
              _copyIcon + '<span>Copy</span>' +
            '</button>' +
          '</div>' +
          '<pre><code' + (l ? ' class="language-' + escapeAttr(l) + '"' : '') + '>' +
            escapeHtml(text) +
          '</code></pre>' +
        '</div>';
      },
      html(text) {
        return escapeHtml(text);
      },
      link(href, title, text) {
        const target = String(href == null ? '' : href).trim();
        if (isLocalMovie(target)) {
          return '<button type="button" class="play-video" aria-haspopup="dialog" data-movie="' +
            escapeAttr(target) + '">' + text + '</button>';
        }
        if (!/^(https?:\/\/|mailto:)/i.test(target)) return text;
        const titleAttr = title == null ? '' : ' title="' + escapeAttr(title) + '"';
        return '<a href="' + escapeAttr(target) + '"' + titleAttr + ' rel="noopener">' + text + '</a>';
      }
    }});
  }

  // ── DOM refs ────────────────────────────────────────────────────────────
  const messagesHost   = document.getElementById('messages');
  const welcomeEl      = document.getElementById('welcome');
  const sessionStrip   = document.getElementById('session-strip');
  const sessionAddBtn  = document.getElementById('session-add-btn');
  const scPanel        = document.getElementById('session-create-panel');
  const scTitle        = document.getElementById('sc-title');
  const scTag          = document.getElementById('sc-tag');
  const scTagMeta      = document.getElementById('sc-tag-meta');
  const scCreate       = document.getElementById('sc-create');
  const scSuggest      = document.getElementById('sc-suggest');
  const scCancel       = document.getElementById('sc-cancel');
  const input          = document.getElementById('prompt-input');
  const sendBtn        = document.getElementById('send-btn');
  const cmdDropdown    = document.getElementById('cmd-dropdown');
  const queueList      = document.getElementById('queue-list');
  const waitingEl      = document.getElementById('waiting');
  const waitingCard    = document.getElementById('waiting-card');
  const waitingCount   = document.getElementById('waiting-count');
  const inputRow       = document.getElementById('input-row');
  const imagePreview   = document.getElementById('image-preview');
  const fileInputImage = document.getElementById('file-input-image');
  const fileInputDoc   = document.getElementById('file-input-doc');
  const attachBtn      = document.getElementById('attach-btn');
  const attachMenu     = document.getElementById('attach-menu');
  const resizeHandle   = document.getElementById('resize-handle');

  // The sidebar moves while its left edge is dragged, so screenX is the only
  // stable pointer coordinate. Live resize messages are limited to one per
  // animation frame; the final message is persisted by Rust.
  let resizePointerId = null;
  let resizeStartScreenX = 0;
  let resizeStartWidth = Math.round(window.innerWidth);
  let resizeWidth = resizeStartWidth;
  let resizeFrame = 0;

  function queueSidebarResize(width) {
    resizeWidth = Math.max(0, Math.round(width));
    if (resizeFrame) return;
    resizeFrame = requestAnimationFrame(() => {
      resizeFrame = 0;
      window.ipc.postMessage(JSON.stringify({ type: 'sidebar_resize', width: resizeWidth }));
    });
  }

  resizeHandle.addEventListener('pointerdown', e => {
    if (!e.isPrimary || e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    resizePointerId = e.pointerId;
    resizeStartScreenX = e.screenX;
    resizeStartWidth = Math.round(window.innerWidth);
    resizeWidth = resizeStartWidth;
    resizeHandle.setPointerCapture(e.pointerId);
    resizeHandle.classList.add('active');
    document.body.classList.add('sidebar-resizing');
  });

  resizeHandle.addEventListener('pointermove', e => {
    if (e.pointerId !== resizePointerId) return;
    e.preventDefault();
    e.stopPropagation();
    queueSidebarResize(resizeStartWidth + resizeStartScreenX - e.screenX);
  });

  function finishSidebarResize(e) {
    if (e.pointerId !== resizePointerId) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.type !== 'pointercancel') {
      resizeWidth = Math.max(0, Math.round(resizeStartWidth + resizeStartScreenX - e.screenX));
    }
    if (resizeFrame) {
      cancelAnimationFrame(resizeFrame);
      resizeFrame = 0;
    }
    if (resizeHandle.hasPointerCapture(e.pointerId)) {
      resizeHandle.releasePointerCapture(e.pointerId);
    }
    resizePointerId = null;
    resizeHandle.classList.remove('active');
    document.body.classList.remove('sidebar-resizing');
    window.ipc.postMessage(JSON.stringify({ type: 'sidebar_resize_end', width: resizeWidth }));
  }

  resizeHandle.addEventListener('pointerup', finishSidebarResize);
  resizeHandle.addEventListener('pointercancel', finishSidebarResize);
  resizeHandle.addEventListener('dblclick', e => {
    e.preventDefault();
    e.stopPropagation();
    window.ipc.postMessage(JSON.stringify({ type: 'sidebar_resize_reset' }));
  });
  resizeHandle.addEventListener('keydown', e => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    e.stopPropagation();
    const step = e.shiftKey ? 64 : 16;
    const direction = e.key === 'ArrowLeft' ? 1 : -1;
    resizeWidth = Math.max(0, Math.round(window.innerWidth) + direction * step);
    window.ipc.postMessage(JSON.stringify({ type: 'sidebar_resize_end', width: resizeWidth }));
  });

  // Control tooltips follow the effective keymap rather than compiled defaults.
  let sessionCloseTitle = 'Close session';
  let fullscreenShortcut = '';
  window.__setShortcuts = function(data) {
    const actions = data && Array.isArray(data.actions) ? data.actions : [];
    const chordFor = function(id) {
      const action = actions.find(function(item) { return item.id === id; });
      return action && Array.isArray(action.keys) ? action.keys.join('') : '';
    };
    const newSessionChord = chordFor('new_session');
    const sidebarChord = chordFor('sidebar');
    fullscreenShortcut = chordFor('sidebar_fullscreen');
    document.getElementById('session-add-btn').title = 'New session' + (newSessionChord ? ' (' + newSessionChord + ')' : '');
    document.getElementById('close-btn').title = 'Close sidebar' + (sidebarChord ? ' (' + sidebarChord + ')' : '');
    const fullscreenLabel = document.getElementById('fullscreen-btn').classList.contains('active')
      ? 'Exit fullscreen'
      : 'Toggle fullscreen';
    document.getElementById('fullscreen-btn').title = fullscreenLabel + (fullscreenShortcut ? ' (' + fullscreenShortcut + ')' : '');
    const closeChord = chordFor('close_tab');
    sessionCloseTitle = 'Close session' + (closeChord ? ' (' + closeChord + ')' : '');
    document.querySelectorAll('.session-close').forEach(function(button) {
      button.title = sessionCloseTitle;
    });
  };
  window.__setShortcuts(/* KEYBINDINGS_JSON */);

  const MAX_SESSIONS = /* MAX_SESSIONS */;
  const MAX_QUEUE    = 2;
  const MAX_PROMPT_HISTORY = /* MAX_PROMPT_HISTORY */;

  // Tool-kind glyphs — mini stroke icons, tinted by .tool-kind.<kind> CSS.
  const KIND_ICONS = {
    read:    '<svg viewBox="0 0 16 16" fill="none"><path d="M4 1.5h5.5L13 5v9a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 3 14V3A1.5 1.5 0 0 1 4.5 1.5z" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M9.5 1.5V5H13" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/></svg>',
    edit:    '<svg viewBox="0 0 16 16" fill="none"><path d="M11.5 2.5a1.7 1.7 0 0 1 2.4 2.4L5 13.8l-3.2.8.8-3.2 8.9-8.9z" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/></svg>',
    delete:  '<svg viewBox="0 0 16 16" fill="none"><path d="M2.5 4h11M5.5 4V2.8A1.3 1.3 0 0 1 6.8 1.5h2.4a1.3 1.3 0 0 1 1.3 1.3V4m1.7 0v9.2a1.3 1.3 0 0 1-1.3 1.3H5.1a1.3 1.3 0 0 1-1.3-1.3V4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    search:  '<svg viewBox="0 0 16 16" fill="none"><circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.5"/><path d="M10.5 10.5L14 14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>',
    execute: '<svg viewBox="0 0 16 16" fill="none"><path d="M2.5 3.5l4 4-4 4M8.5 12.5H13" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    think:   '<svg viewBox="0 0 16 16" fill="none"><path d="M8 1.5l1.4 3.6a2 2 0 0 0 1.1 1.1l3.6 1.4-3.6 1.4a2 2 0 0 0-1.1 1.1L8 13.7 6.6 10.1a2 2 0 0 0-1.1-1.1L1.9 7.6l3.6-1.4a2 2 0 0 0 1.1-1.1L8 1.5z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>',
    fetch:   '<svg viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="6.2" stroke="currentColor" stroke-width="1.4"/><path d="M1.8 8h12.4M8 1.8c-3.2 3.4-3.2 9 0 12.4 3.2-3.4 3.2-9 0-12.4z" stroke="currentColor" stroke-width="1.4"/></svg>',
    move:    '<svg viewBox="0 0 16 16" fill="none"><path d="M3 5.5h8.5M9 2.5l3 3-3 3M13 10.5H4.5M7 13.5l-3-3 3-3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    other:   '<svg viewBox="0 0 16 16" fill="none"><circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/></svg>'
  };
  function kindIcon(kind) { return KIND_ICONS[kind] || KIND_ICONS.other; }

  // ── Welcome screen toggle ─────────────────────────────────────────────
  function updateWelcome() {
    if (!active) return;
    const hasMessages = active.oauthArea.childElementCount || active.container.querySelector('.msg, .ask-pointer');
    welcomeEl.classList.toggle('hidden', !!hasMessages);
  }

  // Suggestion buttons pre-fill the input
  welcomeEl.querySelectorAll('.suggestion-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      input.value = btn.dataset.prompt;
      input.dispatchEvent(new Event('input'));
      input.focus();
      input.style.height = 'auto';
      input.style.height = Math.min(input.scrollHeight, 120) + 'px';
    });
  });

  // ── Per-session state ──────────────────────────────────────────────────
  // Map<sid, Session>. Each Session owns its DOM container, thinking element,
  // and all chat/tool/queue state. Only the active session's container is
  // mounted in #messagesHost; others are detached (kept alive in JS memory).
  const sessions = new Map();
  let activeSid = null;
  // Declared with the session state: history paging (mountRange callers)
  // runs before the scroll helpers below are reached during load.
  let programmaticMessagesScroll = false;
  let programmaticMessagesScrollTimer = null;
  // `active` is a live proxy that always points to the current session's
  // state. Updated on every switchTo(). All chat helpers read/write through it.
  let active = null;
  // Global prompt-history list, populated by Rust via __setHistory when the
  // sidebar opens. This is the single source of truth shared across ALL
  // sessions — Ctrl+P / Ctrl+N walks one MRU list regardless of which
  // session is active. Per-session state only owns the input draft + selection.
  let globalPromptHistory = [];

  function makeSession(sid, title, tag, status) {
    const container = document.createElement('div');
    container.className = 'session-messages';
    container.dataset.sid = sid;
    const thinking = document.createElement('div');
    thinking.id = 'thinking-' + sid;
    thinking.className = 'activity-feed';
    container.appendChild(thinking);
    const oauthArea = document.createElement('div');
    oauthArea.className = 'oauth-cards';
    container.appendChild(oauthArea);

    const tab = document.createElement('div');
    tab.className = 'session-tab';
    tab.dataset.sid = sid;
    tab.setAttribute('role', 'tab');
    const dot = document.createElement('span');
    dot.className = 'session-dot ' + (status || 'connecting');
    const titleEl = document.createElement('span');
    titleEl.className = 'session-title';
    titleEl.textContent = title;
    titleEl.title = tag;
    const closeBtn = document.createElement('button');
    closeBtn.className = 'session-close';
    closeBtn.title = sessionCloseTitle;
    closeBtn.setAttribute('aria-label', 'Close session');
    closeBtn.innerHTML = '<svg width="7" height="7" viewBox="0 0 8 8" fill="none"><path d="M1 1L7 7M7 1L1 7" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>';
    tab.appendChild(dot);
    tab.appendChild(titleEl);
    tab.appendChild(closeBtn);
    sessionStrip.appendChild(tab);

    tab.addEventListener('click', (e) => {
      if (e.target === closeBtn || closeBtn.contains(e.target)) return;
      if (tab.querySelector('.session-rename')) return; // editing
      if (sid !== activeSid) {
        window.ipc.postMessage(JSON.stringify({ type: 'acp_session_switch', session_id: sid }));
      }
    });
    tab.addEventListener('dblclick', (e) => {
      e.preventDefault();
      startRename(sid);
    });
    closeBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (sessions.size <= 1) return;
      window.ipc.postMessage(JSON.stringify({ type: 'acp_session_close', session_id: sid }));
    });

    return {
      sid,
      title,
      tag,
      status: status || 'connecting',
      container,
      thinking,
      oauthArea,
      oauthCards: new Map(),
      tab,
      tabDot: dot,
      tabTitle: titleEl,
      // chat state
      currentAgentBubble: null,
      currentAgentRaw: '',
      // A tool call started after the last text chunk — the next chunk
      // begins a new message and must open its own bubble.
      toolSinceText: false,
      // `busy` = agent is processing a prompt right now (set on dispatch,
      // cleared on Done/Cancelled/Error). Drives queue logic and the stop
      // button. NOT the same as `isThinking` (the activity spinner UI),
      // which chunks may hide while the agent is still busy streaming.
      busy: false,
      isThinking: false,
      // tool tracking
      toolCount: 0,
      toolDetails: [],
      toolRows: {},
      tapRunPrompts: new Map(),
      // count of tools still running — keeps the live feed visible when a
      // tool starts after text already began streaming.
      runningTools: 0,
      activityStart: 0,
      activityTimer: null,
      // commands
      availableCommands: [],
      workflows: [],
      routines: 0,
      // session meta, pushed by Rust: usage totals, model, effort, background work
      usage: null,
      model: '',
      effort: '',
      pendingWork: false,
      // live-turn extras: reasoning text + its feed block, retry row, and a turn
      // usage that arrived before the turn's bubble was finalized
      reasoning: '',
      reasoningEl: null,
      retryRow: null,
      turnUsage: null,
      // queue (per-session: each session has its own pending list)
      msgQueue: [],
      drainingQueue: false,
      // Stop was pressed: when the turn ends, the queue goes out as one message.
      mergeQueueOnStop: false,
      submitting: false,
      // The waiting card in front, and its place among them: the next one
      // takes that place once it is closed.
      askShown: null,
      askPlace: 0,
      // input draft (per-session, isolated)
      draft: { sid, text: '', images: [], docs: [], revision: 0, reading: 0, mounted: false },
      inputSelectionStart: 0,
      inputSelectionEnd: 0,
      scrollTop: 0,
      atBottom: true,
      // ── Message log ──────────────────────────────────────────────────
      // Persisted-shaped records ({role,text,ts,tools,turn_ms,a2ui}) for the
      // whole conversation. The DOM holds only the tail of this; search runs
      // over the array, so it finds messages that were never mounted.
      log: [],
      // Index of the oldest record currently mounted. Equals log.length when
      // nothing is mounted yet.
      renderedFrom: 0,
      // Set while (re)rendering from `log` so the append helpers don't push
      // duplicate records back into it.
      replaying: false,
      // Set while a composite append (a specialist message) renders its
      // parts, so only the outer call logs a record.
      logSuppress: false,
      // Log index the next mounted wrapper should carry; null = live append,
      // which lands at log.length (the index the record is about to get).
      renderIndex: null,
      // Answers whose height is still to be looked at (collapseTall).
      toCollapse: [],
      // Where mountMsg inserts. Normally null (= before `thinking`, i.e. at
      // the bottom); set to the topmost mounted message while back-filling.
      insertAnchor: null,
      // "N earlier messages" sentinel while log[0] is off-screen.
      moreRow: null,
    };
  }

  // ── Windowed history ──────────────────────────────────────────────────
  // Long conversations only mount their tail; scrolling up back-fills older
  // records in chunks. The window only ever GROWS — nothing is unmounted, so
  // A2UI blocks and tool groups keep their DOM identity and their live wiring.
  // ponytail: no eviction. A session is capped at max_acp_session_messages and
  // the user has to scroll to reach the top; if that ever gets heavy, evict
  // from the bottom of the window here rather than making the mount path
  // reversible everywhere.
  const HISTORY_WINDOW = 40;   // records mounted on first paint
  const HISTORY_CHUNK  = 30;   // records added per scroll-up

  // Every message wrapper mounts through here so it carries its log index
  // (search scrolls to it) and lands at the right end of the container.
  function mountMsg(s, wrap) {
    wrap.dataset.logIndex = (s.renderIndex != null ? s.renderIndex : s.log.length);
    s.container.insertBefore(wrap, s.insertAnchor || s.thinking);
  }

  // Record a live message in the log. No-op during replay — those records are
  // already in `log`, that's what we're rendering from — and while a caller
  // that logs the whole message itself is rendering its parts.
  function logPush(s, rec) {
    if (s.replaying || s.logSuppress) return;
    s.log.push(rec);
  }

  function firstMessageNode(s) {
    for (const n of s.container.childNodes) {
      if (n.nodeType === 1 && n.dataset && n.dataset.logIndex != null) return n;
    }
    return null;
  }

  // Mount log records [from, s.renderedFrom) above whatever is already there.
  function mountRange(s, from) {
    if (from < 0) from = 0;
    if (from >= s.renderedFrom) return;
    const prevAnchor = s.insertAnchor;
    s.insertAnchor = firstMessageNode(s);
    s.replaying = true;
    for (let i = from; i < s.renderedFrom; i++) {
      s.renderIndex = i;
      renderLogRecord(s, s.log[i]);
    }
    s.renderIndex = null;
    s.replaying = false;
    s.insertAnchor = prevAnchor;
    s.renderedFrom = from;
    syncMoreRow(s);
    // Now, not in a frame: the caller keeps the reading position by the height.
    collapseTall(s);
  }

  function syncMoreRow(s) {
    const hidden = s.renderedFrom;
    if (hidden <= 0) {
      if (s.moreRow) { s.moreRow.remove(); s.moreRow = null; }
      return;
    }
    if (!s.moreRow) {
      s.moreRow = document.createElement('button');
      s.moreRow.type = 'button';
      s.moreRow.className = 'msg-more';
      s.moreRow.addEventListener('click', () => loadOlder(s));
    }
    s.moreRow.textContent = hidden + (hidden === 1 ? ' earlier message' : ' earlier messages');
    s.container.insertBefore(s.moreRow, s.container.firstChild);
  }

  // Back-fill one chunk while pinning the reading position: the container
  // grows upward, so scrollTop has to grow by the same amount.
  function loadOlder(s) {
    if (s.renderedFrom <= 0) return;
    const isActive = s.sid === activeSid;
    const before = isActive ? messagesHost.scrollHeight : 0;
    // scroll-behavior: smooth would animate this correction into a visible
    // jump, so the adjustment runs with it off.
    const prevBehavior = messagesHost.style.scrollBehavior;
    if (isActive) messagesHost.style.scrollBehavior = 'auto';
    mountRange(s, s.renderedFrom - HISTORY_CHUNK);
    if (isActive) {
      beginProgrammaticMessagesScroll();
      messagesHost.scrollTop += messagesHost.scrollHeight - before;
      messagesHost.style.scrollBehavior = prevBehavior;
    }
  }

  // Ensure `index` is mounted, back-filling as far as needed in one go.
  function ensureMounted(s, index) {
    if (index >= s.renderedFrom) return;
    const isActive = s.sid === activeSid;
    const before = isActive ? messagesHost.scrollHeight : 0;
    const prevBehavior = messagesHost.style.scrollBehavior;
    if (isActive) messagesHost.style.scrollBehavior = 'auto';
    mountRange(s, index);
    if (isActive) {
      beginProgrammaticMessagesScroll();
      messagesHost.scrollTop += messagesHost.scrollHeight - before;
      messagesHost.style.scrollBehavior = prevBehavior;
    }
  }

  function refreshAddBtn() {
    sessionAddBtn.disabled = sessions.size >= MAX_SESSIONS;
  }

  function refreshTabActiveStates() {
    let activeTab = null;
    for (const s of sessions.values()) {
      const selected = s.sid === activeSid;
      s.tab.classList.toggle('active', selected);
      s.tab.setAttribute('aria-selected', selected ? 'true' : 'false');
      if (selected) activeTab = s.tab;
    }
    if (activeTab) requestAnimationFrame(() => {
      if (activeTab.isConnected) activeTab.scrollIntoView({ inline: 'nearest', block: 'nearest' });
    });
  }

  function applyStatus(s, st) {
    s.status = st;
    s.tabDot.className = ('session-dot ' + (st === 'ready' ? '' : st)).trim();
    s.tabDot.classList.toggle('pending', s.pendingWork);
  }

  function switchTo(sid) {
    const s = sessions.get(sid);
    if (!s) return;
    if (activeSid === sid && active === s) {
      refreshTabActiveStates();
      return;
    }
    // Save current session's input state before switching
    if (active) {
      saveInput();
      active.inputSelectionStart = input.selectionStart;
      active.inputSelectionEnd = input.selectionEnd;
      active.scrollTop = messagesHost.scrollTop;
    }
    // Detach old container (its DOM stays in memory, attached to its session object)
    if (active && active.container.parentNode === messagesHost) {
      messagesHost.removeChild(active.container);
    }
    activeSid = sid;
    active = s;
    renderRoutinesChip();
    syncSessionMeta(s);
    messagesHost.appendChild(s.container);
    collapseTall(s);
    refreshTabActiveStates();
    // Restore new session's input state (history is global — no swap needed)
    input.value = s.draft.text;
    input.selectionStart = s.inputSelectionStart ?? 0;
    input.selectionEnd = s.inputSelectionEnd ?? 0;
    _ph.resetState();
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 120) + 'px';
    // Rebind input UI to reflect this session's state
    sendBtn.classList.toggle('stop-mode', s.busy);
    sendBtn.title = s.busy ? 'Stop' : 'Send (Return)';
    renderQueue();
    renderImagePreview();
    updateSendBtn();
    updateInputLock();
    updateWelcome();
    renderWaiting();
    restoreSessionScroll(s);
    // Focus always lands in the prompt input after any session switch (manual
    // tab click, Tab/Shift+Tab cycling, or Rust-driven switch after creating
    // a new session via ⌘T). Restore caret to the saved selection range.
    input.focus();
    try {
      input.selectionStart = s.inputSelectionStart ?? input.value.length;
      input.selectionEnd   = s.inputSelectionEnd   ?? input.value.length;
    } catch (_) {}
    reportFocus();
  }

  // Rust titles chrome_win after the session with the keyboard: window trackers
  // (Timex) read the focused window's title, and the page's is browser_win's.
  function reportFocus() {
    if (active && document.hasFocus()) {
      window.ipc.postMessage(JSON.stringify({ type: 'panel_focus', title: active.title }));
    }
  }
  window.addEventListener('focus', reportFocus);
  window.addEventListener('blur', () => window.ipc.postMessage(JSON.stringify({ type: 'panel_blur' })));

  // Rust-driven session lifecycle
  // Pending queues of sessions unmounted by a workspace switch, by sid. The
  // queue lives only here, so it is parked on unmount and handed back when
  // the workspace's sessions are pushed again.
  const parkedQueues = new Map();
  const parkedDrafts = new Map();
  function editDraft(d, part, value) {
    d.revision++;
    window.ipc.postMessage(JSON.stringify({ type: 'acp_draft', session_id: d.sid, edit: { part, value } }));
  }
  function saveInput() {
    if (!active || _ph.isInSearchMode() || active.draft.text === input.value) return;
    active.draft.text = input.value;
    editDraft(active.draft, 'text', input.value);
  }
  // The placeholder chat is not a storage identity. Only Rust mounts a
  // recovered draft, after it has identified the chat in this workspace.
  window.__mountDraft = function(sid, saved) {
    const s = sessions.get(sid);
    if (!s || s.draft.mounted) return;
    const d = s.draft;
    d.mounted = true;
    if (!saved || d.revision) return;
    Object.assign(d, {text: saved.text, images: saved.images, docs: saved.docs});
    s.inputSelectionStart = s.inputSelectionEnd = d.text.length;
    if (s === active) {
      input.value = d.text;
      input.setSelectionRange(d.text.length, d.text.length);
      input.style.height = 'auto'; input.style.height = Math.min(input.scrollHeight, 120) + 'px';
      renderImagePreview(); updateSendBtn();
    }
  };
  window.__forgetDraft = function(sid) { parkedDrafts.delete(sid); parkedQueues.delete(sid); };
  window.__addSession = function(sid, title, tag, status) {
    if (sessions.has(sid)) return;
    const s = makeSession(sid, title, tag, status);
    if (parkedDrafts.has(sid)) {
      s.draft = parkedDrafts.get(sid);
      parkedDrafts.delete(sid);
      s.inputSelectionStart = s.inputSelectionEnd = s.draft.text.length;
    }
    sessions.set(sid, s);
    refreshAddBtn();
    const parked = parkedQueues.get(sid);
    if (parked) {
      parkedQueues.delete(sid);
      s.msgQueue = parked;
      // The turn may have finished while the workspace was away. Rust replays
      // an in-flight turn (restoring `busy`) right after this call, so drain
      // only once those scripts have run.
      setTimeout(() => {
        if (sessions.get(sid) === s) drainQueueForSession(s);
      }, 80);
    }
  };
  window.__removeSession = function(sid, keepQueue) {
    const s = sessions.get(sid);
    if (!s) return;
    if (active === s) {
      saveInput();
      active = null; activeSid = null;
      input.value = ''; renderImagePreview(); updateSendBtn();
    }
    if (keepQueue) parkedDrafts.set(sid, s.draft);
    else window.__forgetDraft(sid);
    if (keepQueue && s.msgQueue.length) parkedQueues.set(sid, s.msgQueue);
    if (s.activityTimer) clearInterval(s.activityTimer);
    if (s.container.parentNode === messagesHost) messagesHost.removeChild(s.container);
    if (s.tab.parentNode === sessionStrip) sessionStrip.removeChild(s.tab);
    forgetRuns(sid);
    forgetA2uiBlocks(sid);
    sessions.delete(sid);
    refreshAddBtn();
  };
  window.__renameSession = function(sid, title) {
    const s = sessions.get(sid);
    if (!s) return;
    s.title = title;
    s.tabTitle.textContent = title;
    if (s === active) reportFocus();
  };
  window.__updateSessionTag = function(sid, tag) {
    const s = sessions.get(sid);
    if (!s) return;
    s.tag = tag;
    syncSessionMeta(s);
  };
  window.__switchSession = switchTo;
  window.__setSessionStatus = function(sid, st) {
    const s = sessions.get(sid);
    if (!s) return;
    applyStatus(s, st);
  };

  // ── Session meta: model · effort and running cost ─────────────────────
  // Pushed per session by Rust; the line under the input shows the active
  // chat's, every tab's tooltip carries its own cost.
  function parseJsonArg(json, fallback) {
    try { return JSON.parse(json) || fallback; } catch (e) { return fallback; }
  }
  function syncSessionMeta(s) {
    const cost = s.usage ? fmtCost(s.usage.session_cost) + ' · ' + fmtTokens(s.usage.session_tokens) + ' tok' : '';
    s.tabTitle.title = s.tag + (cost ? ' · ' + cost : '');
    if (s !== active) return;
    const model = [s.model, s.effort].filter(Boolean).join(' · ');
    const modelEl = document.getElementById('usage-model');
    modelEl.textContent = model;
    modelEl.title = model ? model + ' — click to change model' : '';
    document.getElementById('usage-total').textContent = cost ? (model ? '· ' : '') + cost : '';
    document.getElementById('usage-chip').classList.toggle('hidden', !model && !cost);
  }
  window.__setUsage = function(sid, json) {
    const s = sessions.get(sid);
    if (!s) return;
    s.usage = parseJsonArg(json, null);
    syncSessionMeta(s);
  };
  window.__setModel = function(sid, model) {
    const s = sessions.get(sid);
    if (!s) return;
    s.model = model || '';
    syncSessionMeta(s);
  };
  window.__setEffort = function(sid, effort) {
    const s = sessions.get(sid);
    if (!s) return;
    s.effort = effort || '';
    syncSessionMeta(s);
  };
  window.__setPendingWork = function(sid, on) {
    const s = sessions.get(sid);
    if (!s) return;
    s.pendingWork = !!on;
    s.tabDot.classList.toggle('pending', s.pendingWork);
    s.tabDot.title = on ? 'Background work running' : '';
  };
  document.getElementById('usage-model').addEventListener('click', () => {
    input.value = '/model ';
    input.dispatchEvent(new Event('input'));
    input.focus();
  });

  // ── Account card (sign-in and usage)───────────────────────────────────────────
  // One row while collapsed: who is signed in and how much of the tightest
  // spend window is committed. The row opens the full usage; that choice is
  // kept in config, except that running out of quota opens it regardless.
  const _acct = document.getElementById('account');
  const _acctToggle = document.getElementById('account-toggle');
  const _acctName = document.getElementById('account-name');
  const _acctPlan = document.getElementById('account-plan');
  const _acctMeter = document.getElementById('account-meter');
  const _acctMeterFill = document.getElementById('account-meter-fill');
  const _acctPct = document.getElementById('account-pct');
  const _acctAction = document.getElementById('account-action');
  const _acctDismiss = document.getElementById('account-dismiss');
  const _acctDetails = document.getElementById('account-details');
  const _acctBody = document.getElementById('account-body');
  const _acctUpdated = document.getElementById('account-updated');
  const ACCT_TICK_MS = 30000;
  // Opening the card re-reads usage when the last read is older than this.
  const ACCT_STALE_MS = 15000;
  let _acctKind = null;          // 'signed-in' | 'over-quota' | 'signed-out' | 'pending'
  let _acctDismissedKind = null; // stays hidden until the account state changes kind
  let _acctOpen = /* ACCOUNT_EXPANDED */;
  let _acctUpdatedAt = 0;
  let _acctCode = '';
  let _acctTicker = 0;

  function _acctExpandable() {
    return _acctKind === 'signed-in' || _acctKind === 'over-quota';
  }

  function _acctShowUpdated() {
    const minutes = Math.floor((Date.now() - _acctUpdatedAt) / 60000);
    _acctUpdated.textContent = minutes < 1 ? 'Updated just now' : 'Updated ' + minutes + ' min ago';
  }

  function _acctRefresh() {
    _acctUpdated.textContent = 'Refreshing…';
    window.ipc.postMessage(JSON.stringify({ type: 'acp_refresh_account', session_id: activeSid || 0 }));
  }

  function _acctApplyOpen() {
    const open = _acctOpen && _acctExpandable();
    _acct.classList.toggle('open', open);
    _acctToggle.setAttribute('aria-expanded', String(open));
    _acctDetails.inert = !open;
    clearInterval(_acctTicker);
    if (!open) return;
    _acctShowUpdated();
    _acctTicker = setInterval(_acctShowUpdated, ACCT_TICK_MS);
    if (Date.now() - _acctUpdatedAt > ACCT_STALE_MS) _acctRefresh();
  }

  function _acctShow(kind, name, plan, action) {
    _acctKind = kind;
    _acct.className = kind; // single state class; also clears 'hidden'
    _acctName.textContent = name;
    _acctPlan.textContent = plan;
    _acctAction.textContent = action || '';
    _acctAction.hidden = !action;
    // Being signed out is a normal state — octomind works with your own
    // provider keys — so that one can be put away until the state changes.
    _acctDismiss.hidden = kind !== 'signed-out';
    _acctMeter.hidden = true;
    _acctPct.hidden = true;
    _acctApplyOpen();
  }

  function _acctResets(value) {
    const ms = Date.parse(value) - Date.now();
    if (!(ms > 0)) return '';
    const days = Math.round(ms / 86400000);
    if (days >= 2) return 'resets in ' + days + ' days';
    const hours = Math.max(1, Math.round(ms / 3600000));
    return 'resets in ' + hours + (hours === 1 ? ' hour' : ' hours');
  }

  function renderAccount(a) {
    if (!a || typeof a !== 'object') return;
    _acctUpdatedAt = Date.now();
    // Reserved is future burn cloud machines already committed — it counts
    // against the allowance so headroom reads honestly.
    let peak = -1;
    let body = '';
    if (Number(a.balance_usd) > 0) {
      body += '<div class="account-line"><span>Balance</span><span>$' +
        Number(a.balance_usd).toFixed(2) + '</span></div>';
    }
    (Array.isArray(a.windows) ? a.windows : []).forEach(function(w) {
      const committed = (Number(w.spent_usd) || 0) + (Number(w.reserved_usd) || 0);
      const allowance = Number(w.allowance_usd) || 0;
      if (allowance > 0) peak = Math.max(peak, committed / allowance);
      const resets = _acctResets(w.resets_at);
      body += quotaRow((w.label || 'Spend') + (resets ? ' · ' + resets : ''), committed, allowance, 'USD');
    });
    if (Number(a.storage_quota_gb) > 0) body += quotaRow('Storage', a.storage_gb, a.storage_quota_gb, 'GB');
    if (Number(a.network_included_gb) > 0) body += quotaRow('Network', a.network_used_gb, a.network_included_gb, 'GB');
    _acctBody.innerHTML = body || '<div class="account-line">No usage limits on this plan</div>';

    const kind = !a.signed_in ? 'signed-out' : (peak >= 1 ? 'over-quota' : 'signed-in');
    if (_acctDismissedKind && _acctDismissedKind !== kind) _acctDismissedKind = null;
    if (kind === 'over-quota' && _acctKind !== 'over-quota') _acctOpen = true;
    if (_acctDismissedKind === kind) {
      _acctKind = kind;
      _acct.className = 'hidden';
      return;
    }
    if (!a.signed_in) {
      _acctShow('signed-out', 'Not signed in to Octomind', '', 'Sign in');
      return;
    }
    // octomind sends the account as "email (plan)".
    const who = /^(.*) \(([^()]+)\)$/.exec(a.account || '');
    const email = who ? who[1] : (a.account || 'Signed in to Octomind');
    _acctShow(kind, kind === 'over-quota' ? 'Out of Octomind quota' : email, who ? who[2] : '', null);
    if (peak >= 0) {
      const pct = Math.round(peak * 100);
      _acctMeterFill.style.width = Math.min(100, pct) + '%';
      _acctMeterFill.className = pct >= 100 ? 'err' : (pct >= 80 ? 'warn' : '');
      _acctPct.textContent = pct + '%';
      _acctMeter.hidden = false;
      _acctPct.hidden = false;
    }
  }

  function _acctSignIn() {
    _acctShow('pending', 'Starting sign-in…', '', null);
    window.ipc.postMessage(JSON.stringify({ type: 'acp_signin', session_id: activeSid || 0 }));
  }

  _acctToggle.addEventListener('click', () => {
    if (_acctKind === 'signed-out') {
      _acctSignIn();
    } else if (_acctExpandable()) {
      _acctOpen = !_acct.classList.contains('open');
      _acctApplyOpen();
      window.ipc.postMessage(JSON.stringify({ type: 'account_expanded', expanded: _acctOpen }));
    }
  });
  _acctAction.addEventListener('click', () => {
    if (_acctKind === 'signed-out') {
      _acctSignIn();
    } else if (_acctKind === 'pending' && _acctCode) {
      window.ipc.postMessage(JSON.stringify({ type: 'copy_text', text: _acctCode }));
      _acctAction.textContent = 'Copied';
    }
  });
  _acctDismiss.addEventListener('click', () => {
    _acctDismissedKind = _acctKind;
    _acct.className = 'hidden';
  });
  document.getElementById('account-refresh').addEventListener('click', _acctRefresh);
  document.getElementById('account-dashboard').addEventListener('click', () => {
    window.ipc.postMessage(JSON.stringify({ type: 'account_dashboard' }));
  });

  // Callable from Rust — octomind's `/usage` output.
  window.__setAccount = function(sid, json) {
    let a; try { a = JSON.parse(json); } catch (e) { return; }
    renderAccount(a);
  };
  // Callable from Rust — `/login` started; the verification tab is opening.
  window.__loginPending = function(sid, code) {
    _acctDismissedKind = null;
    _acctCode = code || '';
    _acctShow('pending', 'Waiting for browser…', _acctCode, _acctCode ? 'Copy code' : null);
  };

  // ── Inline rename ───────────────────────────────────────────────────────
  function startRename(sid) {
    const s = sessions.get(sid);
    if (!s) return;
    const titleEl = s.tabTitle;
    if (s.tab.querySelector('.session-rename')) return;
    const inp = document.createElement('input');
    inp.className = 'session-rename';
    inp.type = 'text';
    inp.value = s.title;
    inp.maxLength = 32;
    s.tab.replaceChild(inp, titleEl);
    inp.focus();
    inp.select();
    const commit = (save) => {
      const v = inp.value.trim();
      s.tab.replaceChild(s.tabTitle, inp);
      if (save && v && v !== s.title) {
        window.ipc.postMessage(JSON.stringify({ type: 'acp_session_rename', session_id: sid, title: v }));
      }
    };
    inp.addEventListener('keydown', (e) => {
      if (isImeKey(e) || (e.key !== 'Enter' && e.key !== 'Escape')) return;
      e.preventDefault();
      commit(e.key === 'Enter');
      input.focus();
    });
    inp.addEventListener('blur', () => commit(true));
  }

  // ── Session create panel (header + button) ──────────────────────────────
  // Agent tags Rust scanned out of the registered octomind taps: [tag, title].
  let agents = [];
  window.__setAgents = function(list) {
    agents = (list || []).map(a => ({ tag: a[0], title: a[1] || a[0] }));
  };

  const SC_SUGGEST_MAX = 8;
  let scMatches = [];
  let scIdx = 0;

  function scHideSuggest() {
    scSuggest.classList.remove('visible');
    scTag.setAttribute('aria-expanded', 'false');
    scTag.removeAttribute('aria-activedescendant');
    scMatches = [];
    scIdx = 0;
  }

  function scShowSuggest() {
    const q = scTag.value.trim();
    scMatches = q
      ? fuzzysort.go(q, agents, { keys: ['tag', 'title'], limit: SC_SUGGEST_MAX }).map(r => r.obj)
      : agents.slice(0, SC_SUGGEST_MAX);
    if (!scMatches.length) { scHideSuggest(); return; }
    scIdx = 0;
    scSuggest.innerHTML = '';
    scMatches.forEach((a, i) => {
      const div = document.createElement('div');
      div.className = 'cmd-item' + (i === scIdx ? ' active' : '');
      div.id = 'sc-agent-option-' + i;
      div.setAttribute('role', 'option');
      div.setAttribute('aria-selected', i === scIdx ? 'true' : 'false');
      const name = document.createElement('div');
      name.className = 'cmd-name';
      name.textContent = a.title;
      const desc = document.createElement('div');
      desc.className = 'cmd-desc';
      desc.textContent = a.tag;
      div.appendChild(name);
      div.appendChild(desc);
      // mousedown, not click — click fires after blur has already closed us.
      div.addEventListener('mousedown', (e) => { e.preventDefault(); scPick(i); });
      div.addEventListener('mouseenter', () => { scIdx = i; scPaintActive(); });
      scSuggest.appendChild(div);
    });
    scSuggest.classList.add('visible');
    scTag.setAttribute('aria-expanded', 'true');
    scTag.setAttribute('aria-activedescendant', 'sc-agent-option-' + scIdx);
  }

  function scPaintActive() {
    const items = scSuggest.querySelectorAll('.cmd-item');
    items.forEach((el, i) => {
      const selected = i === scIdx;
      el.classList.toggle('active', selected);
      el.setAttribute('aria-selected', selected ? 'true' : 'false');
    });
    scTag.setAttribute('aria-activedescendant', 'sc-agent-option-' + scIdx);
    if (items[scIdx]) items[scIdx].scrollIntoView({ block: 'nearest' });
  }

  function scMove(delta) {
    scIdx = Math.max(0, Math.min(scMatches.length - 1, scIdx + delta));
    scPaintActive();
  }

  function scPick(i) {
    if (!scMatches[i]) return;
    const picked = scMatches[i];
    scTag.value = picked.title;
    scTag.dataset.agentTag = picked.tag;
    scTagMeta.textContent = picked.tag;
    scHideSuggest();
    scTag.focus();
  }

  scTag.addEventListener('input', () => {
    delete scTag.dataset.agentTag;
    const typed = scTag.value.trim();
    const exact = agents.find(a => a.tag === typed || a.title.toLowerCase() === typed.toLowerCase());
    if (exact) {
      scTag.value = exact.title;
      scTag.dataset.agentTag = exact.tag;
      scTagMeta.textContent = exact.tag;
    } else {
      scTagMeta.textContent = '';
    }
    scShowSuggest();
  });
  scTag.addEventListener('focus', scShowSuggest);
  scTag.addEventListener('blur', () => setTimeout(scHideSuggest, 150));

  function openCreatePanel() {
    if (sessions.size >= MAX_SESSIONS) return;
    scPanel.classList.add('visible');
    scTitle.value = '';
    const preferred = agents.find(a => a.tag === 'octoweb')
      || { tag: 'octoweb', title: 'Assistant' };
    scTag.value = preferred.title;
    scTag.dataset.agentTag = preferred.tag;
    scTagMeta.textContent = preferred.tag;
    scTitle.focus();
  }
  window.__openCreatePanel = openCreatePanel;
  sessionAddBtn.addEventListener('click', openCreatePanel);
  function hideCreatePanel(restoreFocus) {
    scPanel.classList.remove('visible');
    scHideSuggest();
    if (restoreFocus) sessionAddBtn.focus({ preventScroll: true });
  }
  scCancel.addEventListener('click', () => hideCreatePanel(true));
  function submitCreate() {
    const title = scTitle.value.trim() || 'Session';
    const typed = scTag.value.trim();
    const known = agents.find(a => a.tag === typed || a.title === typed);
    const tag   = scTag.dataset.agentTag || (known && known.tag) || typed;
    if (!tag) { scTag.focus(); return; }
    window.ipc.postMessage(JSON.stringify({ type: 'acp_session_create', title, tag }));
    hideCreatePanel(false);
  }
  scCreate.addEventListener('click', submitCreate);
  [scTitle, scTag].forEach(el => {
    el.addEventListener('keydown', (e) => {
      // While the tag suggestions are open they own the arrows, Enter and Escape.
      if (el === scTag && scSuggest.classList.contains('visible')) {
        if (e.key === 'ArrowDown')                     { e.preventDefault(); scMove(1);  return; }
        if (e.key === 'ArrowUp')                       { e.preventDefault(); scMove(-1); return; }
        if (e.key === 'Enter' || e.key === 'Tab')      { e.preventDefault(); scPick(scIdx); return; }
        if (e.key === 'Escape')                        { e.preventDefault(); e.stopPropagation(); scHideSuggest(); return; }
      }
      if (e.key === 'Enter') { e.preventDefault(); submitCreate(); }
    });
  });
  scPanel.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    e.preventDefault();
    hideCreatePanel(true);
  });

  // ── Prompt history (shared module) ──────────────────────────────────────
  // MUST be initialized before bootstrap — switchTo() references _ph.
  /* PROMPT_HISTORY_JS */
  const ghostEl = document.getElementById('prompt-ghost');
  const _ph = createPromptHistory(input, ghostEl, 'Ask Octopus', function() {
    saveInput();
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 120) + 'px';
    updateSendBtn();
  });
  // Global prompt history is shared by all sessions. Rust calls this on
  // sidebar open with the persisted MRU list, and any time it wants to push
  // a refresh. Ctrl+P / Ctrl+N navigate this single list from any session.
  window.__setHistory = function(arr) {
    globalPromptHistory = Array.isArray(arr) ? arr.slice() : [];
    _ph.setHistory(globalPromptHistory);
  };

  // ── Bootstrap default session (sid=1, matches main.rs) ──────────────────
  // The main.rs spawns a default session (id=1, "Assistant", "octoweb")
  // before the sidebar HTML loads. We register it here so events arriving with
  // sid=1 find a target. If Rust restored persisted sessions from disk, it
  // will push __addSession / __renameSession / __replayMessages on
  // `sidebar_ready` to override this default.
  (function initDefault() {
    window.__addSession(1, 'Assistant', 'octoweb', 'connecting');
    // Do not accept edits under a placeholder id from a different workspace.
    input.disabled = true; // switchTo unlocks it after Rust mounts the real chat.
  })();

  // Tell Rust the JS layer is initialized. Rust uses this signal to push
  // persisted-session restore (additional sessions, renamed titles, replayed
  // messages, last-active session). Fires once per sidebar webview lifetime
  // (the webview survives toggle visibility — JS state is not re-run).
  window.ipc.postMessage(JSON.stringify({ type: 'sidebar_ready' }));

  // Callable from Rust to clear messages for a specific session
  window.__clearMessages = function(sid) {
    const s = sid ? sessions.get(sid) : active;
    if (!s) return;
    while (s.container.firstChild) s.container.removeChild(s.container.firstChild);
    s.container.append(s.thinking, s.oauthArea);
    s.thinking.className = 'activity-feed';
    s.thinking.innerHTML = '';
    s.currentAgentBubble = null;
    s.reasoning = '';
    s.reasoningEl = null;
    s.retryRow = null;
    s.turnUsage = null;
    s.currentAgentRaw = '';
    s.availableCommands = [];
    s.log = [];
    forgetRuns(s.sid);
    s.renderedFrom = 0;
    s.moreRow = null; // was just removed with the rest of the container
    if (csOpen) runChatSearch();
    if (s === active) hideCmdDropdown();
  };

  // ── Slash commands (per-session) ────────────────────────────────────────
  var cmdActiveIdx = 0;
  var cmdFiltered = [];
  var cmdVisible = false;
  // Set while the sheet lists answer lines for a `>` quote (showQuoteDropdown).
  var quoteMode = false;

  window.__setAvailableCommands = function(sid, json) {
    const s = sessions.get(sid);
    if (!s) return;
    try { s.availableCommands = JSON.parse(json); } catch(e) { s.availableCommands = []; }
  };

  // Tap workflows (from a `/workflow` probe) and pending routines (from
  // `/schedule list`) — both pushed by Rust per session.
  window.__setWorkflows = function(sid, json) {
    const s = sessions.get(sid);
    if (!s) return;
    try { s.workflows = JSON.parse(json) || []; } catch(e) { s.workflows = []; }
  };
  window.__setRoutines = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    s.routines = routinesFromMessage(text);
    if (s === active) renderRoutinesChip();
  };
  function routinesFromMessage(text) {
    var m = /^(\d+) scheduled entr/.exec(String(text || '').trim());
    return m ? parseInt(m[1], 10) : 0;
  }
  function renderRoutinesChip() {
    var btn = document.getElementById('routines-btn');
    var n = active ? (active.routines || 0) : 0;
    btn.classList.toggle('hidden', n === 0);
    document.getElementById('routines-count').textContent = n ? String(n) : '';
  }

  function showWorkflowDropdown(filter) {
    if (!active) return;
    var lower = filter.trim().toLowerCase();
    cmdFiltered = active.workflows.filter(function(w) {
      return String(w.name || '').toLowerCase().indexOf(lower) === 0;
    }).map(function(w) { return { name: 'workflow ' + w.name, description: w.description || '' }; });
    if (cmdFiltered.length === 0) { hideCmdDropdown(); return; }
    cmdActiveIdx = 0;
    renderCmdDropdown();
    cmdDropdown.classList.add('visible');
    cmdVisible = true;
  }

  function showCmdDropdown(filter) {
    if (!active) return;
    var lower = filter.toLowerCase();
    cmdFiltered = active.availableCommands.filter(function(c) {
      return c.name.toLowerCase().indexOf(lower) === 0;
    });
    if (cmdFiltered.length === 0) { hideCmdDropdown(); return; }
    cmdActiveIdx = 0;
    renderCmdDropdown();
    cmdDropdown.classList.add('visible');
    cmdVisible = true;
  }

  function hideCmdDropdown() {
    cmdDropdown.classList.remove('visible');
    cmdVisible = false;
    quoteMode = false;
    cmdFiltered = [];
    cmdActiveIdx = 0;
  }

  function renderCmdDropdown() {
    cmdDropdown.innerHTML = '';
    for (var i = 0; i < cmdFiltered.length; i++) {
      var c = cmdFiltered[i];
      var div = document.createElement('div');
      div.className = 'cmd-item' + (c.quote ? ' quote' : '') + (i === cmdActiveIdx ? ' active' : '');
      var nameEl = document.createElement('div');
      nameEl.className = 'cmd-name';
      nameEl.textContent = c.quote ? c.name : '/' + c.name;
      var descEl = document.createElement('div');
      descEl.className = 'cmd-desc';
      descEl.textContent = c.description;
      div.appendChild(nameEl);
      div.appendChild(descEl);
      (function(idx) {
        div.addEventListener('mousedown', function(e) {
          e.preventDefault();
          selectCmd(idx);
        });
        div.addEventListener('mouseenter', function() {
          cmdActiveIdx = idx;
          updateCmdActive();
        });
      })(i);
      cmdDropdown.appendChild(div);
    }
  }

  function updateCmdActive() {
    var items = cmdDropdown.querySelectorAll('.cmd-item');
    for (var i = 0; i < items.length; i++) {
      items[i].classList.toggle('active', i === cmdActiveIdx);
    }
    if (items[cmdActiveIdx]) items[cmdActiveIdx].scrollIntoView({ block: 'nearest' });
  }

  function selectCmd(idx) {
    var cmd = cmdFiltered[idx];
    if (!cmd) return;
    if (cmd.quote) { selectQuoteLine(cmd.name); return; }
    input.value = '/' + cmd.name + ' ';
    saveInput();
    if (cmd.hint) { input.placeholder = cmd.hint; }
    hideCmdDropdown();
    input.focus();
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 120) + 'px';
    updateSendBtn();
  }

  // Capture-phase keydown: intercept arrow/enter/tab/escape when dropdown is visible
  input.addEventListener('keydown', function(e) {
    if (!cmdVisible || isImeKey(e)) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault(); e.stopPropagation();
      if (cmdActiveIdx < cmdFiltered.length - 1) cmdActiveIdx++;
      updateCmdActive();
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault(); e.stopPropagation();
      if (cmdActiveIdx > 0) cmdActiveIdx--;
      updateCmdActive();
      return;
    }
    if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault(); e.stopPropagation();
      selectCmd(cmdActiveIdx);
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault(); e.stopPropagation();
      hideCmdDropdown();
      return;
    }
  }, true);

  input.addEventListener('blur', function() {
    setTimeout(hideCmdDropdown, 150);
  });

  // ── Reply: quote answers into the prompt ───────────────────────────────
  // Same flow as octomind's CLI: the Reply pill quotes a whole answer
  // (`/reply`), and `>` typed at a line start lists the lines of recent
  // answers to quote one. A quote is markdown `> ` lines, which the model reads
  // as the text being answered.
  const QUOTE_PICKER_LIMIT = 50;

  function quoteText(text) {
    return text.split('\n').map(line => line.trim() ? '> ' + line : '>').join('\n');
  }

  // Put `quote` on its own lines at the caret, with the caret on a fresh line
  // below it for the answer.
  function insertQuote(quote) {
    input.focus();
    const before = input.value.slice(0, input.selectionStart);
    const lead = before && !before.endsWith('\n') ? '\n' : '';
    document.execCommand('insertText', false, lead + quote + '\n');
    // scrollHeight under-measures a trailing "\n" (see Ctrl+J): keep the caret
    // line in view when the quote landed at the end.
    if (input.selectionStart === input.value.length) input.scrollTop = input.scrollHeight;
  }

  // Distinct lines of the session's answers that contain every typed word,
  // newest answer first, each with the time its answer arrived.
  function quoteLineItems(s, query) {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    const seen = new Set();
    const items = [];
    for (let i = s.log.length - 1; i >= 0 && items.length < QUOTE_PICKER_LIMIT; i--) {
      const rec = s.log[i];
      if (rec.role !== 'agent' || !rec.text || tryParseCommandJson(rec.text)) continue;
      const sent = rec.ts ? fmtTime(new Date(rec.ts)) : '';
      for (const raw of rec.text.split('\n')) {
        const line = raw.trim();
        // A lone code fence carries nothing worth quoting.
        if (!line || line.startsWith('```') || seen.has(line)) continue;
        const lower = line.toLowerCase();
        if (!words.every(w => lower.includes(w))) continue;
        seen.add(line);
        items.push({ name: line, description: sent, quote: true });
        if (items.length >= QUOTE_PICKER_LIMIT) break;
      }
    }
    return items;
  }

  // While the caret's line starts with `>`, the text typed after it: the
  // picker's query. null on any other line.
  function quoteQueryAtCaret() {
    const caret = input.selectionStart;
    const lineStart = input.value.lastIndexOf('\n', caret - 1) + 1;
    const typed = input.value.slice(lineStart, caret);
    return typed.charAt(0) === '>' ? typed.slice(1) : null;
  }

  // List matching lines in the command sheet. With no match the sheet hides
  // but quote mode stays on, so deleting a word brings the lines back.
  function showQuoteDropdown(query) {
    if (!active) return;
    quoteMode = true;
    cmdFiltered = quoteLineItems(active, query);
    cmdActiveIdx = 0;
    const any = cmdFiltered.length > 0;
    if (any) renderCmdDropdown();
    cmdDropdown.classList.toggle('visible', any);
    cmdVisible = any;
  }

  // Swap the `>query` before the caret for the chosen line, quoted, and move to
  // a fresh line: ready for another `>` or the answer. Text after the caret
  // stays, on the line below; a line break right at the caret is reused.
  function selectQuoteLine(line) {
    hideCmdDropdown();
    const value = input.value;
    const caret = input.selectionStart;
    const start = value.lastIndexOf('\n', caret - 1) + 1;
    input.focus();
    input.setSelectionRange(start, value.charAt(caret) === '\n' ? caret + 1 : caret);
    document.execCommand('insertText', false, quoteText(line) + '\n');
  }

  // ── Markdown render helper ─────────────────────────────────────────────
  // Two fence problems marked.js can't handle on its own:
  // 1. Streaming: an opened ``` fence whose closing ``` hasn't arrived yet
  //    renders as broken HTML — we append the missing closers.
  // 2. Nesting: a ``` block whose body itself quotes markdown that contains
  //    its own ``` fences (agent showing a draft). CommonMark closes the
  //    outer block at the first inner bare ```, leaking the rest as rendered
  //    markdown. We find each block's true extent, then give it more
  //    backticks than any fence inside it so marked keeps the inner markers
  //    literal.
  function normalizeFences(text) {
    const lines = text.split('\n');
    const fences = [];  // every fence line: {line, ticks, info}
    for (let i = 0; i < lines.length; i++) {
      const m = lines[i].match(/^[ \t]*(`{3,})(.*)/);
      if (m) fences.push({ line: i, ticks: m[1].length, info: m[2].trim() });
    }
    const isMd = s => /^(markdown|md|mdx)$/i.test(s);
    // The hard case: a bare ``` inside an open block is ambiguous — it may
    // close the block, or open a bare sub-block of quoted markdown. The only
    // signal that a block quotes markdown is a lang-tagged child (```bash,
    // ```toml) or a ```markdown opener. So: a PLAIN block (no such signal)
    // closes at its first bare ``` — CommonMark, keeps sibling blocks apart.
    // A QUOTING block instead runs to its farthest balanced ``` so its inner
    // fenced blocks stay literal.
    // ponytail: "quoting" then a fenced sibling after it would get swallowed
    // by "farthest balanced" — doesn't occur in agent output (the quote block
    // is always last), so not handled. Revisit only if that shape shows up.
    const used = new Array(fences.length).fill(false);
    const pairs = [];  // {open, close} line numbers
    for (let r = 0; r < fences.length; r++) {
      if (used[r]) continue;
      const T = fences[r].ticks;
      let depth = 0, quoting = isMd(fences[r].info), closeIdx = -1;
      for (let j = r + 1; j < fences.length; j++) {
        // Shorter marker = literal content per CommonMark — ignore.
        if (fences[j].ticks < T) continue;
        if (depth === 0 && !fences[j].info) {
          closeIdx = j;
          if (!quoting) break;  // plain block: first bare closer wins
        }
        if (fences[j].info) { depth++; quoting = true; }
        else depth = depth > 0 ? depth - 1 : depth + 1;
      }
      let close;
      if (closeIdx < 0) {  // streaming: still open — append a closer
        close = lines.length;
        lines.push('`'.repeat(T));
      } else {
        close = fences[closeIdx].line;
        for (let k = r; k <= closeIdx; k++) used[k] = true;
      }
      pairs.push({ open: fences[r].line, close: close });
    }
    // Each block must out-tick every fence nested inside it so marked keeps
    // the inner markers literal.
    for (const p of pairs) {
      let maxInner = 0;
      for (const f of fences) {
        if (f.line > p.open && f.line < p.close) maxInner = Math.max(maxInner, f.ticks);
      }
      const orig = lines[p.open].match(/`{3,}/)[0].length;
      const need = Math.max(orig, maxInner + 1);
      if (need > orig) {
        const fence = '`'.repeat(need);
        lines[p.open] = lines[p.open].replace(/`{3,}/, fence);
        if (p.close < lines.length) lines[p.close] = lines[p.close].replace(/`{3,}/, fence);
      }
    }
    return lines.join('\n');
  }

  function renderMd(raw) {
    if (typeof marked === 'undefined') return escapeHtml(raw);
    return marked.parse(normalizeFences(raw));
  }

  function escapeHtml(s) {
    return String(s == null ? '' : s)
      .replace(/&/g,'&amp;')
      .replace(/</g,'&lt;')
      .replace(/>/g,'&gt;')
      .replace(/"/g,'&quot;')
      .replace(/'/g,'&#39;');
  }
  function escapeAttr(s) { return escapeHtml(s); }

  messagesHost.addEventListener('click', e => {
    const button = e.target.closest('button.play-video');
    if (!button || !e.isTrusted) return;
    const rect = button.getBoundingClientRect();
    const raw = button.dataset.movie.replace(/^file:\/\/\//i, '/');
    let path;
    try { path = decodeURIComponent(raw); } catch { path = raw; }
    window.ipc.postMessage(JSON.stringify({ type: 'play_video', session_id: activeSid, path,
      x: (rect.left + rect.width / 2) / innerWidth, y: rect.bottom / innerHeight }));
  });

  // Per-code-block copy — called from inline onclick in custom renderer
  window.__copyCode = function(btn) {
    const block = btn.closest('.code-block');
    if (!block) return;
    const code = block.querySelector('code');
    if (!code) return;
    window.ipc.postMessage(JSON.stringify({ type: 'copy_text', text: code.textContent }));
    btn.classList.add('copied');
    const span = btn.querySelector('span');
    const oldLabel = span.textContent;
    span.textContent = 'Copied';
    setTimeout(() => { btn.classList.remove('copied'); span.textContent = oldLabel; }, 1800);
  };

  // ── Messages ────────────────────────────────────────────────────────────
  // `ts`: when a message from the log was written; a live one is from now.
  function msgTime(ts) { return fmtTime(ts ? new Date(ts) : new Date()); }
  function fmtTime(d) {
    return d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  }

  // Render the Reply composer's explicit quote lines, not Markdown in the
  // whole prompt: the unprefixed line after a quote is the user's answer.
  function renderUserText(bubble, text) {
    if (!/^>(?:[ \t]|$)/m.test(text)) { bubble.textContent = text; return; }
    let lines = [], quoted = false, fence = '';
    function flush() {
      if (!lines.length) return;
      const body = lines.join('\n');
      if (quoted) {
        const quote = document.createElement('blockquote');
        quote.textContent = body;
        bubble.appendChild(quote);
      } else {
        bubble.append(body);
      }
      lines = [];
    }
    for (const line of text.split(/\r\n|\n/)) {
      const marker = !fence && line.match(/^>(?:[ \t]|$)/);
      if (!!marker !== quoted) { flush(); quoted = !!marker; }
      lines.push(marker ? line.slice(marker[0].length) : line);
      // A literal example in a fenced code block isn't a reply.
      const delim = line.match(/^ {0,3}(`{3,}|~{3,})(.*)$/);
      if (delim) {
        if (!fence) fence = delim[1];
        else if (delim[1].startsWith(fence) && !delim[2].trim()) fence = '';
      }
    }
    flush();
  }

  function appendMessage(s, role, text, ts) {
    if (!s) return;
    const wrap   = document.createElement('div');
    wrap.className = 'msg ' + role;
    const label  = document.createElement('div');
    label.className = 'msg-label';
    const who = document.createElement('span');
    who.className = 'msg-who';
    who.textContent = role === 'user' ? 'You' : role === 'error' ? 'Error' : 'Octopus';
    const time = document.createElement('span');
    time.className = 'msg-time';
    time.textContent = msgTime(ts);
    label.appendChild(who);
    label.appendChild(time);
    const bubble = document.createElement('div');
    bubble.className = 'msg-bubble';
    if (role === 'user') renderUserText(bubble, text);
    else bubble.textContent = text;
    wrap.appendChild(label);
    wrap.appendChild(bubble);
    if (role === 'user') {
      // dataset.raw, not bubble.textContent — doc chips appended later
      // would otherwise leak their filenames into the copied text.
      wrap.dataset.raw = text;
      bubble.appendChild(makeCopyBtn(wrap));
    }
    mountMsg(s, wrap);
    logPush(s, { role: role, text: text, ts: Date.now() });
    if (s.sid === activeSid) { updateWelcome(); scrollToBottom(); }
    return bubble;
  }

  // Copy button — macOS frosted pill, top-right of bubble, shows on hover
  function makeCopyBtn(wrap) {
    const btn = document.createElement('button');
    btn.className = 'msg-copy';
    btn.title = 'Copy';
    btn.innerHTML =
      '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" style="flex-shrink:0">' +
        '<rect x="4" y="4" width="7" height="7" rx="1.5" stroke="currentColor" stroke-width="1.4"/>' +
        '<path d="M3 8H2a1 1 0 0 1-1-1V2a1 1 0 0 1 1-1h5a1 1 0 0 1 1 1v1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>' +
      '</svg>' +
      '<span>Copy</span>';
    btn.addEventListener('click', () => {
      const raw = wrap.dataset.raw || wrap.querySelector('.msg-bubble')?.textContent || '';
      window.ipc.postMessage(JSON.stringify({ type: 'copy_text', text: raw }));
      btn.classList.add('copied');
      btn.innerHTML =
        '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" style="flex-shrink:0">' +
          '<path d="M2 6l3 3 5-5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>' +
        '</svg>' +
        '<span>Copied</span>';
      setTimeout(() => {
        btn.classList.remove('copied');
        btn.innerHTML =
          '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" style="flex-shrink:0">' +
            '<rect x="4" y="4" width="7" height="7" rx="1.5" stroke="currentColor" stroke-width="1.4"/>' +
            '<path d="M3 8H2a1 1 0 0 1-1-1V2a1 1 0 0 1 1-1h5a1 1 0 0 1 1 1v1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>' +
          '</svg>' +
          '<span>Copy</span>';
      }, 1800);
    });
    return btn;
  }

  // Reply pill: quotes the whole answer into the prompt (see insertQuote).
  function makeReplyBtn(wrap) {
    const btn = document.createElement('button');
    btn.className = 'msg-copy msg-reply';
    btn.title = 'Reply to this answer';
    btn.innerHTML =
      '<svg width="10" height="10" viewBox="0 0 12 12" fill="none" style="flex-shrink:0">' +
        '<path d="M5 2.5L1.5 6L5 9.5M1.5 6H7a3.5 3.5 0 0 1 3.5 3.5V10" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>' +
      '</svg>' +
      '<span>Reply</span>';
    btn.addEventListener('click', () => insertQuote(quoteText((wrap.dataset.raw || '').trim())));
    return btn;
  }

  // ── Command output renderer ──────────────────────────────────────────
  function tryParseCommandJson(raw) {
    var trimmed = raw.trim();
    if (trimmed.charAt(0) !== '{') return null;
    try {
      var obj = JSON.parse(trimmed);
      if (obj && typeof obj === 'object' && obj.command_type) return obj;
    } catch(e) {}
    return null;
  }

  function formatLabel(key) {
    var s = key.replace(/_/g, ' ');
    return s.charAt(0).toUpperCase() + s.slice(1);
  }

  function renderCommandValue(val) {
    if (val === null || val === undefined) return '<span class="null">none</span>';
    if (typeof val === 'boolean') return '<span class="bool-' + val + '">' + val + '</span>';
    if (typeof val === 'number') return '<span class="number">' + val + '</span>';
    if (typeof val === 'string') {
      var escaped = escapeHtml(val);
      return val.indexOf('\n') >= 0 ? '<pre class="cmd-output-pre">' + escaped + '</pre>' : escaped;
    }
    if (Array.isArray(val)) {
      if (val.length === 0) return '<span class="null">none</span>';
      if (val.every(function(v) { return typeof v === 'string' || typeof v === 'number'; })) {
        var ul = '<ul class="cmd-output-list">';
        for (var i = 0; i < val.length; i++) ul += '<li>' + escapeHtml(String(val[i])) + '</li>';
        return ul + '</ul>';
      }
      var records = '<div class="cmd-records">';
      for (var j = 0; j < val.length; j++) {
        records += '<div class="cmd-record">' + renderCommandValue(val[j]) + '</div>';
      }
      return records + '</div>';
    }
    if (typeof val === 'object') {
      return '<div class="cmd-output-nested">' + renderCommandTable(val) + '</div>';
    }
    return escapeHtml(String(val));
  }

  function renderCommandTable(obj) {
    if (!obj || Object.keys(obj).length === 0) return '<span class="null">none</span>';
    var html = '<table class="cmd-output-table">';
    for (var key in obj) {
      if (!obj.hasOwnProperty(key)) continue;
      html += '<tr><td class="cmd-output-key">' + escapeHtml(formatLabel(key)) + '</td>';
      html += '<td class="cmd-output-val">' + renderCommandValue(obj[key]) + '</td></tr>';
    }
    return html + '</table>';
  }

  // ── Per-command beautiful renderers ─────────────────────────────────
  // Each renderer returns inner HTML for the body of the .cmd-output card.
  // Schemas were captured by probing `octomind acp assistant:general`.
  // Unknown command_type falls back to the generic key/value table.
  function fmtTokens(n) {
    if (n == null) return '0';
    n = Number(n);
    if (n >= 1e9) return (n / 1e9).toFixed(2) + 'B';
    if (n >= 1e6) return (n / 1e6).toFixed(2) + 'M';
    if (n >= 1e3) return (n / 1e3).toFixed(1) + 'K';
    return String(n);
  }
  function fmtCost(n) {
    var v = Number(n) || 0;
    if (v === 0) return '$0';
    if (v < 0.01) return '$' + v.toFixed(5);
    return '$' + v.toFixed(4);
  }
  function fmtMs(ms) {
    var v = Number(ms) || 0;
    if (v < 1000) return v + 'ms';
    if (v < 60000) return (v / 1000).toFixed(1) + 's';
    if (v < 3600000) return Math.floor(v / 60000) + 'm ' + Math.floor((v % 60000) / 1000) + 's';
    return Math.floor(v / 3600000) + 'h ' + Math.floor((v % 3600000) / 60000) + 'm';
  }
  function fmtSeconds(seconds) {
    var v = Math.max(0, Number(seconds) || 0);
    if (v < 60) return Math.floor(v) + 's';
    if (v < 3600) return Math.floor(v / 60) + 'm ' + Math.floor(v % 60) + 's';
    if (v < 86400) return Math.floor(v / 3600) + 'h ' + Math.floor((v % 3600) / 60) + 'm';
    return Math.floor(v / 86400) + 'd ' + Math.floor((v % 86400) / 3600) + 'h';
  }
  function fmtAgo(seconds) {
    if (seconds === null || seconds === undefined) return '';
    return fmtSeconds(seconds) + ' ago';
  }
  function statusKind(status) {
    var s = String(status || '').toLowerCase();
    if (s === 'done' || s === 'completed' || s === 'running' || s === 'active' || s === 'ok') return 'ok';
    if (s === 'failed' || s === 'error' || s === 'dead' || s === 'unreachable') return 'err';
    if (s === 'cancelled' || s === 'canceled' || s === 'inactive' || s === 'off') return 'muted';
    return 'warn';
  }
  function statusBadge(status) {
    var label = String(status || 'unknown');
    return '<span class="cmd-badge ' + statusKind(label) + '">' + escapeHtml(label) + '</span>';
  }
  function messageBlock(message, isError) {
    var text = String(message || '');
    if (!text) return emptyState(isError ? 'Command failed' : 'No output');
    var cls = 'cmd-output-pre' + (isError ? ' cmd-error-text' : '');
    return '<pre class="' + cls + '">' + escapeHtml(text) + '</pre>';
  }
  function agentFacts(a) {
    var facts = [];
    if (a.model) facts.push(String(a.model));
    if (a.tokens_input != null || a.tokens_output != null) {
      facts.push(fmtTokens(a.tokens_input) + ' in');
      facts.push(fmtTokens(a.tokens_output) + ' out');
    }
    if (Number(a.tokens_cached) > 0) facts.push(fmtTokens(a.tokens_cached) + ' cached');
    if (a.cost != null) facts.push(fmtCost(a.cost));
    if (a.tool_calls != null) facts.push(String(a.tool_calls) + ' tools');
    return facts;
  }
  function agentRow(a, running) {
    a = a || {};
    var status = String(a.status || (running ? 'running' : 'unknown'));
    var when = running ? fmtSeconds(a.elapsed_secs) : fmtAgo(a.ago_secs);
    var html = '<div class="cmd-item-row stack cmd-agent-row"><div class="cmd-item-head">' +
      statusBadge(status) +
      '<span class="cmd-item-name">' + escapeHtml(String(a.role || 'agent')) + '</span>' +
      (when ? '<span class="cmd-item-meta">' + escapeHtml(when) + '</span>' : '') +
      '</div>';
    if (a.id) html += '<div class="cmd-agent-id">' + escapeHtml(String(a.id)) + '</div>';
    var facts = agentFacts(a);
    if (facts.length) {
      html += '<div class="cmd-agent-facts">';
      for (var i = 0; i < facts.length; i++) html += '<span>' + escapeHtml(facts[i]) + '</span>';
      html += '</div>';
    }
    if (a.workdir) html += '<div class="cmd-agent-path">' + escapeHtml(String(a.workdir)) + '</div>';
    if (a.last_action) html += '<div class="cmd-agent-action">' + escapeHtml(String(a.last_action)) + '</div>';
    return html + '</div>';
  }
  function quotaRow(label, used, cap, suffix) {
    var spent = Math.max(0, Number(used) || 0);
    var limit = Math.max(0, Number(cap) || 0);
    var pct = limit > 0 ? Math.min(100, spent / limit * 100) : 0;
    var cls = pct >= 100 ? ' err' : (pct >= 80 ? ' warn' : '');
    var value = suffix === 'GB'
      ? spent.toFixed(2) + ' / ' + limit.toFixed(2) + ' GB'
      : '$' + spent.toFixed(2) + ' / $' + limit.toFixed(2);
    return '<div class="cmd-quota"><div class="cmd-quota-head">' +
      '<span class="cmd-quota-name">' + escapeHtml(String(label)) + '</span>' +
      '<span class="cmd-quota-value">' + escapeHtml(value) + '</span></div>' +
      '<div class="cmd-quota-track"><span class="cmd-quota-fill' + cls + '" style="width:' + pct.toFixed(1) + '%"></span></div></div>';
  }
  function statTile(label, val, opts) {
    opts = opts || {};
    var cls = 'cmd-stat' + (opts.cls ? ' ' + opts.cls : '');
    var sub = opts.sub ? '<div class="cmd-stat-sub">' + escapeHtml(opts.sub) + '</div>' : '';
    return '<div class="' + cls + '">' +
      '<div class="cmd-stat-label">' + escapeHtml(label) + '</div>' +
      '<div class="cmd-stat-val">' + escapeHtml(String(val)) + '</div>' + sub +
      '</div>';
  }
  function switchCard(label, oldVal, newVal, changed, _icon) {
    var flow;
    if (changed && oldVal && newVal && oldVal !== newVal) {
      flow = '<span class="cmd-pill muted">' + escapeHtml(String(oldVal)) + '</span>' +
             '<span class="cmd-arrow">→</span>' +
             '<span class="cmd-pill accent">' + escapeHtml(String(newVal)) + '</span>';
    } else {
      var cur = newVal || oldVal || '—';
      flow = '<span class="cmd-pill accent">' + escapeHtml(String(cur)) + '</span>' +
             (changed ? '' : '<span class="cmd-current">unchanged</span>');
    }
    return '<div class="cmd-switch">' +
      '<span class="cmd-switch-label">' + escapeHtml(label) + '</span>' + flow +
    '</div>';
  }
  function toast(msg, isErr) {
    return '<div class="cmd-toast' + (isErr ? ' err' : '') + '">' +
      '<span class="cmd-toast-icon">' + (isErr ? ICON_X_CIRCLE : ICON_CHECK_CIRCLE) + '</span>' +
      '<span>' + escapeHtml(String(msg)) + '</span>' +
    '</div>';
  }
  function emptyState(msg) {
    return '<div class="cmd-empty">' + escapeHtml(msg) + '</div>';
  }

  var CMD_RENDERERS = {
    model: function(o) {
      var html = switchCard('Model', o.old_model, o.new_model, !!o.changed, 'M');
      if (o.save_error) html += '<div class="cmd-section-title">Warning</div>' + messageBlock(o.save_error, true);
      return html;
    },
    role: function(o) {
      var html = switchCard('Role', o.old_role, o.new_role || o.current_role, !!o.changed, 'R');
      if (Array.isArray(o.available_roles) && o.available_roles.length) {
        html += '<div class="cmd-section-title">Available roles</div>';
        html += '<div class="cmd-chips">';
        for (var i = 0; i < o.available_roles.length; i++) {
          var r = o.available_roles[i];
          var active = (r === (o.current_role || o.new_role));
          html += '<span class="cmd-chip' + (active ? ' active' : '') + '">' + escapeHtml(r) + '</span>';
        }
        html += '</div>';
      }
      if (o.save_error) html += '<div class="cmd-section-title">Warning</div>' + messageBlock(o.save_error, true);
      return html;
    },
    effort: function(o) {
      var html = switchCard('Effort', o.old_effort, o.new_effort, !!o.changed, 'E');
      if (o.save_error) html += '<div class="cmd-section-title">Warning</div>' + messageBlock(o.save_error, true);
      return html;
    },
    loglevel: function(o) {
      var html = switchCard('Log level', o.old_level, o.new_level || o.current_level, !!o.changed, 'L');
      if (Array.isArray(o.available_levels) && o.available_levels.length) {
        html += '<div class="cmd-section-title">Available levels</div>';
        html += '<div class="cmd-chips">';
        for (var i = 0; i < o.available_levels.length; i++) {
          var lv = o.available_levels[i];
          var active = (lv === (o.current_level || o.new_level));
          html += '<span class="cmd-chip' + (active ? ' active' : '') + '">' + escapeHtml(lv) + '</span>';
        }
        html += '</div>';
      }
      return html;
    },
    info: function(o) {
      var totalTokens = Number(o.tokens_used || 0) + Number(o.tokens_cached || 0) +
        Number(o.tokens_cache_write || 0) + Number(o.tokens_reasoning || 0);
      var stats = '<div class="cmd-stats">';
      stats += statTile('Model', o.model || '—', { cls: 'accent' });
      stats += statTile('Role', o.role || '—');
      stats += statTile('Total tokens', fmtTokens(totalTokens), { cls: 'accent' });
      stats += statTile('Cost', fmtCost(o.total_cost), { cls: 'success' });
      stats += statTile('Input', fmtTokens(o.tokens_input));
      stats += statTile('Output', fmtTokens(o.tokens_output));
      stats += statTile('Cached', fmtTokens(o.tokens_cached));
      stats += statTile('Cache write', fmtTokens(o.tokens_cache_write));
      if (o.tokens_reasoning) stats += statTile('Reasoning', fmtTokens(o.tokens_reasoning));
      if (o.tokens_per_second) stats += statTile('Tokens/sec', Number(o.tokens_per_second).toFixed(1));
      if (o.cache_savings) stats += statTile('Cache savings', fmtCost(o.cache_savings));
      stats += '</div>';
      var meta = '<div class="cmd-section-title">Session</div>';
      meta += '<div class="cmd-stats">';
      meta += statTile('Name', o.session_name || '—');
      if (o.cache_markers_system != null) meta += statTile('Sys markers', String(o.cache_markers_system));
      if (o.cache_markers_tool != null) meta += statTile('Tool markers', String(o.cache_markers_tool));
      if (o.cache_markers_content != null) meta += statTile('Content markers', String(o.cache_markers_content));
      if (o.cache_non_cached_tokens != null) meta += statTile('Non-cached', fmtTokens(o.cache_non_cached_tokens));
      meta += '</div>';
      if (o.timing && (o.timing.requests || o.timing.completed_turns)) {
        meta += '<div class="cmd-section-title">Timing</div><div class="cmd-stats">';
        meta += statTile('Requests', o.timing.requests || 0);
        meta += statTile('Avg request', fmtMs(o.timing.avg_request_time_ms));
        meta += statTile('Turns', o.timing.completed_turns || 0);
        meta += statTile('Avg turn', fmtMs(o.timing.avg_turn_time_ms));
        meta += '</div>';
      }
      var averages = [];
      if (o.avg_tokens_per_compression) averages.push(['Per compression', fmtTokens(o.avg_tokens_per_compression)]);
      if (o.avg_tokens_per_tool) averages.push(['Per tool', fmtTokens(o.avg_tokens_per_tool)]);
      if (o.avg_tokens_per_response) averages.push(['Per response', fmtTokens(o.avg_tokens_per_response)]);
      if (o.avg_input_tokens) averages.push(['Input/request', fmtTokens(o.avg_input_tokens)]);
      if (averages.length) {
        meta += '<div class="cmd-section-title">Averages</div><div class="cmd-stats">';
        for (var ai = 0; ai < averages.length; ai++) meta += statTile(averages[ai][0], averages[ai][1]);
        meta += '</div>';
      }
      var detailSections = [
        ['Compression', o.compression_stats],
        ['Agents', o.agents_stats],
        ['Supervisor', o.supervisor_stats],
        ['Learning', o.learning_stats]
      ];
      for (var ds = 0; ds < detailSections.length; ds++) {
        var detail = detailSections[ds][1];
        if (detail && typeof detail === 'object' && Object.keys(detail).length) {
          meta += '<div class="cmd-section-title">' + detailSections[ds][0] + '</div>' + renderCommandTable(detail);
        }
      }
      return stats + meta;
    },
    copy: function(o) {
      if (!o.copied) return toast('Nothing to copy', true);
      return toast('Copied ' + (o.length || 0) + ' chars to clipboard');
    },
    clear: function(o) {
      return toast(o.message || (o.success ? 'Conversation cleared' : 'Unable to clear'), !o.success);
    },
    done: function(o) {
      if (!o.done) return toast('Task was not finalized', true);
      var html = toast('Task finalized');
      var states = [
        ['Memory', o.memorized],
        ['Summary', o.summarized],
        ['Session', o.saved]
      ];
      html += '<div class="cmd-section-title">Completion</div><div class="cmd-chips">';
      for (var i = 0; i < states.length; i++) {
        if (states[i][1] == null) continue;
        html += '<span class="cmd-chip' + (states[i][1] ? ' active' : '') + '">' +
          escapeHtml(states[i][0]) + ' ' + (states[i][1] ? '✓' : '—') + '</span>';
      }
      return html + '</div>';
    },
    image: function(o) {
      if (o.error) return toast(o.error, true);
      return toast(o.image_attached ? 'Image attached: ' + (o.path || '') : 'No image attached', !o.image_attached);
    },
    video: function(o) {
      if (o.error) return toast(o.error, true);
      return toast(o.video_attached ? 'Video attached: ' + (o.path || '') : 'No video attached', !o.video_attached);
    },
    rename: function(o) {
      return toast(o.title ? 'Renamed to ' + o.title : 'Session title cleared');
    },
    workflow: function(o) {
      var d = o.data || {};
      if (d.subcommand === 'error') return toast(String(d.message || 'Workflow failed'), true);
      if (d.subcommand === 'run') {
        var head = '<div class="cmd-section-title">' + escapeHtml(String(d.name || 'workflow')) + '</div>';
        return head + renderMd(String(d.output || ''));
      }
      var list = Array.isArray(d.workflows) ? d.workflows : [];
      if (!list.length) return emptyState('No tap workflows installed');
      var html = '<div class="cmd-section-title">' + list.length + ' workflows — /workflow &lt;name&gt; &lt;input&gt;</div>';
      for (var i = 0; i < list.length; i++) {
        html += '<div class="cmd-toast"><span class="cmd-toast-icon" style="color:var(--accent)">▶</span><span><b>' +
          escapeHtml(String(list[i].name || '')) + '</b> ' + escapeHtml(String(list[i].description || '')) + '</span></div>';
      }
      return html;
    },
    schedule: function(o) {
      var d = o.data || {};
      var msg = String(d.message || '');
      if (d.is_error || d.subcommand === 'error') return toast(msg || 'Schedule command failed', true);
      if (!msg && d.subcommand === 'help') {
        return messageBlock('/schedule [list|add|remove|edit] [id] [when=...] [message=...]', false);
      }
      var lines = msg.split('\n').map(escapeHtml).join('<br>');
      return '<div class="cmd-toast"><span class="cmd-toast-icon" style="color:var(--accent)">⏱</span><span>' + lines + '</span></div>';
    },
    help: function(o) {
      var arr = Array.isArray(o.commands) ? o.commands : [];
      if (!arr.length) return emptyState('No commands available');
      var html = '<div class="cmd-section-title">' + arr.length + ' commands</div>';
      html += '<div class="cmd-chips">';
      for (var i = 0; i < arr.length; i++) {
        html += '<span class="cmd-chip">' + escapeHtml(arr[i]) + '</span>';
      }
      html += '</div>';
      return html;
    },
    list: function(o) {
      var md = String(o.plain_text || '');
      var html = '';
      if (md) {
        html = '<div class="cmd-md">' + (typeof marked !== 'undefined' ? marked.parse(md) : escapeHtml(md)) + '</div>';
      } else {
        var sessions = Array.isArray(o.sessions) ? o.sessions : [];
        html = '<div class="cmd-stats">' +
          statTile('Sessions', o.total_sessions != null ? o.total_sessions : sessions.length, { cls: 'accent' }) +
          statTile('Page', (o.page || 1) + ' / ' + (o.total_pages || 1)) + '</div>';
        if (!sessions.length) return html + emptyState('No sessions found');
        html += '<div class="cmd-items">';
        for (var si = 0; si < sessions.length; si++) {
          var se = sessions[si] || {};
          html += '<div class="cmd-item-row stack"><div class="cmd-item-head">' +
            '<span class="cmd-item-name">' + escapeHtml(String(se.name || '?')) + '</span>' +
            (se.is_current ? '<span class="cmd-badge ok">current</span>' : '') +
            '</div><div class="cmd-agent-facts">' +
            '<span>' + escapeHtml(String(se.created || '')) + '</span>' +
            '<span>' + escapeHtml(String(se.model || '')) + '</span>' +
            '<span>' + escapeHtml(fmtTokens(se.tokens)) + '</span>' +
            '<span>' + escapeHtml(fmtCost(se.cost)) + '</span></div>' +
            (se.title ? '<div class="cmd-item-desc">' + escapeHtml(String(se.title)) + '</div>' : '') + '</div>';
        }
        html += '</div>';
      }
      return html;
    },
    run: function(o) {
      var d = o.data || {};
      if (o.command_executed) {
        if (d.success === false) {
          var failed = toast(d.error || ('Command failed: ' + o.command_executed), true);
          if (Array.isArray(d.available_commands) && d.available_commands.length) {
            failed += '<div class="cmd-section-title">Available commands</div>' + renderCommandValue(d.available_commands);
          }
          return failed;
        }
        var ran = toast('Ran command: ' + o.command_executed);
        if (d.result != null) ran += '<div class="cmd-section-title">Result</div>' + renderCommandValue(d.result);
        return ran;
      }
      var cmds = Array.isArray(d.commands) ? d.commands : [];
      var html = '<div class="cmd-section-title">' + escapeHtml(d.message || 'Available') + '</div>';
      if (!cmds.length) return html + emptyState('No commands defined');
      html += '<div class="cmd-chips">';
      for (var i = 0; i < cmds.length; i++) {
        html += '<span class="cmd-chip">' + escapeHtml(cmds[i]) + '</span>';
      }
      html += '</div>';
      return html;
    },
    workflow: function(o) {
      var d = o.data || {};
      if (o.workflow_executed) return toast('Ran workflow: ' + o.workflow_executed);
      // Octomind replies `{ subcommand: run | show | error | list, … }`.
      if (d.subcommand === 'error') return toast(d.message || 'Workflow failed', true);
      if (d.subcommand === 'run') {
        return toast('Ran workflow: ' + d.name) +
          '<div class="cmd-section-title">Result</div>' + messageBlock(d.output, false);
      }
      if (d.subcommand === 'show') {
        return '<div class="cmd-section-title">' + escapeHtml(d.name + (d.source_tap ? ' · ' + d.source_tap : '')) + '</div>' +
          messageBlock(d.definition, false);
      }
      var wfs = Array.isArray(d.workflows) ? d.workflows : [];
      var html = '<div class="cmd-section-title">' + escapeHtml(d.message || 'Workflows') + '</div>';
      if (!wfs.length) return html + emptyState('No workflows defined');
      html += '<div class="cmd-items">';
      for (var i = 0; i < wfs.length; i++) {
        var w = wfs[i];
        var name = Array.isArray(w) ? w[0] : (w.name || '');
        var desc = Array.isArray(w) ? (w[1] || '') : (w.description || '');
        html += '<div class="cmd-item-row">' +
          '<span class="cmd-item-name">' + escapeHtml(name) + '</span>' +
          '<span class="cmd-item-desc">' + escapeHtml(desc) + '</span>' +
        '</div>';
      }
      html += '</div>';
      return html;
    },
    mcp: function(o) {
      var d = o.data || {};
      if (d.message && (!d.servers || (Array.isArray(d.servers) && !d.servers.length))) {
        return messageBlock(d.message, d.subcommand === 'error' || d.is_error);
      }
      var html = '';

      // `/mcp list` groups tool names under server keys.
      if (d.servers && !Array.isArray(d.servers) && typeof d.servers === 'object') {
        var names = Object.keys(d.servers).sort();
        html += '<div class="cmd-stats">' +
          statTile('Servers', names.length, { cls: 'accent' }) +
          statTile('Tools', d.total_tools != null ? d.total_tools : 0) + '</div>';
        if (!names.length) return html + emptyState('No MCP servers configured');
        html += '<div class="cmd-section-title">Servers</div><div class="cmd-items">';
        for (var n = 0; n < names.length; n++) {
          var groupedTools = Array.isArray(d.servers[names[n]]) ? d.servers[names[n]] : [];
          html += '<div class="cmd-item-row stack"><div class="cmd-item-head">' +
            '<span class="cmd-item-name">' + escapeHtml(names[n]) + '</span>' +
            '<span class="cmd-item-meta">' + groupedTools.length + ' tools</span></div>';
          if (groupedTools.length) {
            html += '<div class="cmd-tools-inline">';
            for (var gt = 0; gt < groupedTools.length; gt++) {
              html += '<span class="cmd-tool-tag">' + escapeHtml(String(groupedTools[gt])) + '</span>';
            }
            html += '</div>';
          }
          html += '</div>';
        }
        return html + '</div>';
      }

      // `/mcp info|full|health` returns one structured record per server.
      var srv = Array.isArray(d.servers) ? d.servers : [];
      if (!srv.length) {
        var rest = {};
        for (var dk in d) if (dk !== 'subcommand') rest[dk] = d[dk];
        return Object.keys(rest).length ? renderCommandTable(rest) : emptyState('No MCP servers configured');
      }
      html += '<div class="cmd-stats">' +
        statTile('Servers', srv.length, { cls: 'accent' }) +
        statTile('Tools', d.total_tools != null ? d.total_tools : 0) + '</div>';
      html += '<div class="cmd-section-title">Servers</div>';
      html += '<div class="cmd-items">';
      for (var i = 0; i < srv.length; i++) {
        var s = srv[i];
        var tools = Array.isArray(s.tools) ? s.tools : [];
        var meta = [];
        if (s.connection_type) meta.push(s.connection_type);
        if (s.restart_count) meta.push(s.restart_count + ' restarts');
        if (s.consecutive_failures) meta.push(s.consecutive_failures + ' failures');
        html += '<div class="cmd-item-row stack">' +
          '<div class="cmd-item-head">' +
            '<span class="cmd-item-name">' + escapeHtml(s.name || '?') + '</span>' +
            statusBadge(s.health || 'unknown') +
            (meta.length ? '<span class="cmd-item-meta">' + escapeHtml(meta.join(' · ')) + '</span>' : '') +
          '</div>';
        if (tools.length) {
          html += '<div class="cmd-tools-inline">';
          for (var j = 0; j < tools.length; j++) {
            html += '<span class="cmd-tool-tag">' + escapeHtml(String(tools[j])) + '</span>';
          }
          html += '</div>';
        }
        html += '</div>';
      }
      html += '</div>';
      return html;
    },
    plan: function(o) {
      if (!o.has_plan) {
        var empty = '<div class="cmd-empty">' + escapeHtml(o.display || 'No active plan') + '</div>';
        if (Array.isArray(o.knowledge) && o.knowledge.length) {
          empty += '<div class="cmd-section-title">Knowledge</div>' + renderCommandValue(o.knowledge);
        }
        return empty;
      }
      var planText = typeof o.display === 'string' ? o.display : '';
      var html = planText
        ? '<div class="cmd-md">' + (typeof marked !== 'undefined' ? marked.parse(planText) : escapeHtml(planText)) + '</div>'
        : renderCommandValue(o.plan);
      if (Array.isArray(o.knowledge) && o.knowledge.length) {
        html += '<div class="cmd-section-title">Knowledge</div>' + renderCommandValue(o.knowledge);
      }
      return html;
    },
    prompt: function(o) {
      var d = o.data || {};
      if (d.action === 'execute') {
        if (d.success === false) {
          var failed = toast(d.error || 'Prompt template failed', true);
          if (Array.isArray(d.available_prompts) && d.available_prompts.length) {
            failed += '<div class="cmd-section-title">Available prompts</div>' + renderCommandValue(d.available_prompts);
          }
          return failed;
        }
        var executed = toast('Started prompt: ' + (d.prompt_name || 'template'));
        if (d.prompt_content) executed += '<div class="cmd-section-title">Prompt</div>' + messageBlock(d.prompt_content, false);
        return executed;
      }
      var prompts = Array.isArray(d.prompts) ? d.prompts : [];
      if (!prompts.length) return emptyState('No prompts available');
      var html = '<div class="cmd-section-title">' + prompts.length + ' prompt templates</div>';
      html += '<div class="cmd-items">';
      for (var i = 0; i < prompts.length; i++) {
        var p = prompts[i];
        html += '<div class="cmd-item-row">' +
          '<span class="cmd-item-name">' + escapeHtml(p.name || '') + '</span>' +
          '<span class="cmd-item-desc">' + escapeHtml(p.description || '') + '</span>' +
        '</div>';
      }
      html += '</div>';
      return html;
    },
    skill: function(o) {
      var d = o.data || {};
      if (d.subcommand === 'error') return toast(d.message || 'Skill command failed', true);
      if (d.subcommand === 'use') return toast('Enabled skill: ' + (d.name || ''));
      if (d.subcommand === 'forget') return toast('Disabled skill: ' + (d.name || ''));
      var skills = Array.isArray(d.skills) ? d.skills : [];
      var html = '<div class="cmd-stats">';
      html += statTile('Total', d.total != null ? d.total : skills.length, { cls: 'accent' });
      if (d.active_count != null) html += statTile('Active', d.active_count, { cls: 'success' });
      if (d.page) html += statTile('Page', d.page);
      if (d.pattern) html += statTile('Filter', d.pattern);
      html += '</div>';
      if (!skills.length) return html + emptyState('No skills');
      html += '<div class="cmd-section-title">Skills</div>';
      html += '<div class="cmd-items">';
      for (var i = 0; i < skills.length; i++) {
        var s = skills[i];
        var doms = Array.isArray(s.domains) && s.domains.length ? s.domains.join(', ') : '';
        html += '<div class="cmd-item-row stack">' +
          '<div class="cmd-item-head">' +
            '<span class="cmd-item-name">' + escapeHtml(s.name || '') + '</span>' +
            '<span class="cmd-badge ' + (s.active ? 'ok' : 'muted') + '">' + (s.active ? 'on' : 'off') + '</span>' +
            (doms ? '<span class="cmd-item-meta">' + escapeHtml(doms) + '</span>' : '') +
          '</div>' +
          '<div class="cmd-item-desc">' + escapeHtml(s.description || '') + '</div>' +
        '</div>';
      }
      html += '</div>';
      return html;
    },
    monitor: function(o) {
      var d = o.data || {};
      var failed = d.is_error || d.subcommand === 'error';
      return messageBlock(d.message || (failed ? 'Monitor command failed' : 'No running monitors'), failed);
    },
    learning: function(o) {
      var d = o.data || {};
      if (d.subcommand === 'error') return toast(d.message || 'Learning command failed', true);
      if (d.subcommand === 'list' || Array.isArray(d.lessons)) {
        var lessons = Array.isArray(d.lessons) ? d.lessons : [];
        var html = '<div class="cmd-stats">' +
          statTile('Lessons', d.total != null ? d.total : lessons.length, { cls: 'accent' }) +
          statTile('Role', d.role || '—') +
          statTile('Project', d.project || '—') +
          statTile('Page', (d.page || 1) + ' / ' + (d.total_pages || 0)) + '</div>';
        if (!lessons.length) return html + emptyState('No lessons stored');
        html += '<div class="cmd-section-title">Lessons</div><div class="cmd-items">';
        for (var i = 0; i < lessons.length; i++) {
          var l = lessons[i] || {};
          var title = l.title || l.content || ('Lesson ' + (l.index || i + 1));
          var preview = String(l.content || '');
          if (title === l.content) preview = '';
          if (preview.length > 240) preview = preview.slice(0, 240) + '…';
          html += '<div class="cmd-item-row stack"><div class="cmd-item-head">' +
            '<span class="cmd-item-name">' + escapeHtml(String(l.index || i + 1)) + '</span>' +
            (l.memory_type ? '<span class="cmd-badge info">' + escapeHtml(String(l.memory_type)) + '</span>' : '') +
            (l.scope ? '<span class="cmd-item-meta">' + escapeHtml(String(l.scope)) + '</span>' : '') +
            (l.outcome ? statusBadge(l.outcome) : '') + '</div>' +
            '<div class="cmd-item-desc">' + escapeHtml(String(title)) + '</div>' +
            (preview ? '<div class="cmd-item-desc">' + escapeHtml(preview) + '</div>' : '');
          if (Array.isArray(l.tags) && l.tags.length) {
            html += '<div class="cmd-tools-inline">';
            for (var j = 0; j < l.tags.length; j++) html += '<span class="cmd-tool-tag">' + escapeHtml(String(l.tags[j])) + '</span>';
            html += '</div>';
          }
          html += '</div>';
        }
        return html + '</div>';
      }
      if (d.subcommand === 'show') {
        var shown = '<div class="cmd-section-title">' + escapeHtml(String(d.title || d.id || 'Lesson')) + '</div>' +
          messageBlock(d.content || '', false);
        var details = {};
        for (var key in d) if (key !== 'subcommand' && key !== 'title' && key !== 'content') details[key] = d[key];
        return shown + '<div class="cmd-section-title">Details</div>' + renderCommandTable(details);
      }
      if (d.message) return messageBlock(d.message, false);
      var learningRest = {};
      for (var lk in d) if (lk !== 'subcommand') learningRest[lk] = d[lk];
      return renderCommandTable(learningRest);
    },
    agents: function(o) {
      if (o.detail) {
        var detail = o.detail;
        var html = agentRow(detail, String(detail.status) === 'running');
        if (!detail.last_action) html += emptyState('No activity yet');
        return html;
      }
      var running = Array.isArray(o.running) ? o.running : [];
      var finished = Array.isArray(o.finished) ? o.finished : [];
      var html = '<div class="cmd-stats">' +
        statTile('Total', o.total != null ? o.total : running.length + finished.length, { cls: 'accent' }) +
        statTile('Running', running.length, running.length ? { cls: 'success' } : {}) +
        statTile('Finished', finished.length) + '</div>';
      if (!running.length && !finished.length) return html + emptyState('No agents offloaded in this session');
      if (running.length) {
        html += '<div class="cmd-section-title">Running</div><div class="cmd-items">';
        for (var i = 0; i < running.length; i++) html += agentRow(running[i], true);
        html += '</div>';
      }
      if (finished.length) {
        html += '<div class="cmd-section-title">Recent</div><div class="cmd-items">';
        for (var j = 0; j < finished.length; j++) html += agentRow(finished[j], false);
        html += '</div>';
      }
      return html;
    },
    usage: function(o) {
      if (!o.signed_in) return emptyState('Sign in to view account usage');
      var html = '<div class="cmd-stats">' +
        statTile('Account', o.account || 'Signed in', { cls: 'accent' }) +
        statTile('Balance', fmtCost(o.balance_usd), { cls: 'success' }) + '</div>';
      var windows = Array.isArray(o.windows) ? o.windows : [];
      if (windows.length) {
        html += '<div class="cmd-section-title">Spend limits</div><div class="cmd-quotas">';
        for (var i = 0; i < windows.length; i++) {
          var w = windows[i] || {};
          var committed = Number(w.spent_usd || 0) + Number(w.reserved_usd || 0);
          html += quotaRow(w.label || 'Window', committed, w.allowance_usd, 'USD');
        }
        html += '</div>';
      }
      if (o.storage_quota_gb != null || o.network_included_gb != null) {
        html += '<div class="cmd-section-title">Cloud resources</div><div class="cmd-quotas">';
        if (o.storage_quota_gb != null) html += quotaRow('Storage', o.storage_gb, o.storage_quota_gb, 'GB');
        if (o.network_included_gb != null) html += quotaRow('Network', o.network_used_gb, o.network_included_gb, 'GB');
        html += '</div>';
      }
      return html;
    },
    login: function(o) {
      if (o.already_signed_in) return toast('Already signed in' + (o.account ? ' as ' + o.account : ''));
      var html = toast('Sign-in started');
      if (o.user_code) html += '<div class="cmd-section-title">Verification code</div><span class="cmd-pill accent">' + escapeHtml(String(o.user_code)) + '</span>';
      if (o.verification_url) html += '<div class="cmd-section-title">Open in browser</div><div class="cmd-agent-path">' + escapeHtml(String(o.verification_url)) + '</div>';
      return html;
    },
    share: function(o) {
      var html = toast('Session shared');
      if (o.url) html += '<div class="cmd-section-title">Share URL</div><div class="cmd-agent-path">' + escapeHtml(String(o.url)) + '</div>';
      if (o.id) html += '<div class="cmd-stat-sub">ID ' + escapeHtml(String(o.id)) + '</div>';
      return html;
    },
    analyze: function(o) {
      var html = toast('Session viewer ready');
      if (o.url) html += '<div class="cmd-section-title">Local viewer</div><div class="cmd-agent-path">' + escapeHtml(String(o.url)) + '</div>';
      if (o.port != null) html += '<div class="cmd-stat-sub">Port ' + escapeHtml(String(o.port)) + '</div>';
      return html;
    },
    report: function(o) {
      var t = o.totals || {};
      var html = '<div class="cmd-stats">';
      html += statTile('Tool calls', t.total_tool_calls != null ? t.total_tool_calls : 0, { cls: 'accent' });
      html += statTile('Total cost', fmtCost(t.total_cost), { cls: 'success' });
      html += statTile('AI time', fmtMs(t.total_ai_time_ms));
      html += statTile('Processing', fmtMs(t.total_processing_time_ms));
      html += statTile('Task time', fmtMs(t.total_task_time_ms));
      html += '</div>';
      var entries = Array.isArray(o.entries) ? o.entries : [];
      if (entries.length) {
        html += '<div class="cmd-section-title">' + entries.length + ' entries</div>';
        html += '<div class="cmd-items">';
        for (var i = 0; i < entries.length; i++) {
          var e = entries[i];
          var name = e.user_request || e.tool || e.name || e.command || ('Request ' + (i + 1));
          name = String(name).replace(/\s+/g, ' ').trim();
          if (name.length > 180) name = name.slice(0, 180) + '…';
          var meta = [];
          var calls = e.tool_calls != null ? e.tool_calls : e.calls;
          if (calls != null) meta.push(calls + ' tools');
          if (e.cost != null) meta.push(typeof e.cost === 'string' ? e.cost : fmtCost(e.cost));
          if (e.task_time) meta.push('task ' + e.task_time);
          if (e.ai_time) meta.push('AI ' + e.ai_time);
          if (e.processing_time) meta.push('processing ' + e.processing_time);
          if (e.ai_time_ms != null) meta.push('AI ' + fmtMs(e.ai_time_ms));
          html += '<div class="cmd-item-row stack">' +
            '<div class="cmd-item-head"><span class="cmd-item-name">' + (i + 1) + '</span>' +
            '<span class="cmd-item-meta">' + escapeHtml(meta.join(' · ')) + '</span></div>' +
            '<div class="cmd-item-desc">' + escapeHtml(name) + '</div>';
          if (Array.isArray(e.tools_used) && e.tools_used.length) {
            html += '<div class="cmd-tools-inline">';
            for (var j = 0; j < e.tools_used.length; j++) html += '<span class="cmd-tool-tag">' + escapeHtml(String(e.tools_used[j])) + '</span>';
            html += '</div>';
          }
          html += '</div>';
        }
        html += '</div>';
      } else {
        html += emptyState('No requests recorded yet');
      }
      return html;
    },
    context: function(o) {
      var msgs = Array.isArray(o.filtered_messages) ? o.filtered_messages : [];
      var html = '<div class="cmd-stats">';
      html += statTile('Messages', msgs.length, { cls: 'accent' });
      if (o.filter) html += statTile('Filter', o.filter);
      html += '</div>';
      if (!msgs.length) return html + emptyState('No messages in context');
      html += '<div class="cmd-section-title">Context</div>';
      html += '<div class="cmd-items">';
      for (var i = 0; i < Math.min(msgs.length, 50); i++) {
        var m = msgs[i];
        var role = m.role || 'message';
        var content = String(m.content || '');
        var preview = content.length > 220 ? content.slice(0, 220) + '…' : content;
        html += '<div class="cmd-item-row stack">' +
          '<div class="cmd-item-head"><span class="cmd-badge info">' + escapeHtml(role) + '</span></div>' +
          '<div class="cmd-item-desc" style="white-space:pre-wrap">' + escapeHtml(preview) + '</div>' +
        '</div>';
      }
      if (msgs.length > 50) {
        html += '<div class="cmd-stat-sub" style="margin-top:4px">… and ' + (msgs.length - 50) + ' more</div>';
      }
      html += '</div>';
      return html;
    },
    error: function(o) {
      var html = toast(o.error || 'Command failed', true);
      if (o.context && typeof o.context === 'object' && Object.keys(o.context).length) {
        html += '<div class="cmd-section-title">Details</div>' + renderCommandTable(o.context);
      }
      return html;
    },
  };

  function renderCommandOutput(obj) {
    var cmdType = obj.command_type;
    var header = '<div class="cmd-output-header">/' + escapeHtml(cmdType) + '</div>';
    var renderer = CMD_RENDERERS[cmdType];
    if (renderer) {
      try {
        return '<div class="cmd-output">' + header + renderer(obj) + '</div>';
      } catch (e) {
        // Fall through to generic on renderer error.
      }
    }
    var rest = {};
    for (var key in obj) {
      if (key === 'command_type') continue;
      rest[key] = obj[key];
    }
    var keys = Object.keys(rest);
    var body;
    if (keys.length === 1 && Array.isArray(rest[keys[0]])) {
      var k = keys[0];
      var arr = rest[k];
      body = '<div class="cmd-output-single-list">' +
        '<div class="cmd-output-list-label">' + escapeHtml(formatLabel(k)) + ':</div>' +
        renderCommandValue(arr) +
        '</div>';
    } else {
      body = renderCommandTable(rest);
    }
    return '<div class="cmd-output">' + header + body + '</div>';
  }

  // Called once Done arrives — stores raw, mounts the steps group above the
  // bubble, appends copy btn, collapses if tall.
  function finishAgentBubble(s, bubble, rawText, toolCount, details, turnMs, thinking) {
    const wrap = bubble.closest('.msg');
    if (!wrap) return;
    wrap.dataset.raw = rawText;
    // Before the early returns below — a tool-only turn is still a searchable
    // record. A card may have been logged since the bubble was mounted.
    if (!s.replaying && !s.logSuppress) wrap.dataset.logIndex = s.log.length;
    logPush(s, { role: 'agent', text: rawText, ts: Date.now(), tools: details || [], turn_ms: turnMs || 0 });

    var cmdObj = tryParseCommandJson(rawText);
    if (cmdObj) {
      bubble.innerHTML = renderCommandOutput(cmdObj);
    }

    if (thinking) wrap.insertBefore(buildReasoning(thinking), bubble);
    if (toolCount > 0) {
      wrap.insertBefore(buildToolGroup(details, turnMs), bubble);
    }

    // Tool-only turn — the steps group is the record; no empty bubble.
    if (!rawText.trim() && bubble.childElementCount === 0) {
      bubble.style.display = 'none';
      return;
    }

    const actions = document.createElement('div');
    actions.className = 'msg-actions';
    if (!cmdObj && rawText.trim()) actions.appendChild(makeReplyBtn(wrap));
    actions.appendChild(makeCopyBtn(wrap));
    bubble.appendChild(actions);

    s.toCollapse.push(bubble);
    if (!s.replaying) requestAnimationFrame(() => collapseTall(s));
  }

  // Cut the answers mounted since the last call down to size. One in a chat that
  // is off screen has no height yet and waits until the chat is shown.
  function collapseTall(s) {
    if (s.container.parentNode !== messagesHost) return;
    const tall = s.toCollapse.filter(bubble => bubble.scrollHeight > 240);
    s.toCollapse = [];
    for (const bubble of tall) {
      bubble.classList.add('collapsed');
      const btn = document.createElement('button');
      btn.className = 'msg-show-more';
      btn.textContent = 'Show more';
      btn.addEventListener('click', () => {
        bubble.classList.remove('collapsed');
        btn.remove();
      });
      bubble.closest('.msg').appendChild(btn);
    }
  }

  // whoOverride labels a specialist bubble (appendSpecialistMsg); live main
  // agent bubbles omit it and are always labelled Octopus.
  function startAgentBubble(s, whoOverride, ts) {
    if (!s) return;
    const wrap   = document.createElement('div');
    wrap.className = 'msg agent' + (whoOverride ? ' specialist' : '');
    const label  = document.createElement('div');
    label.className = 'msg-label';
    const who = document.createElement('span');
    who.className = 'msg-who';
    who.textContent = whoOverride || 'Octopus';
    const time = document.createElement('span');
    time.className = 'msg-time';
    time.textContent = msgTime(ts);
    label.appendChild(who);
    label.appendChild(time);
    const bubble = document.createElement('div');
    bubble.className = 'msg-bubble';
    wrap.appendChild(label);
    wrap.appendChild(bubble);
    mountMsg(s, wrap);
    if (s.sid === activeSid) scrollToBottom();
    return bubble;
  }

  // Open the live agent bubble if this turn doesn't have one yet. Shared by
  // text chunks and inline images — first real output drops the thinking
  // state but keeps the feed rows alive (a tool starting mid-stream re-shows
  // them via syncFeed). Do NOT touch `s.busy` — the agent runs until Done.
  function ensureAgentBubble(s) {
    if (s.currentAgentBubble) return;
    s.currentAgentBubble = startAgentBubble(s);
    s.currentAgentRaw = '';
    s.isThinking = false;
    syncFeed(s);
  }

  window.__appendChunk = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    clearRetry(s);
    // Text never resumes after a tool call within one LLM message — a chunk
    // arriving after tools is a new message, not more of the previous one.
    if (s.toolSinceText && s.currentAgentBubble) {
      finishLiveTurn(s);
      s.activityStart = Date.now();
    }
    s.toolSinceText = false;
    ensureAgentBubble(s);
    s.currentAgentRaw += text;
    var cmdObj = tryParseCommandJson(s.currentAgentRaw);
    s.currentAgentBubble.innerHTML = cmdObj ? renderCommandOutput(cmdObj) : renderMd(s.currentAgentRaw);
    if (s.sid === activeSid) scrollToBottom();
  };

  // Injected message from the agent runtime. Text arrives as
  // "[<source label>] <body>", the label being octomind's
  // `InboxSource::display_label`. What was written to be read (a schedule's
  // prompt, `octomind send`, a webhook, a specialist's reply) is a bubble under
  // that label; tap-run labels collapse to the bare role, e.g. "doctor:blood".
  // A specialist's report, and what the runtime wrote for the model (see
  // `runtimeNotice`), is a folded card.
  function appendSpecialistMsg(s, text, ts) {
    // One record for the whole message, with the role Rust persists. The
    // inner render paths (report card, or a plain agent bubble) would
    // otherwise log nothing, or log it as `agent`.
    const wasSuppressed = s.logSuppress;
    s.logSuppress = true;
    try {
      appendSpecialistMsgInner(s, text, ts);
    } finally {
      s.logSuppress = wasSuppressed;
    }
    logPush(s, { role: 'specialist', text: text, ts: Date.now() });
  }

  function appendSpecialistMsgInner(s, text, ts) {
    let who = 'Specialist', body = text;
    const m = text.match(/^\[([^\]\n]+)\]\s*/);
    if (m) { who = m[1]; body = text.slice(m[0].length); }
    // Decided by the label alone, before the body is read as a report: a
    // job's output can start with any line.
    const notice = runtimeNotice(who, body);
    if (notice) {
      const content = document.createElement('div');
      content.className = 'msg-bubble specialist-report-body';
      const output = document.createElement('div');
      if (notice.markdown) {
        output.className = 'specialist-report-content';
        output.innerHTML = renderMd(notice.body);
      } else {
        output.className = 'specialist-report-output';
        output.textContent = notice.body || 'No output.';
      }
      content.appendChild(output);
      mountReportCard(s, notice, content, ts);
      return who;
    }
    let report = body.match(/^\[Tap-run '([^'\n]+)' \(([^)\n]+)\) (completed|cancelled|failed)\]\s*/);
    if (report) {
      body = body.slice(report[0].length);
    } else {
      report = who.match(/^Tap-run '([^'\n]+)' \(([^)\n]+)\) (completed|cancelled|failed)$/);
    }
    if (report) {
      who = report[2];
    } else if (/^tap-run \S+ \(.+\)$/.test(who)) {
      // Tap-run envelope but no handback report body: tap-runs only inject
      // completion reports, so this is a main-agent reply that old builds
      // persisted under the specialist's label. Render it as Octopus.
      const bubble = startAgentBubble(s, null, ts);
      if (!bubble) return who;
      bubble.innerHTML = renderMd(body);
      finishAgentBubble(s, bubble, body, 0, [], 0);
      if (s.sid === activeSid) scrollToBottom();
      return who;
    }
    if (report) {
      const content = document.createElement('div');
      content.className = 'msg-bubble specialist-report-body';
      if (s.tapRunPrompts.has(report[1])) {
        const input = document.createElement('details');
        input.className = 'specialist-report-input';
        const inputSummary = document.createElement('summary');
        inputSummary.textContent = 'Input';
        const inputText = document.createElement('div');
        inputText.className = 'specialist-report-input-text';
        inputText.innerHTML = escapeHtml(s.tapRunPrompts.get(report[1]));
        input.appendChild(inputSummary);
        input.appendChild(inputText);
        content.appendChild(input);
      }
      const reportBody = document.createElement('div');
      reportBody.className = 'specialist-report-content';
      reportBody.innerHTML = renderMd(body);
      content.appendChild(reportBody);
      mountReportCard(s, {
        who, label: 'report', status: report[3], failed: report[3] === 'failed', preview: firstLine(body),
      }, content, ts);
      return who;
    }
    const bubble = startAgentBubble(s, who, ts);
    if (!bubble) return who;
    bubble.innerHTML = renderMd(body);
    finishAgentBubble(s, bubble, body, 0, [], 0);
    if (s.sid === activeSid) scrollToBottom();
    return who;
  }

  // The folded one-line card of a message that is not a chat reply: who it is
  // from, what it is, its first line and the time. `content` is what unfolds.
  function mountReportCard(s, card, content, ts) {
    const wrap = document.createElement('div');
    wrap.className = 'msg agent specialist specialist-report';
    const details = document.createElement('details');
    details.className = 'specialist-report-details' + (card.failed ? ' failed' : '');
    const summary = document.createElement('summary');
    summary.className = 'specialist-report-summary';
    const title = [
      escapeHtml(card.label),
      card.status && '<span class="specialist-report-status">' + escapeHtml(card.status) + '</span>',
    ].filter(Boolean).join(' · ');
    summary.innerHTML =
      '<span class="specialist-report-chevron">' + CHEVRON_SVG + '</span>' +
      '<span class="specialist-report-who">' + escapeHtml(card.who) + '</span>' +
      (title ? '<span class="specialist-report-title">' + title + '</span>' : '') +
      (card.preview ? '<span class="specialist-report-preview">' + escapeHtml(card.preview) + '</span>' : '') +
      '<span class="specialist-report-time">' + escapeHtml(msgTime(ts)) + '</span>';
    details.appendChild(summary);
    details.appendChild(content);
    wrap.appendChild(details);
    mountMsg(s, wrap);
    if (s.sid === activeSid) scrollToBottom();
  }

  // Longest first line a card shows: one line can be a job's whole output.
  const REPORT_PREVIEW_CHARS = 200;

  function firstLine(text) {
    for (const line of text.split(/\r?\n/)) {
      if (line.trim()) return line.trim().slice(0, REPORT_PREVIEW_CHARS);
    }
    return '';
  }

  // The text inside a wrapper octomind puts around a message for the model:
  // the opening tag on its own line, the text, the closing tag. `null` when
  // `body` does not open with that tag. The closing tag may be missing:
  // `strip_harness_tags` (agent.rs) cuts a text that quotes an unclosed
  // `<system-reminder>` from there to its end.
  function unwrapEnvelope(body, tag) {
    if (!body.startsWith('<' + tag + ' ')) return null;
    const end = body.indexOf('">');
    if (end === -1) return null;
    const rest = body.slice(end + 2);
    if (rest && rest[0] !== '\n') return null;
    const close = '\n</' + tag + '>';
    return {
      open: body.slice(0, end + 2),
      inner: rest.slice(1, rest.endsWith(close) ? rest.length - close.length : rest.length),
    };
  }

  // What the runtime wrote for the model and not for the reader, told by the
  // source its label names: a background job's output or status check, a
  // monitor's batch, a skill's text, a validator's or a guardrail hook's
  // verdict. Returns what its card shows, the text without the wrapper
  // octomind sends it in; `null` for every other source.
  function runtimeNotice(source, body) {
    const from = source.match(/^(job|monitor|skill|skill-validator|validator|guardrail-hook) (.+)$/);
    if (!from) return null;
    const kind = from[1], name = from[2];
    if (kind === 'job') {
      // A result is one job's; a status check can cover several.
      const jobs = name.split(', ');
      const delivery = unwrapEnvelope(body, 'background_job');
      const output = delivery ? delivery.inner : body;
      const check = delivery && delivery.open.match(/ state="status_check" elapsed_secs="(\d+)"/);
      const failed = !!delivery && delivery.open.includes(' is_error="true"');
      let status = '';
      if (check) status = 'running · ' + fmtSeconds(check[1]);
      else if (delivery) status = failed ? 'failed' : 'finished';
      return {
        who: jobs.length > 1 ? jobs.length + ' background jobs' : 'Background job',
        label: jobs.length > 1 ? '' : name,
        status, failed, preview: firstLine(output), body: output, markdown: false,
      };
    }
    if (kind === 'monitor') {
      // Named "<id> (<what it watches>)".
      const watch = name.match(/^(\S+) \((.*)\)$/);
      return {
        who: 'Monitor', label: watch ? watch[1] : name, status: '', failed: false,
        preview: firstLine(watch ? watch[2] : body), body, markdown: false,
      };
    }
    if (kind === 'skill') {
      const skill = unwrapEnvelope(body, 'skill');
      const text = skill ? skill.inner : body;
      return { who: 'Skill', label: name, status: 'loaded', failed: false, preview: firstLine(text), body: text, markdown: true };
    }
    if (kind === 'guardrail-hook') {
      return { who: 'Guardrail hook', label: name, status: '', failed: false, preview: firstLine(body), body, markdown: false };
    }
    // A validator speaks only when the check it runs did not pass.
    const verdict = unwrapEnvelope(body, 'validation');
    const text = verdict ? verdict.inner : body;
    return { who: 'Validator', label: name, status: 'failed', failed: true, preview: firstLine(text), body: text, markdown: false };
  }

  window.__appendSpecialist = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    // The injection itself is a turn boundary. Finalize the previous bubble
    // directly instead of faking a terminal Done: __setThinking(false) also
    // drains the user queue and can race the autonomous response that follows.
    finishLiveTurn(s);
    s.isThinking = false;
    syncFeed(s);
    // The injected message keeps its specialist label, but the autonomous
    // response it triggers belongs to the main agent and must remain Octopus.
    appendSpecialistMsg(s, text);
  };

  /* SPECIALIST_JS */

  window.__appendImage = function(sid, mimeType, b64data) {
    const s = sessions.get(sid);
    if (!s) return;
    ensureAgentBubble(s);
    const img = document.createElement('img');
    img.className = 'chat-img';
    img.src = 'data:' + mimeType + ';base64,' + b64data;
    s.currentAgentBubble.appendChild(img);
    if (s.sid === activeSid) scrollToBottom();
  };

  // ── Activity feed state (per-session) ──────────────────────────────────
  function fmtElapsed(ms) {
    const s = Math.floor(ms / 1000);
    if (s < 60) return s + 's';
    return Math.floor(s / 60) + 'm ' + (s % 60) + 's';
  }

  // Final durations: sub-10s show one decimal ("0.4s"), longer ones round.
  function fmtDuration(ms) {
    if (ms < 9950) return (Math.max(ms, 100) / 1000).toFixed(1) + 's';
    return fmtElapsed(ms);
  }

  // Feed is visible while the agent hasn't produced output yet (thinking) or
  // any tool is still running — including tools started mid-stream.
  function syncFeed(s) {
    s.thinking.classList.toggle('visible', s.isThinking || s.runningTools > 0);
  }

  function clearActivity(s) {
    if (s.activityTimer) { clearInterval(s.activityTimer); s.activityTimer = null; }
    s.thinking.innerHTML = '';
    s.thinking.classList.remove('expanded');
    for (const k in s.toolRows) delete s.toolRows[k];
    s.runningTools = 0;
    s.reasoningEl = null;
    s.retryRow = null;
  }

  // Text streaming after tools splits the turn and clears the feed, so a tool
  // starting later rebuilds the header here.
  function ensureActivityHeader(s) {
    if (s.thinking.querySelector('.activity-header')) return;
    if (!s.activityStart) s.activityStart = Date.now();
    const hdr = document.createElement('div');
    hdr.className = 'activity-header';
    hdr.innerHTML = '<span class="activity-dots"><span></span><span></span><span></span></span>' +
      '<span class="activity-label">Working…</span>' +
      '<span class="activity-elapsed">' + fmtElapsed(Date.now() - s.activityStart) + '</span>' +
      '<span class="activity-steps"></span>';
    hdr.addEventListener('click', () => s.thinking.classList.toggle('expanded'));
    s.thinking.insertBefore(hdr, s.thinking.firstChild);
    if (!s.activityTimer) s.activityTimer = setInterval(() => tickActivity(s), 1000);
    syncActivitySteps(s);
  }

  function syncActivitySteps(s) {
    const el = s.thinking.querySelector('.activity-steps');
    if (!el) return;
    const fails = s.toolDetails.filter(t => t.status === 'failed').length;
    el.innerHTML = s.toolCount
      ? '<span class="tool-group-count">' + s.toolCount + (s.toolCount === 1 ? ' step' : ' steps') + '</span>' +
        (fails ? '<span class="tool-group-fail">' + fails + ' failed</span>' : '') +
        '<span class="tool-group-chevron">' + CHEVRON_SVG + '</span>'
      : '';
  }

  function toolDataObject(value) {
    if (value && typeof value === 'object' && !Array.isArray(value)) return value;
    if (typeof value !== 'string') return null;
    try {
      const parsed = JSON.parse(value);
      return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : null;
    } catch (e) {
      return null;
    }
  }

  // The run a `tap` step started: its explicit session, else the id it returned.
  function tapRunId(title, rawInput, rawOutput) {
    if (title !== 'tap') return '';
    const input = toolDataObject(rawInput);
    if (!input || input.action !== 'run') return '';
    const session = typeof input.session === 'string' ? input.session.trim() : '';
    if (session) return session;
    const output = toolDataObject(rawOutput);
    return output && typeof output.id === 'string' ? output.id.trim() : '';
  }

  function registerTapRunPrompt(s, title, rawInput, rawOutput) {
    const input = toolDataObject(rawInput);
    const runId = tapRunId(title, rawInput, rawOutput);
    if (s && runId && typeof input.prompt === 'string') s.tapRunPrompts.set(runId, input.prompt);
  }

  /* TOOL_DETAIL_JS */

  const CHEVRON_SVG = '<svg width="8" height="8" viewBox="0 0 8 8" fill="none"><path d="M2.5 1l3 3-3 3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';

  // ── Steps group — persistent, collapsed record of a turn's tool work ───
  function buildToolGroup(details, turnMs) {
    const group = document.createElement('div');
    group.className = 'tool-group';
    const fails = details.filter(t => t.status === 'failed').length;
    const header = document.createElement('div');
    header.className = 'tool-group-header';
    header.setAttribute('role', 'button');
    header.setAttribute('aria-expanded', 'false');
    header.innerHTML =
      '<span class="tool-group-chevron">' + CHEVRON_SVG + '</span>' +
      '<span class="tool-group-count">' + details.length + (details.length === 1 ? ' step' : ' steps') + '</span>' +
      (fails ? '<span class="tool-group-fail">' + fails + ' failed</span>' : '') +
      (turnMs ? '<span class="tool-group-time">' + fmtDuration(turnMs) + '</span>' : '');
    const list = document.createElement('div');
    list.className = 'tool-group-list';
    header.addEventListener('click', () => {
      const open = group.classList.toggle('expanded');
      header.setAttribute('aria-expanded', String(open));
      if (open && !list.childElementCount) {
        for (const t of details) list.appendChild(buildGroupItem(t));
      }
    });
    group.appendChild(header);
    group.appendChild(list);
    return group;
  }

  function buildGroupItem(t, live = false) {
    const failed = t.status === 'failed';
    const completed = t.status === 'completed';
    const item = document.createElement('div');
    item.className = 'tool-item';
    const row = document.createElement('div');
    row.setAttribute('role', 'button');
    row.setAttribute('aria-expanded', 'false');
    row.className = 'tool-row ' + (failed ? 'failed' : live && t.status === 'running' ? 'running' : 'done');
    row.innerHTML =
      '<span class="tool-kind ' + (KIND_ICONS[t.kind] ? t.kind : 'other') + '">' + kindIcon(t.kind) + '</span>' +
      toolServerHtml(t.kind) + '<span class="tool-title">' + escapeHtml(t.title) + '</span>' +
      // A tool still 'running' at turn end was interrupted — no duration, no mark.
      '<span class="tool-time">' + ((completed || failed) && t.duration != null ? fmtDuration(t.duration) : '—') + '</span>' +
      (failed ? '<span class="tool-fail">' + ICON_X_CIRCLE + '</span>'
              : completed ? '<span class="tool-check">' + ICON_CHECK + '</span>' : '');
    bindTapRow(row, t);
    const calls = document.createElement('div');
    calls.className = 'tool-calls';
    calls.innerHTML = renderScriptCalls(t.scriptCalls);
    const detail = document.createElement('div');
    detail.className = 'tool-detail';
    row.addEventListener('click', () => toggleToolDetail(item, detail, t));
    item.appendChild(row);
    item.appendChild(calls);
    item.appendChild(detail);
    return item;
  }

  function tickActivity(s) {
    const hdr = s.thinking.querySelector('.activity-elapsed');
    if (hdr) hdr.textContent = fmtElapsed(Date.now() - s.activityStart);
    for (const id in s.toolRows) {
      const t = s.toolRows[id];
      if (t.timerEl && !t.finished) {
        t.timerEl.textContent = fmtElapsed(Date.now() - t.startTime);
      }
    }
  }

  // `render_ui` is rendered as a full A2UI bubble inline (window.__a2uiUpdate);
  // a tool row alongside it would be redundant chrome, so we drop those.
  function isRenderUiTool(title) {
    return title === 'render_ui' || (typeof title === 'string' && title.indexOf('render_ui') === 0);
  }

  // `startedMsAgo` is only passed when Rust rebuilds a turn already in
  // progress (workspace switch-back) so the row's timer resumes, not restarts.
  window.__toolStart = function(sid, id, title, kind, rawInput, locations, startedMsAgo) {
    const s = sessions.get(sid);
    if (!s) return;
    clearRetry(s);
    registerTapRunPrompt(s, title, rawInput, null);
    s.toolSinceText = true;
    if (isRenderUiTool(title)) {
      s.suppressedToolIds = s.suppressedToolIds || new Set();
      s.suppressedToolIds.add(id);
      return;
    }
    s.toolCount++;
    const d = { id, kind, title, toolName: title, status: 'running', duration: 0, rawInput, locations, rawOutput: null };
    s.toolDetails.push(d);
    const item = document.createElement('div');
    item.className = 'tool-item';
    const row = document.createElement('div');
    row.className = 'tool-row running';
    row.setAttribute('role', 'button');
    row.setAttribute('aria-expanded', 'false');
    const icon = document.createElement('span');
    icon.className = 'tool-kind ' + (KIND_ICONS[kind] ? kind : 'other');
    icon.innerHTML = kindIcon(kind);
    const ttl = document.createElement('span');
    ttl.className = 'tool-title';
    ttl.textContent = title;
    const tm = document.createElement('span');
    tm.className = 'tool-time';
    tm.textContent = fmtElapsed(startedMsAgo || 0);
    row.appendChild(icon);
    row.appendChild(ttl);
    ttl.insertAdjacentHTML('beforebegin', toolServerHtml(kind));
    row.appendChild(tm);
    const calls = document.createElement('div');
    calls.className = 'tool-calls';
    const detail = document.createElement('div');
    detail.className = 'tool-detail';
    row.addEventListener('click', () => toggleToolDetail(item, detail, d));
    bindTapRow(row, d);
    item.appendChild(row);
    item.appendChild(calls);
    item.appendChild(detail);
    s.thinking.appendChild(item);
    ensureActivityHeader(s);
    s.toolRows[id] = { el: row, item, calls, detail, startTime: Date.now() - (startedMsAgo || 0), timerEl: tm, finished: false, idx: s.toolDetails.length - 1 };
    s.runningTools++;
    syncActivitySteps(s);
    syncFeed(s);
    if (sid === activeSid) scrollToBottom();
  };

  // `scriptCalls` is every call a `code` script has made so far, sent again
  // each time one starts or ends; absent on any other update, which leaves the
  // rows as they are.
  window.__toolUpdate = function(sid, id, title, status, rawOutput, scriptCalls) {
    const s = sessions.get(sid);
    if (!s) return;
    if (s.suppressedToolIds && s.suppressedToolIds.has(id)) return;
    const t = s.toolRows[id];
    if (!t) return;
    const d = s.toolDetails[t.idx];
    if (title) {
      t.el.querySelector('.tool-title').textContent = title;
      d.title = title;
    }
    if (rawOutput !== undefined && rawOutput !== null) {
      d.rawOutput = rawOutput;
    }
    if (Array.isArray(scriptCalls)) {
      d.scriptCalls = scriptCalls;
      t.calls.innerHTML = renderScriptCalls(scriptCalls);
      if (sid === activeSid) scrollToBottom();
    }
    registerTapRunPrompt(s, d.toolName, d.rawInput, d.rawOutput);
    bindTapRow(t.el, d);
    if ((status === 'completed' || status === 'failed') && !t.finished) {
      t.finished = true;
      s.runningTools = Math.max(0, s.runningTools - 1);
      t.el.classList.remove('running');
      d.status = status;
      d.duration = Date.now() - t.startTime;
      t.timerEl.textContent = fmtDuration(d.duration);
      const mark = document.createElement('span');
      if (status === 'completed') {
        t.el.classList.add('done');
        mark.className = 'tool-check';
        mark.innerHTML = ICON_CHECK;
      } else {
        t.el.classList.add('failed');
        mark.className = 'tool-fail';
        mark.innerHTML = ICON_X_CIRCLE;
      }
      t.el.appendChild(mark);
      syncActivitySteps(s);
      syncFeed(s);
    }
    // Inline detail open on a live row — refresh so output lands as it arrives.
    if (t.item.classList.contains('expanded')) {
      fillToolDetail(t.detail, d);
    }
  };

  // `kind` carries the MCP server name; real kinds (read, edit, …) are icons, not labels.
  function toolServerHtml(kind) {
    return kind && !KIND_ICONS[kind] ? '<span class="tool-server">' + escapeHtml(kind) + '</span>' : '';
  }

  // Retry notice: one row in the live feed, replaced by the next retry and
  // dropped as soon as the turn moves on (chunk, tool start, turn end).
  function clearRetry(s) {
    if (!s.retryRow) return;
    s.retryRow.remove();
    s.retryRow = null;
  }
  window.__showRetry = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    if (!s.retryRow) {
      s.retryRow = document.createElement('div');
      s.retryRow.className = 'tool-row retry-row';
      s.retryRow.innerHTML = '<span class="tool-kind retry">!</span><span class="tool-title"></span>';
      s.thinking.appendChild(s.retryRow);
    }
    const title = s.retryRow.querySelector('.tool-title');
    title.textContent = text;
    title.title = text;
    if (sid === activeSid) scrollToBottom();
  };

  // Reasoning: a collapsed disclosure in the specialist-report look. Live it
  // sits in the activity feed and grows; on turn end a copy lands above the
  // turn's bubble (finishAgentBubble).
  function fillReasoning(el, text) {
    el.querySelector('.specialist-report-preview').textContent = text.trim().split('\n')[0];
    el.querySelector('.reasoning-body').textContent = text;
  }
  function buildReasoning(text) {
    const el = document.createElement('details');
    el.className = 'specialist-report specialist-report-details';
    el.innerHTML =
      '<summary class="specialist-report-summary">' +
        '<span class="specialist-report-chevron">' + CHEVRON_SVG + '</span>' +
        '<span class="specialist-report-who">Reasoning</span>' +
        '<span class="specialist-report-preview"></span>' +
      '</summary><div class="reasoning-body"></div>';
    fillReasoning(el, text);
    return el;
  }
  window.__appendThinking = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    if (s.reasoning) s.reasoning += '\n\n';
    s.reasoning += text;
    if (s.reasoningEl) {
      fillReasoning(s.reasoningEl, s.reasoning);
    } else {
      s.reasoningEl = buildReasoning(s.reasoning);
      s.thinking.appendChild(s.reasoningEl);
    }
    if (sid === activeSid) scrollToBottom();
  };

  // Turn usage footer: `u` holds the TURN's figures (session_cost/session_tokens
  // are this turn's cost/tokens). Shared by the live path and replay.
  function appendTurnFooter(wrap, u, turnMs) {
    const parts = [];
    if (u.input_tokens > 0) parts.push(fmtTokens(u.input_tokens) + ' in');
    if (u.output_tokens > 0) parts.push(fmtTokens(u.output_tokens) + ' out');
    if (u.cache_read_tokens > 0) parts.push(fmtTokens(u.cache_read_tokens) + ' cached');
    if (u.reasoning_tokens > 0) parts.push(fmtTokens(u.reasoning_tokens) + ' reasoning');
    if (u.session_cost > 0) parts.push(fmtCost(u.session_cost));
    if (turnMs > 0) parts.push(fmtDuration(turnMs));
    const old = wrap.querySelector(':scope > .turn-usage');
    if (old) old.remove();
    if (!parts.length) return;
    const el = document.createElement('div');
    el.className = 'turn-usage';
    el.textContent = parts.join(' · ');
    wrap.appendChild(el);
  }
  window.__setTurnUsage = function(sid, json, turnMs, attachNow) {
    const s = sessions.get(sid);
    const u = parseJsonArg(json, null);
    if (!s || !u) return;
    // The cost frame can land before the turn's bubble is finalized; hold it
    // for finishLiveTurn, which knows which bubble is the turn's.
    if (!attachNow && (s.isThinking || s.currentAgentBubble || s.toolCount || s.reasoning)) {
      s.turnUsage = { u, turnMs };
      return;
    }
    const wraps = s.container.querySelectorAll('.msg.agent:not(.specialist)');
    if (wraps.length) appendTurnFooter(wraps[wraps.length - 1], u, turnMs);
    if (sid === activeSid) scrollToBottom();
  };

  // Finalize and reset one live response without changing queue/busy state.
  // Injections use this as a causal boundary; terminal prompt events use the
  // same path before they release the queue.
  function finishLiveTurn(s) {
    const savedToolCount = s.toolCount;
    const savedToolDetails = [...s.toolDetails];
    const savedReasoning = s.reasoning;
    const savedUsage = s.turnUsage;
    const turnMs = s.activityStart ? Date.now() - s.activityStart : 0;
    clearActivity(s);
    // Synthesize a bubble for tool-only / reasoning-only turns — finishAgentBubble
    // keeps the steps group and reasoning as the record and hides the empty bubble.
    if (!s.currentAgentBubble && (savedToolCount > 0 || savedReasoning)) {
      s.currentAgentBubble = startAgentBubble(s);
      s.currentAgentRaw = '';
    }
    if (s.currentAgentBubble) {
      finishAgentBubble(s, s.currentAgentBubble, s.currentAgentRaw, savedToolCount, savedToolDetails, turnMs, savedReasoning);
      if (savedUsage) appendTurnFooter(s.currentAgentBubble.closest('.msg'), savedUsage.u, savedUsage.turnMs);
    }
    s.currentAgentBubble = null;
    s.currentAgentRaw = '';
    s.toolCount = 0;
    s.toolDetails = [];
    s.reasoning = '';
    s.turnUsage = null;
    s.activityStart = 0;
  }

  // `elapsedMs` is only passed when Rust rebuilds a turn already in progress
  // (workspace switch-back): the timer resumes from the real start instead
  // of 0s, and `busy` is restored since no dispatch path set it.
  window.__setThinking = function(sid, on, elapsedMs) {
    const s = sessions.get(sid);
    if (!s) return;
    s.isThinking = on;
    if (sid === activeSid) {
      sendBtn.classList.toggle('stop-mode', on);
      sendBtn.title = on ? 'Stop' : 'Send (Return)';
    }
    if (on) {
      // A real prompt is also the terminal boundary for an autonomous inbox
      // response. Finalize its bubble before resetting live-turn state; the
      // old behavior dropped the reference and left it without copy/steps.
      finishLiveTurn(s);
      if (elapsedMs !== undefined) s.busy = true;
      s.activityStart = Date.now() - (elapsedMs || 0);
      ensureActivityHeader(s);
      syncFeed(s);
      if (sid === activeSid) scrollToBottom();
    } else {
      // Terminal event for this prompt (Done/Cancelled/Error path via main.rs).
      // Clear the busy flag so queued messages can drain and new prompts go
      // straight to dispatch instead of being queued.
      s.busy = false;
      finishLiveTurn(s);
      syncFeed(s);
      const merge = s.mergeQueueOnStop;
      s.mergeQueueOnStop = false;
      setTimeout(() => drainQueueForSession(s, merge), 80);
      // A2UI: a click optimistically locks its card into "Processing…" and
      // waits for the agent's next envelope to lift it. Turn end (Done /
      // Cancelled / Error) means no envelope is coming — unlock the cards.
      // Clearing pollFileId only drops the hint about which envelope to
      // complete; a later click still reaches Rust, which decides whether a
      // render_ui call is waiting.
      for (const block of a2uiBlocks.values()) {
        if (block.sid !== sid) continue;
        block.pollFileId = null;
        if (block.resolved) {
          block.resolved = false;
          a2uiRerender(block);
        }
      }
    }
  };

  window.__appendError = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    window.__setThinking(sid, false);
    appendMessage(s, 'error', text);
  };

  // A user turn Rust synthesized — an A2UI click that had no `render_ui` call
  // waiting on it, so the choice reaches the agent as a prompt. Typed prompts
  // render their own bubble in dispatchPromptForSession; this is the only path
  // where Rust owns it. The click handler already set busy/thinking.
  window.__appendUserMsg = function(sid, text) {
    const s = sessions.get(sid);
    if (!s) return;
    appendMessage(s, 'user', text);
  };

  // Replay persisted messages on cold-start. Rust calls this once per session
  // on sidebar bootstrap with the full message log restored from disk.
  // Entries: { role: 'user'|'agent'|'specialist'|'error'|'ui', text: string, ts?: number,
  //            a2ui?: <envelope-body>, tools?: [tool records], turn_ms?: number,
  //            usage?: <turn usage>, thinking?: string, images?: [file names] }.
  // Agent turns rebuild their steps group from `tools`; user prompts show
  // their pasted images again from `images`.
  // Render one persisted record into `s.container`. Shared by first paint and
  // by scroll-up back-fill, so both produce identical DOM.
  function renderLogRecord(s, m) {
    const role = m && m.role;
    const text = (m && typeof m.text === 'string') ? m.text : '';
    if (role === 'user' || role === 'error') {
      const bubble = appendMessage(s, role, text, m.ts);
      for (const name of m.images || []) {
        const img = document.createElement('img');
        img.className = 'chat-img';
        img.src = 'octoweb-img://chat/' + name;
        bubble.appendChild(img);
      }
    } else if (role === 'specialist') {
      appendSpecialistMsg(s, text, m.ts);
    } else if (role === 'agent') {
      const bubble = startAgentBubble(s, null, m.ts);
      if (!bubble) return;
      const cmdObj = tryParseCommandJson(text);
      bubble.innerHTML = cmdObj ? renderCommandOutput(cmdObj) : renderMd(text);
      // Persisted snake_case tool records → live detail shape.
      const tools = Array.isArray(m.tools) ? m.tools.map(restoredTool) : [];
      for (const t of tools) registerTapRunPrompt(s, t.title, t.rawInput, t.rawOutput);
      finishAgentBubble(s, bubble, text, tools.length, tools, m.turn_ms || 0, m.thinking);
      if (m.usage) appendTurnFooter(bubble.closest('.msg'), m.usage, m.turn_ms || 0);
    } else if (role === 'ui' && m && m.a2ui) {
      // Rebuild the A2UI bubble from the persisted envelope body. Replays are
      // ghosts (nothing is blocked on them) and anchor on the persisted
      // creation ts so the bubble keeps its original chronological spot and
      // time label rather than showing "now".
      window.__a2uiUpdate(s.sid, text, m.a2ui, false, typeof m.ts === 'number' ? m.ts : 0);
    }
  }

  // Drop a session's A2UI block state. The maps are keyed by fileId, not by
  // session, so a session that is unmounted and mounted again (workspace
  // switch) would otherwise replay its surfaces into the old, detached
  // container and never show them.
  function forgetA2uiBlocks(sid) {
    for (const entry of Array.from(a2uiBlocks)) {
      const fid = entry[0], b = entry[1];
      if (b.sid !== sid) continue;
      a2uiBlocks.delete(fid);
      a2uiBubbleByFile.delete(fid);
      if (b.surfaceId != null) a2uiSurfaceIndex.delete(a2uiSurfaceKey(sid, b.surfaceId));
    }
    renderWaiting();
  }

  // Tear a session's rendered history back down to empty. `__addSession` is a
  // no-op for a session that already exists, so a second replay (sidebar
  // reload, re-entering a workspace) would otherwise stack a duplicate copy
  // of the whole conversation on top of the first.
  function resetSessionDom(s) {
    forgetA2uiBlocks(s.sid);
    while (s.container.firstChild) s.container.removeChild(s.container.firstChild);
    s.container.append(s.thinking, s.oauthArea);
    s.moreRow = null;
    s.currentAgentBubble = null;
    s.currentAgentRaw = '';
  }

  window.__replayMessages = function(sid, msgs) {
    const s = sessions.get(sid);
    if (!s || !Array.isArray(msgs) || msgs.length === 0) return;
    if (firstMessageNode(s)) resetSessionDom(s);
    s.log = msgs.slice();
    // Nothing mounted yet, so the window starts empty at the end and
    // mountRange back-fills the tail.
    s.renderedFrom = s.log.length;
    mountRange(s, Math.min(s.log.length - HISTORY_WINDOW, a2uiOldestWaiting(s)));
    if (sid === activeSid) { updateWelcome(); scrollToBottom(); }
  };

  function isMessagesAtBottom() {
    return messagesHost.scrollHeight - messagesHost.scrollTop - messagesHost.clientHeight <= 24;
  }

  function finishProgrammaticMessagesScroll() {
    programmaticMessagesScroll = false;
    if (programmaticMessagesScrollTimer) clearTimeout(programmaticMessagesScrollTimer);
    programmaticMessagesScrollTimer = null;
  }

  function beginProgrammaticMessagesScroll() {
    programmaticMessagesScroll = true;
    if (programmaticMessagesScrollTimer) clearTimeout(programmaticMessagesScrollTimer);
    // `scrollend` is not available in every WKWebView version. Keep the flag
    // through the smooth animation and clear it shortly after its last event.
    programmaticMessagesScrollTimer = setTimeout(finishProgrammaticMessagesScroll, 180);
  }

  function noteProgrammaticMessagesScrollEvent() {
    if (!programmaticMessagesScroll) return;
    if (programmaticMessagesScrollTimer) clearTimeout(programmaticMessagesScrollTimer);
    programmaticMessagesScrollTimer = setTimeout(finishProgrammaticMessagesScroll, 180);
  }

  function noteUserMessagesScroll() {
    finishProgrammaticMessagesScroll();
  }

  messagesHost.addEventListener('wheel', noteUserMessagesScroll, { passive: true });
  messagesHost.addEventListener('touchstart', noteUserMessagesScroll, { passive: true });
  messagesHost.addEventListener('touchmove', noteUserMessagesScroll, { passive: true });
  messagesHost.addEventListener('pointerdown', noteUserMessagesScroll, { passive: true });
  document.addEventListener('keydown', e => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const target = e.target;
    if (target && ((target.matches && target.matches('input, textarea, select')) || target.isContentEditable)) return;
    if (['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '].indexOf(e.key) >= 0) noteUserMessagesScroll();
  }, true);
  messagesHost.addEventListener('scrollend', finishProgrammaticMessagesScroll, { passive: true });

  function restoreSessionScroll(s) {
    const prevBehavior = messagesHost.style.scrollBehavior;
    messagesHost.style.scrollBehavior = 'auto';
    beginProgrammaticMessagesScroll();
    messagesHost.scrollTop = s.atBottom ? messagesHost.scrollHeight : s.scrollTop;
    s.scrollTop = messagesHost.scrollTop;
    messagesHost.style.scrollBehavior = prevBehavior;
  }

  function scrollToBottom(force) {
    // Back-filling older history mounts messages above the viewport; jumping
    // to the bottom would throw the user out of what they scrolled up to read.
    if (active && active.replaying) return;
    // DOM growth changes scrollHeight before this helper runs. `atBottom`
    // records where the reader was before that growth, so streaming output
    // follows only when they were already within 24px of the bottom.
    if (!force && active && !active.atBottom) return;
    beginProgrammaticMessagesScroll();
    messagesHost.scrollTop = messagesHost.scrollHeight;
    if (active) {
      active.scrollTop = messagesHost.scrollTop;
      active.atBottom = true;
    }
  }

  // ⌃D / ⌃U / ⌃T / ⌃B from the native shell while the assistant has key.
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  window.__scrollMessages = function(where) {
    const behavior = reducedMotion.matches ? 'instant' : 'smooth';
    // Ctrl+D / Ctrl+U are the user scrolling by hand, so they deliberately skip
    // beginProgrammaticMessagesScroll(): the scroll listener below must see
    // them and update atBottom / back-fill history exactly as a wheel would.
    if (where === 'down' || where === 'up') {
      // A wheel clears programmaticMessagesScroll via noteUserMessagesScroll;
      // this path never reaches that listener (Rust consumes the chord and
      // calls straight in), so without it the flag stays latched, atBottom is
      // never recomputed, and the next streamed chunk yanks the view back down.
      noteUserMessagesScroll();
      if (where === 'up' && active) active.atBottom = false;
      const delta = (where === 'down' ? 1 : -1) * messagesHost.clientHeight;
      messagesHost.scrollBy({ top: delta, behavior });
      return;
    }
    const top = where === 'top';
    beginProgrammaticMessagesScroll();
    messagesHost.scrollTo({ top: top ? 0 : messagesHost.scrollHeight, behavior });
    if (active) active.atBottom = !top;
  };

  // Scrolling to the top back-fills the next chunk of history.
  messagesHost.addEventListener('scroll', () => {
    if (!active) return;
    active.scrollTop = messagesHost.scrollTop;
    if (programmaticMessagesScroll) noteProgrammaticMessagesScrollEvent();
    else active.atBottom = isMessagesAtBottom();
    if (active.renderedFrom <= 0) return;
    if (messagesHost.scrollTop > 240) return;
    loadOlder(active);
  }, { passive: true });

  // ── Chat search (⌘F) ──────────────────────────────────────────────────
  // Runs over each session's `log`, not the DOM, so it finds messages the
  // window hasn't mounted. Jumping to a hit back-fills far enough to show it.
  const chatSearchEl = document.getElementById('chat-search');
  const csInput   = document.getElementById('cs-input');
  const csCount   = document.getElementById('cs-count');
  const csResults = document.getElementById('cs-results');
  const CS_MAX_HITS = 100;
  let csOpen = false;
  let csHits = [];
  let csIdx = -1;
  let csTimer = null;

  const CS_ROLE_LABEL = {
    user: 'You', agent: 'Octopus', error: 'Error', specialist: 'Specialist', ui: 'Surface',
  };

  // What a record contributes to the index. A2UI records carry their content
  // in components rather than `text` (which is just the call id).
  function logRecordText(m) {
    if (!m) return '';
    if (m.role === 'ui') {
      const out = [];
      const envelopes = (m.a2ui && Array.isArray(m.a2ui.messages)) ? m.a2ui.messages : [];
      for (const env of envelopes) {
        const body = env && (env.updateComponents || env.createSurface);
        const comps = body && body.components;
        if (!Array.isArray(comps)) continue;
        for (const c of comps) {
          for (const k of ['text', 'label', 'placeholder', 'description']) {
            if (c && typeof c[k] === 'string') out.push(c[k]);
          }
        }
      }
      return out.join(' ');
    }
    return typeof m.text === 'string' ? m.text : '';
  }

  function runChatSearch() {
    const q = csInput.value.trim();
    csHits = [];
    csIdx = -1;
    csResults.innerHTML = '';
    if (q.length < 2) {
      csCount.textContent = '';
      return;
    }
    const needle = q.toLowerCase();
    // Current chat first — that's what ⌘F usually means — then the others in
    // tab order.
    const order = [];
    if (active) order.push(active);
    for (const s of sessions.values()) if (s !== active) order.push(s);
    outer:
    for (const s of order) {
      for (let i = 0; i < s.log.length; i++) {
        const text = logRecordText(s.log[i]);
        if (!text) continue;
        const at = text.toLowerCase().indexOf(needle);
        if (at < 0) continue;
        csHits.push({
          sid: s.sid, index: i, role: s.log[i].role, title: s.title,
          text: text, at: at, len: q.length,
        });
        if (csHits.length >= CS_MAX_HITS) break outer;
      }
    }
    renderChatHits();
  }

  function renderChatHits() {
    csResults.innerHTML = '';
    updateCsCount();
    if (!csHits.length) {
      if (csInput.value.trim().length >= 2) {
        const empty = document.createElement('div');
        empty.id = 'cs-empty';
        empty.textContent = 'No matches';
        csResults.appendChild(empty);
      }
      return;
    }
    csHits.forEach((h, i) => {
      const row = document.createElement('div');
      row.className = 'cs-hit';
      row.setAttribute('role', 'option');
      const meta = document.createElement('div');
      meta.className = 'cs-hit-meta';
      const chat = document.createElement('span');
      chat.className = 'cs-hit-chat';
      chat.textContent = h.title;
      const who = document.createElement('span');
      who.textContent = CS_ROLE_LABEL[h.role] || h.role || '';
      meta.appendChild(chat);
      meta.appendChild(who);
      row.appendChild(meta);
      row.appendChild(hitSnippet(h));
      row.addEventListener('mousedown', (e) => { e.preventDefault(); jumpToHit(i); });
      csResults.appendChild(row);
    });
  }

  // Text nodes around a <mark>, never innerHTML — the haystack is user and
  // agent content.
  function hitSnippet(h) {
    const el = document.createElement('div');
    el.className = 'cs-hit-snippet';
    const start = Math.max(0, h.at - 48);
    const stop = Math.min(h.text.length, h.at + h.len + 90);
    el.appendChild(document.createTextNode((start > 0 ? '…' : '') + h.text.slice(start, h.at)));
    const mk = document.createElement('mark');
    mk.textContent = h.text.slice(h.at, h.at + h.len);
    el.appendChild(mk);
    el.appendChild(document.createTextNode(h.text.slice(h.at + h.len, stop) + (stop < h.text.length ? '…' : '')));
    return el;
  }

  function updateCsCount() {
    if (!csHits.length) {
      csCount.textContent = csInput.value.trim().length >= 2 ? '0' : '';
      return;
    }
    csCount.textContent = (csIdx >= 0 ? (csIdx + 1) + '/' : '') + csHits.length;
  }

  // The row the arrows are on, for the eye and for VoiceOver: the search field
  // keeps the focus.
  function markActive(field, rows, at) {
    rows.forEach((r, i) => {
      r.id = field.id + '-hit-' + i;
      r.classList.toggle('active', i === at);
      r.setAttribute('aria-selected', String(i === at));
    });
    if (rows[at]) field.setAttribute('aria-activedescendant', rows[at].id);
    else field.removeAttribute('aria-activedescendant');
  }

  function updateCsActive() {
    const rows = csResults.querySelectorAll('.cs-hit');
    markActive(csInput, rows, csIdx);
    if (rows[csIdx]) rows[csIdx].scrollIntoView({ block: 'nearest' });
    updateCsCount();
  }

  function jumpToHit(i) {
    if (!csHits.length) return;
    csIdx = ((i % csHits.length) + csHits.length) % csHits.length;
    const h = csHits[csIdx];
    updateCsActive();
    if (h.sid !== activeSid) {
      // Swap locally so the scroll below has a mounted container, and tell
      // Rust so its own idea of the active session follows. Its echoed
      // __switchSession is then a no-op.
      switchTo(h.sid);
      window.ipc.postMessage(JSON.stringify({ type: 'acp_session_switch', session_id: h.sid }));
    }
    const s = sessions.get(h.sid);
    if (!s) return;
    ensureMounted(s, h.index);
    scrollToLogIndex(s, h.index);
  }

  function scrollToLogIndex(s, index) {
    let target = null;
    for (const n of s.container.querySelectorAll('[data-log-index]')) {
      if (Number(n.dataset.logIndex) >= index) { target = n; break; }
    }
    if (!target) return;
    beginProgrammaticMessagesScroll();
    target.scrollIntoView({ block: 'center' });
    target.classList.remove('chat-hit');
    void target.offsetWidth; // restart the flash animation on a repeat jump
    target.classList.add('chat-hit');
    setTimeout(() => target.classList.remove('chat-hit'), 1800);
  }

  // ⌘F toggles, matching the page find bar. Pressing it while the field is
  // open but unfocused re-focuses instead of closing.
  window.__openChatSearch = function() {
    if (csOpen && document.activeElement === csInput) { closeChatSearch(); return; }
    chatSearchEl.classList.remove('hidden');
    csOpen = true;
    csInput.focus();
    csInput.select();
    if (csInput.value.trim()) runChatSearch();
  };

  function closeChatSearch() {
    chatSearchEl.classList.add('hidden');
    csOpen = false;
    csHits = [];
    csIdx = -1;
    csResults.innerHTML = '';
    csCount.textContent = '';
    input.focus();
  }

  csInput.addEventListener('input', () => {
    clearTimeout(csTimer);
    csTimer = setTimeout(runChatSearch, 120);
  });
  csInput.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); closeChatSearch(); return; }
    if (e.key === 'Enter')  { e.preventDefault(); jumpToHit(csIdx + (e.shiftKey ? -1 : 1)); return; }
    if (e.key === 'ArrowDown') { e.preventDefault(); jumpToHit(csIdx + 1); return; }
    if (e.key === 'ArrowUp')   { e.preventDefault(); jumpToHit(csIdx - 1); return; }
  });
  document.getElementById('cs-next').addEventListener('click', () => jumpToHit(csIdx + 1));
  document.getElementById('cs-prev').addEventListener('click', () => jumpToHit(csIdx - 1));
  document.getElementById('cs-close').addEventListener('click', closeChatSearch);

  // ── Past sessions (closed chats of this workspace) ─────────────────────
  // Same panel shape as chat search. Rust pushes the list newest-first;
  // picking a row asks Rust to reopen it.
  const pastEl      = document.getElementById('past-sessions');
  const psInput     = document.getElementById('ps-input');
  const psResults   = document.getElementById('ps-results');
  const sessionsBtn = document.getElementById('sessions-btn');
  let psList = [];
  let psShown = [];
  let psIdx = -1;

  window.__setClosedSessions = function(json) {
    psList = parseJsonArg(json, []);
    sessionsBtn.classList.toggle('hidden', psList.length === 0);
    if (pastEl.classList.contains('hidden')) return;
    if (psList.length) renderPastSessions(); else closePastSessions();
  };

  function renderPastSessions() {
    const q = psInput.value.trim().toLowerCase();
    psShown = psList.filter(c => ((c.title || '') + ' ' + (c.tag || '')).toLowerCase().includes(q));
    psResults.innerHTML = '';
    if (!psShown.length) {
      const empty = document.createElement('div');
      empty.id = 'ps-empty';
      empty.textContent = 'No matches';
      psResults.appendChild(empty);
    }
    for (const c of psShown) {
      const row = document.createElement('div');
      row.className = 'cs-hit';
      row.setAttribute('role', 'option');
      const title = document.createElement('div');
      title.className = 'cs-hit-snippet';
      title.textContent = c.title || c.tag || '';
      const meta = document.createElement('div');
      meta.className = 'cs-hit-meta';
      meta.textContent = [
        c.tag,
        c.closed_at ? fmtAgo(Math.max(0, Date.now() - c.closed_at) / 1000) : '',
        (c.messages || 0) + ' msgs',
        c.cost != null ? fmtCost(c.cost) : '',
      ].filter(Boolean).join(' · ');
      row.appendChild(title);
      row.appendChild(meta);
      row.addEventListener('mousedown', (e) => { e.preventDefault(); pickPastSession(c); });
      psResults.appendChild(row);
    }
    setPastActive(0);
  }

  function setPastActive(i) {
    const n = psShown.length;
    psIdx = n ? ((i % n) + n) % n : -1;
    const rows = psResults.querySelectorAll('.cs-hit');
    markActive(psInput, rows, psIdx);
    if (rows[psIdx]) rows[psIdx].scrollIntoView({ block: 'nearest' });
  }

  function pickPastSession(c) {
    window.ipc.postMessage(JSON.stringify({ type: 'acp_session_reopen_at', index: c.index, closed_at: c.closed_at }));
    closePastSessions();
  }

  function openPastSessions() {
    pastEl.classList.remove('hidden');
    psInput.value = '';
    renderPastSessions();
    psInput.focus();
  }

  function closePastSessions() {
    pastEl.classList.add('hidden');
    input.focus();
  }

  sessionsBtn.addEventListener('click', () => {
    if (pastEl.classList.contains('hidden')) openPastSessions(); else closePastSessions();
  });
  psInput.addEventListener('input', renderPastSessions);
  psInput.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); closePastSessions(); return; }
    if (e.key === 'Enter') { e.preventDefault(); if (psShown[psIdx]) pickPastSession(psShown[psIdx]); return; }
    if (e.key === 'ArrowDown') { e.preventDefault(); setPastActive(psIdx + 1); return; }
    if (e.key === 'ArrowUp')   { e.preventDefault(); setPastActive(psIdx - 1); return; }
  });
  document.getElementById('ps-close').addEventListener('click', closePastSessions);

  // ── Queue (per-session, max 2 pending) ─────────────────────────────────
  function renderQueue() {
    if (!active) { queueList.innerHTML = ''; return; }
    const s = active;
    queueList.innerHTML = '';
    s.msgQueue.forEach((entry, i) => {
      const item = document.createElement('div');
      item.className = 'queue-item';
      const lbl = document.createElement('span');
      lbl.className = 'queue-item-label';
      lbl.textContent = '#' + (i + 1);
      const txt = document.createElement('span');
      txt.className = 'queue-item-text';
      txt.textContent = entry.text + (entry.images.length ? ' [' + entry.images.length + ' img]' : '');
      const rm = document.createElement('button');
      rm.className = 'queue-remove';
      rm.title = 'Remove';
      rm.setAttribute('aria-label', 'Remove queued message');
      rm.innerHTML = '<svg width="8" height="8" viewBox="0 0 8 8" fill="none"><path d="M1 1L7 7M7 1L1 7" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>';
      rm.addEventListener('click', () => {
        s.msgQueue.splice(i, 1);
        if (active === s) {
          renderQueue();
          updateInputLock();
        }
      });
      item.appendChild(lbl);
      item.appendChild(txt);
      item.appendChild(rm);
      queueList.appendChild(item);
    });
  }

  function updateInputLock() {
    const lock = active && active.msgQueue.length >= MAX_QUEUE;
    inputRow.classList.toggle('locked', lock);
    const wasLocked = input.disabled;
    input.disabled = lock;
    // Disabling the input dropped its focus: hand it back unless something else took it.
    if (wasLocked && !lock && document.activeElement === document.body) input.focus();
  }

  // Sends the head of the queue, or with `merge` (the turn was stopped) the
  // whole queue as one message. A slash command runs only as a message of its
  // own, so a queue holding one still goes out one by one.
  function drainQueueForSession(s, merge) {
    if (!s || s.busy || s.submitting || s.drainingQueue || s.msgQueue.length === 0) return;
    s.drainingQueue = true;
    try {
      // Re-check inside the serialized section: a send or A2UI action may have
      // claimed the session after the delayed drain was scheduled.
      if (s.busy || s.submitting || s.msgQueue.length === 0) return;
      const whole = merge && !s.msgQueue.some(entry => entry.text.startsWith('/'));
      const taken = s.msgQueue.splice(0, whole ? s.msgQueue.length : 1);
      const next = {
        text: taken.map(entry => entry.text).filter(Boolean).join('\n\n'),
        images: taken.flatMap(entry => entry.images),
        docs: taken.flatMap(entry => entry.docs),
      };
      if (active === s) {
        renderQueue();
        updateInputLock();
      }
      if (!dispatchPromptForSession(s, next.text, next.images, next.docs)) {
        s.msgQueue.unshift(...taken);
        if (active === s) {
          renderQueue();
          updateInputLock();
        }
      }
    } finally {
      s.drainingQueue = false;
    }
  }

  function dispatchPromptForSession(s, text, images, docs) {
    if (!s || s.busy) return false;
    // Claim the session before touching the DOM or calling any helper. Every
    // dispatch path observes this synchronously, so only one prompt can leave
    // a session at a time.
    s.busy = true;
    const displayText = text.replace(/<doc filename="[^"]*">[\s\S]*?<\/doc>\s*/g, '').trim();
    const bubble = appendMessage(s, 'user', displayText || '(document attached)');
    if (docs && docs.length) {
      for (const doc of docs) {
        const chip = document.createElement('div');
        chip.className = 'doc-chip';
        chip.style.marginTop = '4px';
        chip.innerHTML = '<svg width="10" height="10" viewBox="0 0 16 16" fill="none"><path d="M4 1.5h5.5L13 5v9a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 3 14V3A1.5 1.5 0 0 1 4.5 1.5z" stroke="currentColor" stroke-width="1.3"/></svg>';
        const span = document.createElement('span');
        span.textContent = doc.name;
        chip.appendChild(span);
        bubble.appendChild(chip);
      }
    }
    if (images && images.length) {
      for (const img of images) {
        const el = document.createElement('img');
        el.className = 'chat-img';
        el.src = 'data:' + img.mimeType + ';base64,' + img.data;
        bubble.appendChild(el);
      }
    }
    window.__setThinking(s.sid, true);
    window.ipc.postMessage(JSON.stringify({ type: 'acp_prompt', session_id: s.sid, text, images: images || [] }));
    return true;
  }

  // ── Image attachments ──────────────────────────────────────────────────
  let docLibsLoaded = false;
  let imagePickerSid = null;
  let docPickerSid = null;

  function draftFor(sid) { return sessions.get(sid)?.draft || parkedDrafts.get(sid); }

  function saveFiles(d) {
    editDraft(d, 'files', {images: d.images, docs: d.docs});
    if (active?.draft === d) { renderImagePreview(); updateSendBtn(); }
  }
  // FileReader is asynchronous: keep the draft identity, not the current
  // session DOM (which a workspace switch destroys and builds again).
  function addFile(file, d, image) {
    if (!d || !file || (image && !file.type.startsWith('image/'))) return;
    const reader = new FileReader();
    d.reading++;
    reader.onloadend = () => {
      d.reading--;
      if (!reader.result || draftFor(d.sid) !== d) return;
      const entry = { data: reader.result.split(',')[1], mimeType: file.type };
      if (image) d.images.push(entry);
      else d.docs.push({...entry, name: file.name});
      saveFiles(d);
    };
    reader.readAsDataURL(file);
  }

  function renderImagePreview() {
    imagePreview.innerHTML = '';
    if (!active) {
      imagePreview.classList.remove('visible');
      return;
    }
    const s = active;
    const pendingImages = s.draft.images;
    const pendingDocs = s.draft.docs;
    if (!pendingImages.length && !pendingDocs.length) {
      imagePreview.classList.remove('visible');
      return;
    }
    imagePreview.classList.add('visible');
    pendingImages.forEach((img, i) => {
      const thumb = document.createElement('div');
      thumb.className = 'img-thumb';
      const el = document.createElement('img');
      el.src = 'data:' + img.mimeType + ';base64,' + img.data;
      thumb.appendChild(el);
      const rm = document.createElement('button');
      rm.type = 'button';
      rm.className = 'rm';
      rm.setAttribute('aria-label', 'Remove image attachment');
      rm.textContent = '×';
      rm.onclick = () => {
        s.draft.images.splice(i, 1);
        saveFiles(s.draft);
      };
      thumb.appendChild(rm);
      imagePreview.appendChild(thumb);
    });
    // Append doc chips
    for (let i = 0; i < pendingDocs.length; i++) {
      const chip = document.createElement('div');
      chip.className = 'doc-chip';
      chip.innerHTML = '<svg width="10" height="10" viewBox="0 0 16 16" fill="none"><path d="M4 1.5h5.5L13 5v9a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 3 14V3A1.5 1.5 0 0 1 4.5 1.5z" stroke="currentColor" stroke-width="1.3"/></svg>';
      const span = document.createElement('span');
      span.textContent = pendingDocs[i].name;
      chip.appendChild(span);
      const rm = document.createElement('button');
      rm.type = 'button';
      rm.className = 'rm';
      rm.setAttribute('aria-label', 'Remove document attachment');
      rm.textContent = '×';
      rm.onclick = () => {
        s.draft.docs.splice(i, 1);
        saveFiles(s.draft);
      };
      chip.appendChild(rm);
      imagePreview.appendChild(chip);
    }
  }

  function updateSendBtn() {
    const hasDraft = active && (input.value.trim().length > 0
      || active.draft.images.length > 0 || active.draft.docs.length > 0);
    sendBtn.classList.toggle('active', !!hasDraft);
  }

  attachBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    attachMenu.classList.toggle('visible');
  });
  document.addEventListener('click', () => attachMenu.classList.remove('visible'));
  attachMenu.addEventListener('click', (e) => e.stopPropagation());

  document.querySelector('.attach-option[data-type="image"]').addEventListener('click', () => {
    attachMenu.classList.remove('visible');
    imagePickerSid = active ? active.sid : null;
    fileInputImage.click();
  });
  document.querySelector('.attach-option[data-type="document"]').addEventListener('click', () => {
    attachMenu.classList.remove('visible');
    docPickerSid = active ? active.sid : null;
    fileInputDoc.click();
  });

  fileInputImage.addEventListener('change', () => {
    // Never redirect a native-picker result to whichever session happens to
    // be active now. If its originating session closed while the picker was
    // open, discard the selection instead.
    const origin = imagePickerSid == null ? null : draftFor(imagePickerSid);
    for (const f of fileInputImage.files) addFile(f, origin, true);
    fileInputImage.value = '';
    imagePickerSid = null;
  });

  // ── Document attachments ──────────────────────────────────────────────
  async function ensureDocLibs() {
    if (docLibsLoaded) return;
    async function loadScript(url) {
      return new Promise((resolve, reject) => {
        const s = document.createElement('script');
        s.src = url;
        s.onload = resolve;
        s.onerror = reject;
        document.head.appendChild(s);
      });
    }
    await loadScript('octoweb-lib://localhost/pdf.min.js');
    const workerSrc = await fetch('octoweb-lib://localhost/pdf.worker.min.js').then(r => r.text());
    const workerBlob = new Blob([workerSrc], { type: 'application/javascript' });
    pdfjsLib.GlobalWorkerOptions.workerSrc = URL.createObjectURL(workerBlob);
    await loadScript('octoweb-lib://localhost/mammoth.browser.min.js');
    docLibsLoaded = true;
  }

  async function extractDocText(file) {
    await ensureDocLibs();
    const buf = await file.arrayBuffer();
    const name = file.name.toLowerCase();
    if (name.endsWith('.pdf')) {
      const task = window.pdfjsLib.getDocument({ data: new Uint8Array(buf) });
      try {
        const pdf = await task.promise;
        let text = '';
        for (let i = 1; i <= pdf.numPages; i++) {
          const page = await pdf.getPage(i);
          const content = await page.getTextContent();
          text += content.items.map(item => item.str).join(' ') + '\n';
        }
        return text.trim();
      } finally {
        // Ends the worker, which otherwise keeps the whole document in memory.
        task.destroy();
      }
    } else {
      const result = await mammoth.extractRawText({ arrayBuffer: buf });
      return result.value.trim();
    }
  }

  fileInputDoc.addEventListener('change', () => {
    const origin = draftFor(docPickerSid);
    for (const f of fileInputDoc.files) addFile(f, origin, false);
    fileInputDoc.value = '';
    docPickerSid = null;
  });

  input.addEventListener('paste', e => {
    const items = e.clipboardData && e.clipboardData.items;
    if (!items) return;
    for (const item of items) {
      if (item.type.startsWith('image/')) {
        e.preventDefault();
        addFile(item.getAsFile(), active?.draft, true);
        return;
      }
    }
  });

  // ── Send ────────────────────────────────────────────────────────────────
  // Resolves to true when the draft went out as the answer to a waiting card.
  async function send(injected) {
    if (!active) return;
    const s = active, d = s.draft;
    const composing = injected === undefined;
    if (composing && (s.submitting || d.reading)) return;
    const revision = d.revision;
    const typed = composing ? input.value : injected;
    const text = typed.trim();
    const images = composing ? d.images.slice() : [];
    const docs = composing ? d.docs.slice() : [];
    if (!text && !images.length && !docs.length) return;
    if (composing) s.submitting = true;
    let docPrefix = '';
    try {
      if (docs.length) {
        for (const doc of docs) {
          try {
            const bytes = Uint8Array.from(atob(doc.data), c => c.charCodeAt(0));
            const extracted = await extractDocText(new File([bytes], doc.name, { type: doc.mimeType }));
            if (extracted) {
              docPrefix += '<doc filename="' + doc.name + '"\u003e\n' + extracted + '\n</doc>\n\n';
            } else {
              docPrefix += '<doc filename="' + doc.name + '"\u003e\n[Document was empty or could not be parsed]\n</doc>\n\n';
            }
          } catch (e) {
            const msg = e && (e.message || e.toString()) || 'unknown error';
            console.error('Doc extraction failed:', e);
            docPrefix += '<doc filename="' + doc.name + '"\u003e\n[Failed to extract: ' + msg + ']\n</doc>\n\n';
          }
        }
      }
      if (sessions.get(s.sid) !== s) return;
      // Taken out or reworded while a document was read: the draft stays, to be
      // sent as it is now. Words added after it do not matter.
      if (composing && (!d.text.startsWith(typed) || docs.some(f => !d.docs.includes(f)) || images.some(f => !d.images.includes(f)))) {
        // A turn that ended meanwhile left the queue waiting for this send.
        s.submitting = false;
        drainQueueForSession(s);
        return;
      }
      const fullText = docPrefix + text;
      // The turn is blocked on a card: queued behind it, the words would wait
      // for a click that may never come. They are the answer.
      const asked = composing && text && !images.length && !docs.length && !text.startsWith('/')
        ? a2uiHoldingTurn(s) : null;

      // `s` is the session that owned the draft before any extraction await.
      // A session switch cannot redirect the completed prompt.
      if (composing) s.submitting = false;
      if (asked) {
        a2uiReply(s, asked, text);
      } else if (!s.busy) {
        dispatchPromptForSession(s, fullText, images, docs);
      } else if (!composing || s.msgQueue.length < MAX_QUEUE) {
        // A prompt from the page has no draft to stay in: it always queues.
        s.msgQueue.push({ text: fullText, images, docs });
        if (active === s) {
          renderQueue();
          updateInputLock();
        }
      } else {
        return; // Not accepted: leave the entire draft where it was.
      }
      if (composing && revision !== d.revision) {
        // Typed on while a document was read: only what went out leaves the draft.
        const rest = d.text.slice(typed.length).trimStart();
        d.text = rest;
        d.images = d.images.filter(f => !images.includes(f));
        d.docs = d.docs.filter(f => !docs.includes(f));
        editDraft(d, 'text', rest);
        editDraft(d, 'files', { images: d.images, docs: d.docs });
        if (active === s) {
          input.value = rest;
          input.style.height = 'auto';
          input.style.height = Math.min(input.scrollHeight, 120) + 'px';
          renderImagePreview(); updateSendBtn();
        }
      } else if (composing) {
        d.text = ''; d.images = []; d.docs = [];
        editDraft(d, 'clear');
        s.inputSelectionStart = s.inputSelectionEnd = 0;
        if (active === s) {
          input.value = ''; input.placeholder = 'Ask Octopus'; input.style.height = 'auto';
          renderImagePreview(); updateSendBtn();
        }
      }

      // Save raw prompt text to GLOBAL history (MRU, dedup) so Ctrl+P/N walks
      // it from any session and persistence (driven by Rust) sees every prompt.
      if (text) {
        const pos = globalPromptHistory.indexOf(text);
        if (pos !== -1) globalPromptHistory.splice(pos, 1);
        globalPromptHistory.unshift(text);
        if (globalPromptHistory.length > MAX_PROMPT_HISTORY) globalPromptHistory.pop();
        _ph.setHistory(globalPromptHistory);
      }
      return !!asked;
    } finally {
      if (composing) s.submitting = false;
    }
  }

  function stop() {
    if (!active) return;
    active.mergeQueueOnStop = true;
    window.ipc.postMessage(JSON.stringify({ type: 'acp_cancel', session_id: active.sid }));
    // Don't optimistically clear busy/spinner here — the agent will emit
    // Cancelled which routes through __setThinking(sid, false) and clears
    // busy at the right moment. Clearing early causes a race where the
    // queue drains and a new prompt dispatches BEFORE the cancel lands,
    // then the late Cancelled event clears busy again while the new prompt
    // is still running → parallel dispatch on next send().
  }

  sendBtn.addEventListener('click', () => {
    if (sendBtn.classList.contains('stop-mode')) {
      stop();
    } else {
      send();
    }
  });
  // Tab / Shift+Tab cycle ACP sessions from anywhere in the panel — the
  // panel is one assistant, not a form. Only editing contexts keep native
  // Tab: agent-widget fields, the rename field and the create-session form
  // (their own handlers run first and preventDefault).
  function cycleSession(backwards) {
    const keys = Array.from(sessions.keys());
    if (keys.length <= 1) return false;
    const idx = keys.indexOf(activeSid);
    const nextIdx = backwards
      ? (idx <= 0 ? keys.length - 1 : idx - 1)
      : (idx >= keys.length - 1 ? 0 : idx + 1);
    window.ipc.postMessage(JSON.stringify({ type: 'acp_session_switch', session_id: keys[nextIdx] }));
    input.focus();
    return true;
  }
  // A key an input method is using to pick or drop its candidate. Safari ends the
  // composition before the Enter that confirmed it, which then only has code 229.
  function isImeKey(e) { return e.isComposing || e.keyCode === 229; }
  document.addEventListener('keydown', e => {
    if (e.key !== 'Tab' && e.key !== 'Escape') return;
    if (isImeKey(e)) return;
    if (e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return;
    if (e.target && e.target.closest && e.target.closest('.oauth-card, .a2ui-body, #waiting, #session-create-panel, .session-rename')) return;
    // Esc stops a turn in flight. Every nested Esc handler (slash-command
    // dropdown, tag suggestions, chat search, A2UI modal, rename) runs first
    // and calls preventDefault, so this only fires when nothing else claimed
    // the key. stop-mode on the send button IS "a turn is running".
    if (e.key === 'Escape') {
      // Chat search binds Escape to its input, but the panel is designed to
      // outlive that focus (⌘F reopens it, cs-next steals focus, selecting
      // text in a bubble blurs it). Closing it must outrank cancelling a turn:
      // one is recoverable, the other destroys in-flight work.
      if (csOpen) { e.preventDefault(); closeChatSearch(); return; }
      if (sendBtn.classList.contains('stop-mode')) { e.preventDefault(); stop(); }
      return;
    }
    // Shift+Tab from the composer can reach a sign-in or waiting card without a pointer.
    if (e.shiftKey && e.target === input && active) {
      const signIn = active.oauthArea.querySelector('.primary[aria-disabled="false"]');
      if (signIn) {
        e.preventDefault();
        signIn.focus();
        return;
      }
      if (!waitingEl.hidden) {
        e.preventDefault();
        waitingEl.focus();
        return;
      }
    }
    if (cycleSession(e.shiftKey)) e.preventDefault();
  });
  // Ctrl+Enter sends everything waiting now: the draft joins the queue, the
  // running turn stops, and the queue goes out as one message. With no turn
  // running it sends like Enter. On the document: a full queue disables the input.
  document.addEventListener('keydown', async e => {
    if (e.key !== 'Enter' || !e.ctrlKey || e.metaKey || e.altKey || e.shiftKey || isImeKey(e)) return;
    if (e.target && e.target.closest && e.target.closest('.oauth-card, .a2ui-body, #waiting, #session-create-panel, .session-rename')) return;
    e.preventDefault();
    const s = active;
    if (!s) return;
    // Stopping now would throw away the answer the turn has just been given.
    const answered = await send();
    if (!answered && active === s && s.busy && s.msgQueue.length) stop();
  });
  input.addEventListener('keydown', e => {
    if (_ph.isInSearchMode() || isImeKey(e)) return;
    // Ctrl+J → insert newline at caret. execCommand('insertText') is the same
    // path WKWebView uses for Shift+Enter — preserves focus, caret, undo,
    // scroll, and fires the 'input' event for auto-resize.
    if (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && (e.key === 'j' || e.key === 'J' || e.code === 'KeyJ')) {
      e.preventDefault();
      document.execCommand('insertText', false, '\n');
      // Browsers under-measure a trailing "\n" in scrollHeight, so the caret
      // line ends up clipped after auto-resize. Pin the textarea scroll to
      // the caret so the new empty line stays visible — Shift+Enter gets
      // this for free via the native text view path.
      input.scrollTop = input.scrollHeight;
      return;
    }
    // Plain Enter sends. Shift+Enter falls through → native newline.
    if (e.key === 'Enter' && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      send();
      _ph.resetState();
    }
  });
  input.addEventListener('input', (e) => {
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 120) + 'px';
    updateSendBtn();
    var val = input.value;
    if (!val) { input.placeholder = 'Ask Octopus'; }
    if (val.charAt(0) === '/' && active && active.availableCommands.length > 0) {
      var spaceIdx = val.indexOf(' ');
      if (spaceIdx === -1) {
        showCmdDropdown(val.substring(1));
      } else if (val.indexOf('/workflow ') === 0 && val.indexOf(' ', 10) === -1) {
        showWorkflowDropdown(val.substring(10));
      } else {
        hideCmdDropdown();
      }
    } else {
      // `>` typed at a line start opens the answer-line picker; it then follows
      // the typed words until the line stops being a `>` line.
      const query = quoteQueryAtCaret();
      if (query !== null && (quoteMode || (e.data === '>' && query === ''))) showQuoteDropdown(query);
      else hideCmdDropdown();
    }
  });

  // ── Close sidebar ──────────────────────────────────────────────────────
  document.getElementById('close-btn').addEventListener('click', () => {
    window.ipc.postMessage(JSON.stringify({ type: 'sidebar_close' }));
  });
  document.getElementById('routines-btn').addEventListener('click', () => {
    window.__injectPrompt('/schedule list');
  });

  // ── Toggle assistant fullscreen ───────────────────────────────────────
  // Rust owns the actual bounds; this just round-trips the request and
  // swaps the icon glyph when the IPC echoes back via window.__setSidebarFullscreen.
  const fsBtn = document.getElementById('fullscreen-btn');
  const fsEnter = fsBtn.querySelector('.ic-enter');
  const fsExit  = fsBtn.querySelector('.ic-exit');
  fsBtn.addEventListener('click', () => {
    window.ipc.postMessage(JSON.stringify({ type: 'sidebar_fullscreen_toggle' }));
  });
  window.__setSidebarFullscreen = function(on) {
    document.getElementById('sidebar').classList.toggle('fullscreen', !!on);
    fsBtn.classList.toggle('active', !!on);
    fsEnter.style.display = on ? 'none' : '';
    fsExit.style.display  = on ? '' : 'none';
    const label = on ? 'Exit fullscreen' : 'Toggle fullscreen';
    fsBtn.title = label + (fullscreenShortcut ? ' (' + fullscreenShortcut + ')' : '');
  };

  window.__setWindowCovered = function(on) {
    document.body.classList.toggle('window-covered', on);
  };

  /* A2UI_CORE_JS */

  // ── A2UI v1.0 renderer ─────────────────────────────────────────────────
  // Inline interactive surfaces produced by the agent's `render_ui` tool.
  // Each envelope becomes one `.msg.ui` bubble. Button clicks IPC
  // `a2ui_resolve` back to Rust, which hands the resolution to the render_ui
  // call blocked on it. Everything below is DOM; the evaluation core it calls
  // into (JSON-Pointer, catalog functions, ValueRefs) lives in `a2ui_js.rs`.
  const a2uiBlocks = new Map();           // fileId  -> block state
  const a2uiBubbleByFile = new Map();     // fileId  -> wrapper element
  const a2uiSurfaceIndex = new Map();     // "sid:surfaceId" -> fileId of live block
  function a2uiSurfaceKey(sid, surfaceId) { return sid + ':' + surfaceId; }
  // Peek the surfaceId from any message in the envelope — every surface-scoped
  // message kind stamps it. Used to honor "same surfaceId = update existing
  // surface" even when a follow-up envelope only carries components or data
  // updates (no createSurface).
  function a2uiSniffSurfaceId(payload) {
    const msgs = payload && payload.messages;
    if (!Array.isArray(msgs)) return null;
    for (const m of msgs) {
      if (!m || typeof m !== 'object') continue;
      for (const k of ['createSurface', 'updateComponents', 'updateDataModel', 'deleteSurface']) {
        const inner = m[k];
        if (inner && typeof inner.surfaceId === 'string') return inner.surfaceId;
      }
    }
    return null;
  }

  function a2uiApplyMessages(block, messages) {
    for (const msg of messages || []) {
      if (msg.createSurface) {
        const s = msg.createSurface;
        // A later createSurface revives the surface: [deleteSurface, createSurface]
        // in one envelope must leave it standing.
        block.deleted = false;
        // The new surface is a new form: nothing in it has been touched yet.
        block.touchedState = {};
        if (s.surfaceId != null) block.surfaceId = s.surfaceId;
        if (s.catalogId != null) block.catalogId = s.catalogId;
        // v1.0 gates the data model behind `sendDataModel`, default false. The
        // render_ui tool stamps true on surfaces that leave it out, so a
        // missing flag here really means off.
        if (s.sendDataModel != null) block.sendDataModel = !!s.sendDataModel;
        // v1.0 lets createSurface carry the whole UI in one message.
        if (Array.isArray(s.components)) {
          for (const c of s.components) {
            if (c && typeof c.id === 'string') block.componentsMap.set(c.id, c);
          }
        }
        if (s.dataModel != null) block.dataModel = s.dataModel;
      } else if (msg.updateComponents) {
        const arr = msg.updateComponents.components || [];
        for (const c of arr) {
          if (c && typeof c.id === 'string') block.componentsMap.set(c.id, c);
        }
      } else if (msg.updateDataModel) {
        const u = msg.updateDataModel;
        if (!u.path || u.path === '/') {
          block.dataModel = (u.value == null ? {} : u.value);
        } else if (u.value === null || u.value === undefined) {
          // v1.0: an explicit null deletes the key at `path`.
          a2uiPtrDelete(block.dataModel, u.path);
        } else {
          a2uiPtrSet(block.dataModel, u.path, u.value);
        }
      } else if (msg.deleteSurface) {
        // deleteSurface tears the surface down. The bubble is removed from the
        // DOM in a2uiRerender (flag here, act there).
        const targetSid = msg.deleteSurface.surfaceId;
        if (targetSid == null || targetSid === block.surfaceId) {
          block.componentsMap.clear();
          block.dataModel = {};
          block.touchedState = {};
          block.deleted = true;
        }
      }
    }
    block.version++;
  }

  function a2uiToast(text) {
    const el = document.createElement('div');
    el.className = 'a2ui-toast';
    el.textContent = text;
    document.body.appendChild(el);
    requestAnimationFrame(() => el.classList.add('show'));
    setTimeout(() => {
      el.classList.remove('show');
      setTimeout(() => el.remove(), 250);
    }, 2400);
  }

  function a2uiSendRepairPrompt(block, detail) {
    const s = sessions.get(block.sid);
    if (!s) return;
    const prompt = 'An interactive A2UI control could not be loaded. Please fix the surface and render it again. Failure: '
      + detail;
    if (!s.busy && !s.submitting) {
      dispatchPromptForSession(s, prompt, [], []);
    } else if (s.msgQueue.length < MAX_QUEUE) {
      s.msgQueue.push({ text: prompt, images: [], docs: [] });
      if (active === s) {
        renderQueue();
        updateInputLock();
      }
    } else {
      a2uiToast('The message queue is full.');
    }
  }

  // A render_ui call blocked on this surface can't be answered through a
  // broken control. Rust fails it with the reason so the agent repairs the
  // surface now instead of waiting out the timeout; it ignores surfaces
  // nothing waits on. Once per problem, since every re-render lands here.
  function a2uiReportFailure(block, detail) {
    block.failuresReported = block.failuresReported || new Set();
    if (!block.resolved && !block.failuresReported.has(detail)) {
      block.failuresReported.add(detail);
      window.ipc.postMessage(JSON.stringify({
        type: 'a2ui_failed',
        file_id: block.pollFileId || block.fileId,
        detail: detail,
      }));
    }
  }

  // Evaluation errors the core collected while resolving this paint's values,
  // as spec `error` messages.
  function a2uiReportEvaluationErrors(block) {
    for (const e of a2uiDrainErrors()) {
      a2uiReportFailure(block, JSON.stringify({
        version: '1.0',
        error: { code: e.code, surfaceId: block.surfaceId || '', message: e.message },
      }));
    }
  }

  function a2uiFailureControl(block, detail) {
    a2uiReportFailure(block, detail);
    const wrap = document.createElement('div');
    wrap.className = 'a2ui-unknown';
    const text = document.createElement('span');
    text.textContent = "This control couldn't be loaded";
    const ask = document.createElement('button');
    ask.type = 'button';
    ask.className = 'a2ui-btn default';
    ask.textContent = 'Ask the assistant to fix it';
    ask.addEventListener('click', () => a2uiSendRepairPrompt(block, detail));
    wrap.appendChild(text);
    wrap.appendChild(ask);
    return wrap;
  }

  // Local field edits keep the existing DOM controls alive so WKWebView keeps
  // composition, selection, native slider capture and the undo stack. Only
  // nodes with derived/bound presentation register a lightweight refresh.
  function a2uiRefreshBoundOutputs(block) {
    const wrap = a2uiBubbleByFile.get(block.fileId);
    const body = wrap && wrap.querySelector('.a2ui-body');
    if (!body) return;
    for (const el of body.querySelectorAll('*')) {
      if (typeof el.__a2uiRefresh === 'function') el.__a2uiRefresh();
    }
    a2uiReportEvaluationErrors(block);
  }

  // Catalog enums the renderer maps to class names or CSS.
  const A2UI_IMAGE_VARIANTS = ['icon', 'avatar', 'smallFeature', 'mediumFeature', 'largeFeature', 'header'];
  const A2UI_IMAGE_FIT = new Map([
    ['contain', 'contain'], ['cover', 'cover'], ['fill', 'fill'], ['none', 'none'], ['scaleDown', 'scale-down'],
  ]);
  const A2UI_BUTTON_VARIANTS = ['default', 'primary', 'borderless'];

  // Tags every rendered element with the component id that produced it, so
  // `a2uiRerender` can put focus and the caret back after a rebuild. List rows
  // reuse one template id, so the row's model path disambiguates them.
  // `@accessibility` is a catalog-wide prop, applied here rather than in each
  // component branch. `weight` is applied by the parent Row or Column.
  function a2uiRenderNode(block, def, scope) {
    const el = a2uiRenderNodeInner(block, def, scope);
    if (!el || el.nodeType !== 1) return el;
    if (def && typeof def.id === 'string') el.dataset.a2uiId = a2uiInstanceKey(def, scope);
    el.__a2uiDef = def;
    el.__a2uiScope = scope;
    a2uiApplyAccessibility(el, def, scope);
    return el;
  }

  // v1.0 `@accessibility` as ARIA. A form control's name and description
  // belong on the control itself, not on the <label> that wraps it. The
  // description is a hidden node the control points at with aria-describedby.
  let a2uiDescriptionSeq = 0;
  function a2uiApplyAccessibility(el, def, scope) {
    const a = def && def['@accessibility'];
    if (!a || typeof a !== 'object') return;
    const target = el.matches('label.a2ui-field, label.a2ui-check')
      ? el.querySelector('input, textarea') || el
      : el;
    if (a.label != null) target.setAttribute('aria-label', a2uiToStr(a2uiResolveValue(a.label, scope)));
    if (a.description != null) {
      const note = document.createElement('span');
      note.hidden = true;
      note.id = 'a2ui-description-' + (++a2uiDescriptionSeq);
      note.textContent = a2uiToStr(a2uiResolveValue(a.description, scope));
      el.appendChild(note);
      target.setAttribute('aria-describedby', note.id);
    }
    if (typeof a.live === 'string' && a.live !== 'off') el.setAttribute('aria-live', a.live);
    if (a.hidden != null && a2uiTruthy(a2uiResolveValue(a.hidden, scope))) el.setAttribute('aria-hidden', 'true');
  }

  // The children of a Card, Column, Row or List: a static id list, or a v1.0
  // ChildList template ({componentId, path}). Returns [def, scope] pairs so
  // template rows carry their own item scope.
  function a2uiChildNodes(block, def, scope) {
    const out = [];
    if (def.component === 'Card') {
      const c = typeof def.child === 'string' ? block.componentsMap.get(def.child) : null;
      return c ? [[c, scope]] : out;
    }
    const ch = def.children;
    if (Array.isArray(ch)) {
      for (const id of ch) {
        if (typeof id !== 'string') continue;
        const c = block.componentsMap.get(id);
        if (c) out.push([c, scope]);
      }
    } else if (ch && typeof ch === 'object' && typeof ch.componentId === 'string') {
      const childPath = typeof ch.path === 'string' ? ch.path : '';
      const items = a2uiResolveValue({ '@path': childPath }, scope);
      const listModelPath = a2uiPathOf({ '@path': childPath }, scope);
      const tpl = block.componentsMap.get(ch.componentId);
      if (Array.isArray(items) && tpl) {
        items.forEach((item, i) => {
          const base = listModelPath === '/' ? '' : listModelPath;
          const itemModelPath = typeof listModelPath === 'string' ? base + '/' + i : null;
          out.push([tpl, {
            root: scope.root,
            local: item,
            index: i,
            rowKey: itemModelPath || i,
            modelPath: itemModelPath,
          }]);
        });
      }
    }
    return out;
  }

  function a2uiRootScope(block) { return { root: block.dataModel, local: null, modelPath: null }; }

  // Whether a click on this Button answers the agent. One with a function call
  // runs it here instead, such as opening a link.
  function a2uiAnswers(def) {
    const action = def.action || {};
    return !!(action.event && action.event.name) && !(action.functionCall && action.functionCall['@call']);
  }

  // Whether a card still asks something: a button on it, also one in a popup or
  // behind a tab, sends an answer and the user has not answered or skipped it.
  function a2uiWaits(block) {
    if (block.deleted || block.closed) return false;
    const asks = (def, scope) => {
      if (!def) return false;
      if (def.component === 'Button') return a2uiAnswers(def);
      // A Modal's trigger only opens the popup.
      if (def.component === 'Modal') return asks(block.componentsMap.get(def.content), scope);
      if (def.component === 'Tabs') {
        return (Array.isArray(def.tabs) ? def.tabs : [])
          .some(tab => tab && asks(block.componentsMap.get(tab.child), scope));
      }
      return a2uiChildNodes(block, def, scope).some(([child, inner]) => asks(child, inner));
    };
    return asks(block.componentsMap.get('root'), a2uiRootScope(block));
  }

  // Builds a fresh DOM tree from `def` and its children-by-id refs in
  // `block.componentsMap`. Re-rendered on every mutation — components are
  // small enough (typical surface: <20 nodes) that we don't need a smart diff.
  function a2uiRenderNodeInner(block, def, scope) {
    if (!def) return document.createComment('missing');
    const type = typeof def.component === 'string' ? def.component : '';
    const r = v => a2uiResolveValue(v, scope);
    const label = r(def.label);
    const placeholder = r(def.placeholder);
    const valueRaw = r(def.value);
    const path = a2uiPathOf(def.value, scope);

    // `weight` is only meaningful on a direct child of a Row or Column, so the
    // parent applies it here rather than in a2uiRenderNode.
    function appendKids(el, weighted) {
      for (const pair of a2uiChildNodes(block, def, scope)) {
        const node = a2uiRenderNode(block, pair[0], pair[1]);
        const weight = Number(pair[0].weight);
        if (weighted && node.nodeType === 1 && pair[0].weight != null && isFinite(weight)) {
          node.style.flexGrow = String(weight);
        }
        el.appendChild(node);
      }
    }
    function writeBinding(p, v) {
      if (!p) return;
      a2uiPtrSet(block.dataModel, p, v);
      block.version++;
      a2uiRefreshBoundOutputs(block);
    }
    // The first failing check as {message, severity}, or null. `blockingOnly`
    // skips warnings and infos: they are shown but never stop an action.
    function failedCheck(blockingOnly) {
      const checks = Array.isArray(def['@checks']) ? def['@checks'] : [];
      for (const c of checks) {
        const failure = a2uiCheckFailure(c, scope);
        if (failure && (!blockingOnly || failure.severity === 'error')) return failure;
      }
      return null;
    }
    // Whether the user has edited or left an input is view state, so it lives
    // on the block by instance key, like the filter text: the re-render a
    // data-model change triggers must not forget it.
    const touchKey = a2uiInstanceKey(def, scope);
    function markTouched() {
      block.touchedState = block.touchedState || {};
      block.touchedState[touchKey] = true;
    }
    // Inputs surface their failing check inline — the v1.0 guidance is that
    // the message belongs to the check, not to a separate Text component.
    // An empty field stays quiet until the user has edited or left it, so an
    // untouched form isn't a wall of red; after that an empty value shows its
    // failing check too, which is how a `required` message appears.
    function appendCheckMessage(wrap) {
      for (const child of Array.from(wrap.children)) {
        if (child.classList && child.classList.contains('a2ui-check-msg')) child.remove();
      }
      const touched = !!(block.touchedState && block.touchedState[touchKey]);
      if (!touched) {
        const currentValue = r(def.value);
        const isEmpty = currentValue == null || currentValue === '' || currentValue === false
          || (Array.isArray(currentValue) && currentValue.length === 0);
        if (isEmpty) return;
      }
      const failure = failedCheck(false);
      if (!failure) return;
      const el = document.createElement('span');
      el.className = 'a2ui-check-msg';
      // A live region, so a screen reader announces the message when it appears.
      el.setAttribute('role', 'alert');
      el.textContent = failure.message;
      wrap.appendChild(el);
    }
    if (type === 'Card') {
      const el = document.createElement('div');
      el.className = 'a2ui-card';
      appendKids(el);
      return el;
    }
    if (type === 'Column' || type === 'Row') {
      const el = document.createElement('div');
      el.className = type === 'Row' ? 'a2ui-row' : 'a2ui-col';
      el.style.alignItems = a2uiFlex(def.align, 'stretch');
      el.style.justifyContent = a2uiFlex(def.justify, 'start');
      appendKids(el, true);
      return el;
    }
    if (type === 'Divider') {
      const el = document.createElement('div');
      el.className = 'a2ui-divider a2ui-divider-' + a2uiPick(def.axis, ['horizontal', 'vertical'], 'horizontal');
      return el;
    }
    if (type === 'Text') {
      // v1.0: variant caption|body, content is simple Markdown.
      const el = document.createElement('div');
      el.className = 'a2ui-text a2ui-md a2ui-text-' + a2uiPick(def.variant, ['caption', 'body'], 'body');
      const paint = () => { el.innerHTML = a2uiRenderMarkdown(a2uiToStr(r(def.text))); };
      paint();
      el.__a2uiRefresh = paint;
      return el;
    }
    if (type === 'Image') {
      // v1.0: url, description, fit, variant (default mediumFeature).
      const img = document.createElement('img');
      img.className = 'a2ui-img a2ui-img-' + a2uiPick(def.variant, A2UI_IMAGE_VARIANTS, 'mediumFeature');
      img.loading = 'lazy';
      const paint = () => {
        const url = a2uiMediaUrl(r(def.url));
        if (url) img.src = url;
        else img.removeAttribute('src');
        img.alt = a2uiToStr(r(def.description));
      };
      paint();
      img.__a2uiRefresh = paint;
      const fit = A2UI_IMAGE_FIT.get(def.fit);
      if (fit) img.style.objectFit = fit;
      return img;
    }
    if (type === 'Icon') {
      // v1.0 `name` is a catalog icon name, a binding to one, or {svgPath}.
      // A name outside the catalog has no glyph, so its text stands in.
      const nameRef = def.name;
      const svgPath = nameRef && typeof nameRef === 'object' ? nameRef.svgPath : null;
      const span = document.createElement('span');
      span.className = 'a2ui-icon';
      const paint = () => {
        const iname = svgPath != null ? '' : a2uiToStr(r(nameRef));
        const d = svgPath != null ? a2uiToStr(r(svgPath)) : a2uiIconPath(iname);
        span.textContent = '';
        span.classList.toggle('missing', d == null);
        span.setAttribute('role', 'img');
        if (iname) span.setAttribute('aria-label', iname);
        else span.removeAttribute('aria-label');
        if (d == null) {
          span.textContent = iname;
          return;
        }
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        svg.setAttribute('viewBox', '0 0 24 24');
        svg.setAttribute('width', '18');
        svg.setAttribute('height', '18');
        svg.setAttribute('aria-hidden', 'true');
        const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
        p.setAttribute('d', d);
        p.setAttribute('fill', 'currentColor');
        svg.appendChild(p);
        span.appendChild(svg);
      };
      paint();
      span.__a2uiRefresh = paint;
      return span;
    }
    if (type === 'Video') {
      const v = document.createElement('video');
      v.className = 'a2ui-video';
      v.controls = true;
      v.preload = 'metadata';
      const url = a2uiMediaUrl(r(def.url));
      const poster = a2uiMediaUrl(r(def.posterUrl));
      if (url) v.src = url;
      if (poster) v.poster = poster;
      return v;
    }
    if (type === 'AudioPlayer') {
      const desc = a2uiToStr(r(def.description));
      const wrap = document.createElement('div');
      wrap.className = 'a2ui-audio';
      if (desc) {
        const lbl = document.createElement('span');
        lbl.className = 'a2ui-label';
        lbl.textContent = desc;
        wrap.appendChild(lbl);
      }
      const a = document.createElement('audio');
      a.controls = true;
      a.preload = 'metadata';
      const url = a2uiMediaUrl(r(def.url));
      if (url) a.src = url;
      wrap.appendChild(a);
      return wrap;
    }
    if (type === 'Button') {
      // v1.0: { child: ComponentId, variant: default|primary|borderless,
      //         action, @checks }
      const action = def.action || {};
      const hasFunction = action.functionCall && typeof action.functionCall['@call'] === 'string';
      const hasEvent = action.event && typeof action.event.name === 'string' && action.event.name;
      if (!hasFunction && !hasEvent) {
        return a2uiFailureControl(block, 'Button ' + (def.id || '(unnamed)') + ' has no supported action.');
      }
      const inner = typeof def.child === 'string' ? block.componentsMap.get(def.child) : null;
      if (!inner) return a2uiFailureControl(block, 'Button ' + (def.id || '(unnamed)') + ' references missing content.');
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'a2ui-btn ' + a2uiPick(def.variant, A2UI_BUTTON_VARIANTS, 'default');
      btn.appendChild(a2uiRenderNode(block, inner, scope));
      if (a2uiAnswers(def)) btn.dataset.answers = '';
      // A failing error-severity check disables the Button; the first failing
      // message is its tooltip. Repainted from a2uiRefreshBoundOutputs on every
      // edit, so it follows the user's typing without rebuilding the inputs.
      const paint = () => {
        const failure = failedCheck(true);
        btn.disabled = !!failure;
        if (failure) btn.title = failure.message;
        else btn.removeAttribute('title');
      };
      paint();
      btn.__a2uiRefresh = paint;
      btn.addEventListener('click', () => {
        if (block.resolved) return;
        // A renderer-side action is `action.functionCall = {"@call", args}` — the
        // same shape a ValueRef uses, so resolving it runs the registry entry.
        // The click is the user activation openUrl requires.
        if (hasFunction) {
          a2uiWithActivation(() => r(action.functionCall));
          return;
        }
        if (block.closed) return;
        const ev = action.event;
        const context = {};
        for (const k in (ev.context || {})) context[k] = r(ev.context[k]);
        // The A2UI v1.0 renderer-to-agent `action` message.
        const actionPayload = {
          name: ev.name,
          sourceComponentId: typeof def.id === 'string' ? def.id : undefined,
          surfaceId: block.surfaceId,
          timestamp: new Date().toISOString(),
          context,
        };
        if (ev.userMessage != null) actionPayload.userMessage = a2uiToStr(r(ev.userMessage));
        if (block.sendDataModel) actionPayload.dataModel = block.dataModel;
        // Every click goes to Rust the same way. Whether a `render_ui` call is
        // still waiting on this surface is Rust's question — it holds the
        // pending map. When nothing is waiting it forwards the click to the
        // agent as a prompt instead, so a click is never silently dropped.
        // `pollFileId` is only a hint about WHICH envelope to complete.
        window.ipc.postMessage(JSON.stringify({
          type: 'a2ui_resolve',
          file_id: block.pollFileId || block.fileId,
          sid: block.sid,
          action: actionPayload,
        }));
        a2uiAnswered(block);
      });
      return btn;
    }
    if (type === 'TextField') {
      // v1.0: { label, value, placeholder, variant: shortText|longText|number|obscured, @checks }.
      // The catalog types `value` as a string, so a number field writes the
      // text the user typed.
      const variant = a2uiPick(def.variant, ['shortText', 'longText', 'number', 'obscured'], 'shortText');
      const wrap = document.createElement('label');
      wrap.className = 'a2ui-field';
      const labelText = label != null && label !== '' ? a2uiToStr(label) : '';
      if (labelText) {
        const lbl = document.createElement('span');
        lbl.className = 'a2ui-label';
        lbl.textContent = labelText;
        wrap.appendChild(lbl);
      }
      const field = document.createElement(variant === 'longText' ? 'textarea' : 'input');
      if (variant !== 'longText') field.type = variant === 'obscured' ? 'password' : variant === 'number' ? 'number' : 'text';
      if (labelText) field.setAttribute('aria-label', labelText);
      if (placeholder != null) field.placeholder = a2uiToStr(placeholder);
      field.value = a2uiToStr(valueRaw);
      field.addEventListener('input', e => {
        markTouched();
        if (path) writeBinding(path, e.currentTarget.value);
      });
      field.addEventListener('blur', () => { markTouched(); appendCheckMessage(wrap); });
      wrap.appendChild(field);
      wrap.__a2uiRefresh = () => {
        const next = a2uiToStr(r(def.value));
        if (document.activeElement !== field && field.value !== next) field.value = next;
        appendCheckMessage(wrap);
      };
      appendCheckMessage(wrap);
      return wrap;
    }
    if (type === 'CheckBox') {
      const wrap = document.createElement('label');
      wrap.className = 'a2ui-check';
      const inp = document.createElement('input');
      inp.type = 'checkbox';
      inp.checked = a2uiTruthy(valueRaw);
      // An unticked box is the untouched state, so its check message waits for
      // the first interaction like a text field's waits for the first input.
      inp.addEventListener('change', e => {
        markTouched();
        if (path) writeBinding(path, e.currentTarget.checked);
      });
      inp.addEventListener('blur', () => { markTouched(); appendCheckMessage(wrap); });
      const sp = document.createElement('span');
      sp.textContent = a2uiToStr(label);
      wrap.appendChild(inp);
      wrap.appendChild(sp);
      wrap.__a2uiRefresh = () => {
        inp.checked = a2uiTruthy(r(def.value));
        sp.textContent = a2uiToStr(r(def.label));
        appendCheckMessage(wrap);
      };
      return wrap;
    }
    if (type === 'Slider') {
      const wrap = document.createElement('label');
      wrap.className = 'a2ui-field a2ui-slider';
      if (label != null && label !== '') {
        const lbl = document.createElement('span');
        lbl.className = 'a2ui-label';
        lbl.textContent = a2uiToStr(label);
        wrap.appendChild(lbl);
      }
      const row = document.createElement('div');
      row.className = 'a2ui-slider-row';
      const inp = document.createElement('input');
      inp.type = 'range';
      const min = def.min != null ? Number(def.min) : 0;
      const max = def.max != null ? Number(def.max) : 100;
      inp.min = String(min);
      inp.max = String(max);
      // v1.0 `steps` is the number of discrete divisions of the range; without
      // it the slider is continuous, so 0.0 to 1.0 ranges work.
      if (def.steps != null && Number(def.steps) > 0) inp.step = String((max - min) / Number(def.steps));
      else inp.step = 'any';
      inp.value = valueRaw != null ? String(valueRaw) : String(min);
      inp.addEventListener('input', e => {
        markTouched();
        if (path) writeBinding(path, Number(e.currentTarget.value));
      });
      inp.addEventListener('blur', () => { markTouched(); appendCheckMessage(wrap); });
      const out = document.createElement('output');
      out.className = 'a2ui-slider-val';
      out.textContent = inp.value;
      row.appendChild(inp);
      row.appendChild(out);
      wrap.appendChild(row);
      wrap.__a2uiRefresh = () => {
        const next = r(def.value);
        if (document.activeElement !== inp && next != null) inp.value = String(next);
        out.textContent = inp.value;
        appendCheckMessage(wrap);
      };
      appendCheckMessage(wrap);
      return wrap;
    }
    if (type === 'ChoicePicker') {
      // v1.0: { label, options: [{label, value}], value: string[],
      //         variant: multipleSelection|mutuallyExclusive,
      //         displayStyle: checkbox|chips, filterable }
      // The default style is a list: checkboxes for multipleSelection, radio
      // buttons for mutuallyExclusive.
      const isMulti = def.variant === 'multipleSelection';
      const useChips = def.displayStyle === 'chips';
      const opts = (Array.isArray(def.options) ? def.options : [])
        .filter(c => c != null && typeof c === 'object')
        .map(c => ({ label: r(c.label), value: r(c.value) }));
      const instanceKey = a2uiInstanceKey(def, scope);
      const wrap = document.createElement('div');
      wrap.className = 'a2ui-field a2ui-choice ' + (useChips ? 'as-chips' : 'as-list');
      wrap.setAttribute('role', isMulti ? 'group' : 'radiogroup');
      if (label != null && label !== '') {
        const lbl = document.createElement('span');
        lbl.className = 'a2ui-label';
        lbl.textContent = a2uiToStr(label);
        wrap.appendChild(lbl);
        wrap.setAttribute('aria-label', lbl.textContent);
      }
      // v1.0 binds selections to a string array in both variants.
      const currentSelection = () => {
        const current = r(def.value);
        return new Set(
          Array.isArray(current) ? current.map(a2uiToStr)
            : current == null || current === '' ? []
              : [a2uiToStr(current)]
        );
      };
      const selected = currentSelection();
      // Writing back keeps the array shape the catalog asks for.
      const writeSelection = next => path && writeBinding(path, Array.from(next));
      // `filterable` narrows a long list; the filter itself is view state, so
      // it lives on the block rather than in the agent's data model.
      block.filterState = block.filterState || {};
      const filter = String(block.filterState[instanceKey] || '');
      const choiceRows = [];
      const applyFilter = value => {
        const needle = String(value || '').toLowerCase();
        for (const row of choiceRows) row.el.hidden = !!needle && row.search.indexOf(needle) < 0;
      };
      if (def.filterable === true) {
        const f = document.createElement('input');
        f.type = 'search';
        f.className = 'a2ui-choice-filter';
        f.placeholder = 'Filter…';
        f.setAttribute('aria-label', 'Filter options');
        f.value = filter;
        f.addEventListener('input', e => {
          block.filterState[instanceKey] = e.currentTarget.value;
          applyFilter(e.currentTarget.value);
        });
        wrap.appendChild(f);
      }
      const list = document.createElement('div');
      list.className = useChips ? 'a2ui-chip-row' : 'a2ui-check-list';
      for (const o of opts) {
        const v = a2uiToStr(o.value);
        const lblTxt = a2uiToStr(o.label != null ? o.label : o.value);
        const isOn = selected.has(v);
        const toggle = on => {
          markTouched();
          if (!isMulti) {
            writeSelection(on ? new Set([v]) : new Set());
            return;
          }
          const next = currentSelection();
          if (on) next.add(v); else next.delete(v);
          writeSelection(next);
        };
        if (useChips) {
          const chip = document.createElement('button');
          chip.type = 'button';
          chip.className = 'a2ui-chip' + (isOn ? ' on' : '');
          chip.setAttribute('aria-pressed', isOn ? 'true' : 'false');
          chip.textContent = lblTxt;
          chip.addEventListener('click', () => toggle(isMulti ? !currentSelection().has(v) : true));
          list.appendChild(chip);
          choiceRows.push({ el: chip, search: lblTxt.toLowerCase(), value: v, control: chip });
        } else {
          const item = document.createElement('label');
          item.className = 'a2ui-check';
          const inp = document.createElement('input');
          inp.type = isMulti ? 'checkbox' : 'radio';
          if (!isMulti) inp.name = instanceKey + '_' + (block.fileId || '');
          inp.checked = isOn;
          inp.addEventListener('change', () => toggle(inp.checked));
          const sp = document.createElement('span');
          sp.textContent = lblTxt;
          item.appendChild(inp);
          item.appendChild(sp);
          list.appendChild(item);
          choiceRows.push({ el: item, search: lblTxt.toLowerCase(), value: v, control: inp });
        }
      }
      wrap.appendChild(list);
      // Focus moving between the group's own options is not leaving the group.
      wrap.addEventListener('focusout', e => {
        if (wrap.contains(e.relatedTarget)) return;
        markTouched();
        appendCheckMessage(wrap);
      });
      wrap.__a2uiRefresh = () => {
        const current = currentSelection();
        for (const row of choiceRows) {
          const on = current.has(row.value);
          if (row.control.tagName === 'BUTTON') {
            row.control.classList.toggle('on', on);
            row.control.setAttribute('aria-pressed', on ? 'true' : 'false');
          } else {
            row.control.checked = on;
          }
        }
        appendCheckMessage(wrap);
      };
      applyFilter(filter);
      appendCheckMessage(wrap);
      return wrap;
    }
    if (type === 'DateTimeInput') {
      // v1.0: { enableDate, enableTime, min, max, label, value }. The model
      // holds ISO 8601; the native input holds local wall time. With both flags
      // off (the catalog default) there would be nothing to pick, so the field
      // is a date picker.
      const enableTime = def.enableTime === true;
      const enableDate = def.enableDate === true || !enableTime;
      const inputType = enableDate && enableTime ? 'datetime-local' : enableTime ? 'time' : 'date';
      const wrap = document.createElement('label');
      wrap.className = 'a2ui-field';
      if (label != null && label !== '') {
        const lbl = document.createElement('span');
        lbl.className = 'a2ui-label';
        lbl.textContent = a2uiToStr(label);
        wrap.appendChild(lbl);
      }
      const toInput = v => a2uiIsoToInput(a2uiToStr(v), enableDate, enableTime);
      const inp = document.createElement('input');
      inp.type = inputType;
      inp.value = toInput(valueRaw);
      // min/max are ISO 8601 too, in whichever of date, time or date-time form.
      const applyLimits = () => {
        inp.min = def.min != null ? toInput(r(def.min)) : '';
        inp.max = def.max != null ? toInput(r(def.max)) : '';
      };
      applyLimits();
      inp.addEventListener('change', e => {
        markTouched();
        if (path) writeBinding(path, a2uiInputToIso(e.currentTarget.value, enableDate, enableTime));
      });
      inp.addEventListener('blur', () => { markTouched(); appendCheckMessage(wrap); });
      wrap.appendChild(inp);
      wrap.__a2uiRefresh = () => {
        const next = toInput(r(def.value));
        if (document.activeElement !== inp && inp.value !== next) inp.value = next;
        applyLimits();
        appendCheckMessage(wrap);
      };
      appendCheckMessage(wrap);
      return wrap;
    }
    if (type === 'List') {
      const el = document.createElement('div');
      const dir = a2uiPick(def.direction, ['vertical', 'horizontal'], 'vertical');
      el.className = 'a2ui-list a2ui-list-' + dir;
      el.style.alignItems = a2uiFlex(def.align, 'stretch');
      appendKids(el);
      return el;
    }
    if (type === 'Tabs') {
      // v1.0: { tabs: [{ title, child }] }
      const tabs = Array.isArray(def.tabs) ? def.tabs : [];
      if (!tabs.length) return document.createComment('empty tabs');
      const wrap = document.createElement('div');
      wrap.className = 'a2ui-tabs';
      const bar = document.createElement('div');
      bar.className = 'a2ui-tabs-bar';
      bar.setAttribute('role', 'tablist');
      const pane = document.createElement('div');
      pane.className = 'a2ui-tabs-pane';
      pane.setAttribute('role', 'tabpanel');
      // The selected tab is view state kept on the block, so it survives
      // re-renders. A template row reuses one id, hence the instance key.
      block.tabState = block.tabState || {};
      const key = a2uiInstanceKey(def, scope);
      let active = block.tabState[key] != null ? block.tabState[key] : 0;
      if (active >= tabs.length) active = 0;
      tabs.forEach((t, i) => {
        const titleResolved = r(t && t.title);
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'a2ui-tab' + (i === active ? ' active' : '');
        btn.setAttribute('role', 'tab');
        btn.setAttribute('aria-selected', i === active ? 'true' : 'false');
        btn.textContent = a2uiToStr(titleResolved != null ? titleResolved : ('Tab ' + (i + 1)));
        btn.addEventListener('click', () => {
          block.tabState[key] = i;
          a2uiRerender(block);
        });
        bar.appendChild(btn);
      });
      const activeTab = tabs[active] || {};
      const childDef = typeof activeTab.child === 'string' ? block.componentsMap.get(activeTab.child) : null;
      if (childDef) pane.appendChild(a2uiRenderNode(block, childDef, scope));
      wrap.appendChild(bar);
      wrap.appendChild(pane);
      return wrap;
    }
    if (type === 'Modal') {
      // v1.0: { trigger: ComponentId, content: ComponentId }. The Modal is an
      // entry point: only the trigger shows, a click on it opens `content` in
      // an overlay, and the trigger's own action does not fire. The open flag
      // lives on the block so re-renders preserve it.
      const triggerDef = typeof def.trigger === 'string' ? block.componentsMap.get(def.trigger) : null;
      const contentDef = typeof def.content === 'string' ? block.componentsMap.get(def.content) : null;
      const wrap = document.createElement('span');
      wrap.className = 'a2ui-modal-trigger-wrap';
      block.modalState = block.modalState || {};
      block.modalNeedsFocus = block.modalNeedsFocus || {};
      const key = a2uiInstanceKey(def, scope);
      if (triggerDef) {
        const trig = a2uiRenderNode(block, triggerDef, scope);
        // It only opens the popup, so it keeps working on a closed card.
        if (trig.dataset) delete trig.dataset.answers;
        // Capture on the wrapper runs before the trigger's handlers and stops
        // them. The overlay is also inside the wrapper, so only clicks that
        // land on the trigger are taken.
        wrap.addEventListener('click', (e) => {
          if (!trig.contains(e.target)) return;
          const control = e.target.closest('button');
          if (control && control.disabled) return;
          e.stopPropagation();
          block.modalState[key] = true;
          block.modalNeedsFocus[key] = true;
          a2uiRerender(block);
        }, true);
        wrap.appendChild(trig);
      } else {
        wrap.appendChild(a2uiFailureControl(block, 'Modal ' + (def.id || '(unnamed)') + ' references a missing trigger.'));
      }
      if (block.modalState[key]) {
        const overlay = document.createElement('div');
        overlay.className = 'a2ui-modal-overlay';
        const closeModal = () => {
          block.modalState[key] = false;
          a2uiRerender(block);
        };
        overlay.addEventListener('click', closeModal);
        overlay.addEventListener('keydown', (e) => {
          if (e.key !== 'Escape') return;
          e.preventDefault();
          e.stopPropagation();
          closeModal();
        });
        const panel = document.createElement('div');
        panel.className = 'a2ui-modal-panel';
        panel.setAttribute('role', 'dialog');
        panel.setAttribute('aria-modal', 'true');
        panel.setAttribute('aria-label', 'Dialog');
        panel.tabIndex = -1;
        panel.addEventListener('click', (e) => e.stopPropagation());
        const close = document.createElement('button');
        close.type = 'button';
        close.className = 'a2ui-modal-close';
        close.setAttribute('aria-label', 'Close');
        close.textContent = '×';
        close.addEventListener('click', closeModal);
        panel.appendChild(close);
        if (contentDef) panel.appendChild(a2uiRenderNode(block, contentDef, scope));
        else panel.appendChild(a2uiFailureControl(block, 'Modal ' + (def.id || '(unnamed)') + ' references missing content.'));
        overlay.appendChild(panel);
        wrap.appendChild(overlay);
        if (block.modalNeedsFocus[key]) {
          block.modalNeedsFocus[key] = false;
          requestAnimationFrame(() => {
            if (!panel.isConnected) return;
            const initial = panel.querySelector(
              'input:not([disabled]), textarea:not([disabled]), select:not([disabled]), button:not(.a2ui-modal-close):not([disabled])'
            ) || close;
            initial.focus({ preventScroll: true });
          });
        }
      }
      return wrap;
    }
    return a2uiFailureControl(block, 'Unsupported component ' + (type || '(missing type)') + '.');
  }

  // Focus survival across a full surface rebuild. Anchors on the owning
  // component's id rather than the element itself, which is gone by then.
  const A2UI_CONTROLS = 'input, textarea, select, button';
  // The user answered, by a button or in words: the card closes, with a popup
  // the answer was given in, and is locked until the agent has worked on it.
  function a2uiAnswered(block) {
    block.closed = 'answered';
    block.resolved = true;
    block.modalState = {};
    a2uiRerender(block);
    // Mark the SESSION busy too — the agent is about to process the answer
    // and may take time. Without this the input box stays enabled, no
    // thinking indicator shows, and the stop button is missing. Same UX as
    // a typed prompt.
    const s = sessions.get(block.sid);
    if (s) {
      s.busy = true;
      window.__setThinking(s.sid, true);
    }
  }

  function captureA2uiFocus(body) {
    const act = document.activeElement;
    if (!act || !body.contains(act)) return null;
    const holder = act.closest('[data-a2ui-id]');
    if (!holder) return null;
    // A component can hold several controls (tabs, choices): remember which.
    const nth = Array.from(holder.querySelectorAll(A2UI_CONTROLS)).indexOf(act);
    const out = { id: holder.dataset.a2uiId, nth, scroll: act.scrollTop || 0, start: null, end: null };
    // selectionStart throws on input types that don't support selection
    // (number, email, …), so it's guarded rather than feature-detected.
    try { out.start = act.selectionStart; out.end = act.selectionEnd; } catch (e) {}
    return out;
  }

  function restoreA2uiFocus(body, restore) {
    if (!restore) return;
    const holder = Array.from(body.querySelectorAll('[data-a2ui-id]'))
      .find(el => el.dataset.a2uiId === String(restore.id));
    const el = holder && (holder.matches(A2UI_CONTROLS) ? holder
      : holder.querySelectorAll(A2UI_CONTROLS)[Math.max(restore.nth, 0)] || holder.querySelector(A2UI_CONTROLS));
    if (!el) return;
    // preventScroll: refocusing must not yank the chat viewport around while
    // the user is mid-sentence.
    el.focus({ preventScroll: true });
    if (restore.scroll) el.scrollTop = restore.scroll;
    if (restore.start != null && typeof el.setSelectionRange === 'function') {
      try { el.setSelectionRange(restore.start, restore.end); } catch (e) {}
    }
  }

  // ── Cards that wait for the user ──────────────────────────────────────
  // What a record leaves a card as: 'answered', 'skipped', or null while it is
  // open. New components or a new wait ask again; a data update alone does not.
  function a2uiClosedAfter(closed, payload) {
    if (payload.status === 'skipped') return 'skipped';
    if (payload.status && payload.status !== 'pending') return 'answered';
    const asks = (payload.await_events || []).length > 0
      || (payload.messages || []).some(m => m && (m.createSurface || m.updateComponents));
    return asks ? null : closed;
  }

  // Index of the oldest log record whose card still waits, so that a replay
  // mounts that far back. The log's length when none does.
  function a2uiOldestWaiting(s) {
    const cards = new Map();
    s.log.forEach((rec, at) => {
      const messages = rec.role === 'ui' && rec.a2ui && rec.a2ui.messages;
      if (!Array.isArray(messages) || messages.some(m => !m || m.version !== '1.0')) return;
      const id = a2uiSniffSurfaceId(rec.a2ui);
      if (id == null) return;
      const card = cards.get(id) || { surfaceId: id, componentsMap: new Map(), dataModel: {}, closed: null, version: 0 };
      cards.set(id, card);
      card.at = at;
      card.closed = a2uiClosedAfter(card.closed, rec.a2ui);
      // A copy: updates write into the data model, which here is the log's own.
      a2uiApplyMessages(card, JSON.parse(JSON.stringify(messages)));
    });
    const waiting = Array.from(cards.values()).filter(a2uiWaits).map(card => card.at);
    a2uiDrainErrors(); // The card's own paint reports them.
    return Math.min(s.log.length, ...waiting);
  }

  // The waiting cards of a chat, the newest first.
  function waitingCards(s) {
    return Array.from(a2uiBlocks.values())
      .filter(block => block.sid === s.sid && block.pointer)
      .sort((a, b) => b.pointer.dataset.logIndex - a.pointer.dataset.logIndex);
  }

  function renderWaiting() {
    const cards = active ? waitingCards(active) : [];
    waitingEl.hidden = !cards.length;
    if (!cards.length) {
      waitingCard.replaceChildren();
      if (active) { active.askShown = null; active.askPlace = 0; }
      return;
    }
    let at = cards.indexOf(active.askShown);
    if (at < 0) at = Math.min(active.askPlace, cards.length - 1);
    active.askShown = cards[at];
    active.askPlace = at;
    waitingEl.classList.toggle('single', cards.length === 1);
    const count = (at + 1) + ' of ' + cards.length;
    if (waitingCount.textContent !== count) waitingCount.textContent = count;
    // Only a different card is put in: moving one drops its focus and scroll.
    const wrap = a2uiBubbleByFile.get(cards[at].fileId);
    if (waitingCard.firstChild !== wrap) {
      waitingCard.replaceChildren(wrap);
      waitingCard.scrollTop = 0;
    }
    scrollToBottom(); // The chat got shorter: keep a reader at its end there.
  }

  function showWaiting(block) {
    active.askShown = block;
    renderWaiting();
  }

  // Filling in a field or reading a popup: another card must not take its place.
  function usingWaiting() {
    const at = document.activeElement;
    return (at !== waitingEl && waitingEl.contains(at)) || !!waitingEl.querySelector('.a2ui-modal-overlay');
  }

  function stepWaiting(by) {
    const cards = waitingCards(active);
    showWaiting(cards[(cards.indexOf(active.askShown) + by + cards.length) % cards.length]);
  }
  document.getElementById('waiting-prev').addEventListener('click', () => stepWaiting(-1));
  document.getElementById('waiting-next').addEventListener('click', () => stepWaiting(1));

  // Closed without an answer. A `render_ui` call waiting on the card returns;
  // otherwise it starts no turn, and the agent hears of it with the next prompt.
  document.getElementById('waiting-skip').addEventListener('click', () => {
    const block = active.askShown;
    window.ipc.postMessage(JSON.stringify({
      type: 'a2ui_skip', file_id: block.pollFileId || block.fileId, sid: block.sid,
    }));
    block.closed = 'skipped';
    block.modalState = {};
    a2uiRerender(block);
  });

  // The card this chat's own turn is blocked on; the one in front if several.
  function a2uiHoldingTurn(s) {
    const holding = waitingCards(s).filter(block => block.pollFileId && block.holdsTurn);
    return holding.includes(s.askShown) ? s.askShown : holding[0];
  }

  function a2uiReply(s, block, text) {
    appendMessage(s, 'user', text);
    window.ipc.postMessage(JSON.stringify({ type: 'a2ui_reply', file_id: block.pollFileId, sid: s.sid, text }));
    a2uiAnswered(block);
  }

  // Puts a card where it belongs: above the message box while it waits, with a
  // line holding its place in the chat; in the chat otherwise.
  function a2uiPlace(block, wrap) {
    const waits = a2uiWaits(block);
    if (waits && !block.pointer) {
      const pointer = document.createElement('button');
      pointer.type = 'button';
      pointer.className = 'ask-pointer';
      pointer.dataset.logIndex = wrap.dataset.logIndex;
      pointer.append('Waiting for your answer: ', document.createElement('span'));
      pointer.addEventListener('click', () => {
        showWaiting(block);
        waitingEl.focus();
      });
      wrap.replaceWith(pointer);
      block.pointer = pointer;
    } else if (!waits && block.pointer) {
      wrap.dataset.logIndex = block.pointer.dataset.logIndex;
      block.pointer.replaceWith(wrap);
      block.pointer = null;
    }
    if (block.pointer) {
      const text = Array.from(wrap.querySelectorAll('.a2ui-text'), el => el.textContent.trim()).find(Boolean) || 'Card';
      block.pointer.lastChild.textContent = text.split('\n')[0];
    }
  }

  function a2uiRerender(block) {
    const wrap = a2uiBubbleByFile.get(block.fileId);
    if (!wrap) return;
    // deleteSurface → remove the bubble entirely and drop from all indices.
    if (block.deleted) {
      (block.pointer || wrap).remove();
      a2uiBubbleByFile.delete(block.fileId);
      a2uiBlocks.delete(block.fileId);
      if (block.surfaceId != null && block.sid != null) {
        a2uiSurfaceIndex.delete(a2uiSurfaceKey(block.sid, block.surfaceId));
      }
      const s = sessions.get(block.sid);
      if (s && s.sid === activeSid) { renderWaiting(); updateWelcome(); scrollToBottom(); }
      return;
    }
    const focusWasInside = waitingEl.contains(document.activeElement);
    wrap.classList.toggle('resolved', !!block.resolved);
    // `surfaceId` is debugging detail, so it goes on the tooltip rather than
    // into a strip of chrome above every card.
    if (block.surfaceId) wrap.title = block.surfaceId;
    const body = wrap.querySelector('.a2ui-body');
    if (body) {
      const rootDef = block.componentsMap.get('root');
      if (rootDef) {
        // Agent envelopes and structural actions rebuild the surface. Local
        // field edits take the incremental a2uiRefreshBoundOutputs path, so
        // this focus restoration is only for genuine structural replacement.
        const restore = captureA2uiFocus(body);
        body.innerHTML = '';
        body.appendChild(a2uiRenderNode(block, rootDef, a2uiRootScope(block)));
        restoreA2uiFocus(body, restore);
        // A closed card is a record of what was asked. Its links, tabs and
        // popups keep working.
        if (block.closed) {
          for (const el of body.querySelectorAll('input, textarea, select, .a2ui-chip, [data-answers]')) el.disabled = true;
        }
      } else if (body.childNodes.length === 0) {
        // Only render the empty placeholder if this bubble has never had a
        // root. Once we've shown something useful we KEEP it on screen even
        // if a later envelope wipes components without replacing them —
        // otherwise the surface looks "stuck" between updates.
        const empty = document.createElement('div');
        empty.className = 'a2ui-loading';
        empty.textContent = 'Loading…';
        body.appendChild(empty);
      }
      // else: keep last good render visible.
    }
    a2uiReportEvaluationErrors(block);
    // No resolved-state DOM mutation: the surface is only transiently locked
    // ("Processing…" overlay via CSS, pointer-events suppressed). The next
    // envelope from the agent lifts the lock; deleteSurface tears it down.
    const stale = wrap.querySelector('.a2ui-resolved-note');
    if (stale) stale.remove();
    if (block.closed === 'skipped') {
      const note = document.createElement('div');
      note.className = 'a2ui-resolved-note';
      note.textContent = 'You skipped this.';
      wrap.querySelector('.msg-bubble').appendChild(note);
    }
    a2uiPlace(block, wrap);
    if (block.sid !== activeSid) return;
    renderWaiting();
    // The pressed button left with its card: go on to the next one, or back to
    // the message box.
    if (focusWasInside && !waitingEl.contains(document.activeElement)) (waitingEl.hidden ? input : waitingEl).focus();
  }

  function a2uiEnsureBlock(sid, fileId, ts) {
    let block = a2uiBlocks.get(fileId);
    if (block) return block;
    const s = sessions.get(sid);
    if (!s) return null;
    // ts (ms since epoch) is the bubble's chronological anchor — used for
    // the time label. Caller passes the persisted creation time on replay;
    // live emissions pass null/undefined and we use current time.
    const displayDate = (typeof ts === 'number' && ts > 0) ? new Date(ts) : new Date();
    block = {
      fileId,
      sid,
      surfaceId: null,
      catalogId: null,
      componentsMap: new Map(),
      dataModel: {},
      // v1.0 `sendDataModel`, default false — see a2uiApplyMessages.
      sendDataModel: false,
      resolved: false,
      // How the user closed the card: 'answered', 'skipped', or null while it
      // is open. Unlike `resolved`, which locks it only while the agent works.
      closed: null,
      // The line in the chat that stands in for the card while it waits above
      // the message box; null while the card itself is in the chat.
      pointer: null,
      // The fileId of the envelope a render_ui call is waiting on, used as the
      // preferred key when reporting a click. `null` after replay, after a
      // fire-and-forget update, or once the call completed — the click then
      // reports this block's own fileId and Rust resolves or forwards it.
      pollFileId: null,
      // That call blocks this chat's own turn, not some other agent's.
      holdsTurn: false,
      // True once a live agent produced an envelope for this block (sticky).
      // Only affects whether a terminal envelope locks the card — click
      // routing no longer depends on it.
      live: false,
      resolutionLabel: null,
      version: 0,
    };
    a2uiBlocks.set(fileId, block);

    const wrap = document.createElement('div');
    wrap.className = 'msg ui a2ui-block';
    const label = document.createElement('div');
    label.className = 'msg-label';
    const who = document.createElement('span');
    who.className = 'msg-who';
    who.textContent = 'UI';
    const time = document.createElement('span');
    time.className = 'msg-time';
    time.textContent = fmtTime(displayDate);
    label.appendChild(who);
    label.appendChild(time);
    const bubble = document.createElement('div');
    bubble.className = 'msg-bubble';
    const body = document.createElement('div');
    body.className = 'a2ui-body';
    bubble.appendChild(body);
    wrap.appendChild(label);
    wrap.appendChild(bubble);
    mountMsg(s, wrap);
    a2uiBubbleByFile.set(fileId, wrap);
    if (s.sid === activeSid) updateWelcome();
    return block;
  }

  // First paint mounts only the last HISTORY_WINDOW records, and createSurface
  // goes out once per surface. A new block built from an update-only record
  // would miss sendDataModel, components and form values defined earlier, so
  // fold the session log's older records for this surface into it first.
  function a2uiFoldEarlierRecords(block, sid, fileId, surfaceId, payload) {
    const sess = sessions.get(sid);
    if (!sess || surfaceId == null) return;
    const msgs = (payload && payload.messages) || [];
    if (msgs.some(m => m && m.createSurface)) return;
    block.surfaceId = surfaceId;
    const own = sess.log.findIndex(r => r.role === 'ui' && r.text === fileId);
    const earlier = own >= 0 ? sess.log.slice(0, own) : sess.log;
    for (const rec of earlier) {
      if (rec.role !== 'ui' || !rec.a2ui || !Array.isArray(rec.a2ui.messages)) continue;
      const named = rec.a2ui.messages.filter(m => m && m.version === '1.0'
        && a2uiSniffSurfaceId({ messages: [m] }) === surfaceId);
      a2uiApplyMessages(block, named);
      if (named.length) block.closed = a2uiClosedAfter(block.closed, rec.a2ui);
    }
  }

  // Live per-session OAuth cards are not messages: they never enter the chat
  // log, history paging or search. Rust remounts the snapshot on workspace changes.
  const oauthStatusText = {
    pending: 'Sign in to let the assistant continue.',
    launching: 'Opening sign-in…',
    opening: 'Waiting for sign-in…',
    finishing: 'Finishing sign-in…',
    skipping: 'Skipping sign-in…',
    retry: 'Sign-in did not finish. You can try again.',
    connected: 'Connected. The assistant can continue.',
    failed: 'Sign-in failed.',
    cancelled: 'Sign-in skipped or cancelled.',
    expired: 'Sign-in request expired.',
    local_expired: 'Timed out waiting for sign-in.',
  };
  const oauthFinished = new Set(['connected', 'failed', 'cancelled', 'expired', 'local_expired']);
  // How long a finished card shows its outcome before it leaves the chat.
  const OAUTH_OUTCOME_MS = 4000;

  function setOAuthCardStatus(card, status) {
    card.status = status;
    const waiting = status === 'opening';
    const actionable = status === 'pending' || status === 'retry' || waiting;
    const working = status === 'launching' || status === 'skipping';
    const text = oauthStatusText[status];
    if (card.note.textContent !== text) card.note.textContent = text;
    const label = waiting ? 'Reopen sign-in' : 'Sign in';
    if (card.open.textContent !== label) card.open.textContent = label;
    for (const button of [card.open, card.skip]) {
      button.setAttribute('aria-disabled', String(!actionable));
    }
    if (!actionable && !working && card.actions.contains(document.activeElement)) {
      card.note.focus({preventScroll: true});
    }
    card.actions.hidden = !actionable && !working;
  }

  function makeOAuthCard(s, request) {
    const node = document.createElement('div');
    node.className = 'oauth-card';
    node.setAttribute('role', 'group');
    const title = document.createElement('strong');
    title.textContent = 'Sign in to ' + request.server;
    node.setAttribute('aria-label', title.textContent);
    const head = document.createElement('div');
    head.append(title, ' · ' + request.host + (request.via ? ' · Requested by a specialist' : ''));
    const note = document.createElement('div');
    note.className = 'a2ui-text-caption';
    note.setAttribute('role', 'status');
    note.tabIndex = -1;
    const text = document.createElement('div');
    text.className = 'oauth-text';
    text.append(head, note);
    const actions = document.createElement('div');
    actions.className = 'a2ui-row';
    const open = document.createElement('button');
    open.type = 'button';
    open.className = 'a2ui-btn primary';
    const skip = document.createElement('button');
    skip.type = 'button';
    skip.className = 'a2ui-btn default';
    skip.textContent = 'Skip';
    const card = {node, note, actions, open, skip};
    const act = signIn => {
      if (s !== active || s.oauthCards.get(request.id) !== card
          || !['pending', 'opening', 'retry'].includes(card.status)) return;
      setOAuthCardStatus(card, signIn ? 'launching' : 'skipping');
      window.ipc.postMessage(JSON.stringify({type: 'oauth_action', sid: s.sid, id: request.id, open: signIn}));
    };
    open.addEventListener('click', () => act(true));
    skip.addEventListener('click', () => act(false));
    actions.append(open, skip);
    node.append(text, actions);
    s.oauthArea.appendChild(node);
    return card;
  }

  window.__setOAuthCards = function(sid, requests) {
    const s = sessions.get(sid);
    if (!s) return;
    const ids = new Set(requests.map(request => request.id));
    for (const [id, card] of s.oauthCards) {
      if (!ids.has(id)) {
        card.node.remove();
        s.oauthCards.delete(id);
      }
    }
    let added = false;
    for (const request of requests) {
      const finished = oauthFinished.has(request.status);
      let card = s.oauthCards.get(request.id);
      if (!card) {
        // A remount replays finished requests too: only one seen live shows its outcome.
        if (finished) continue;
        card = makeOAuthCard(s, request);
        s.oauthCards.set(request.id, card);
        added = true;
      }
      setOAuthCardStatus(card, request.status);
      if (finished && !card.leaving) {
        card.leaving = setTimeout(() => {
          card.node.remove();
          if (s === active) updateWelcome();
        }, OAUTH_OUTCOME_MS);
      }
    }
    const waiting = requests.some(r => ['pending', 'launching', 'opening', 'skipping', 'retry'].includes(r.status));
    s.tab.toggleAttribute('data-oauth', waiting);
    if (waiting) s.tab.setAttribute('aria-description', 'Sign-in requested');
    else s.tab.removeAttribute('aria-description');
    if (s === active) {
      updateWelcome();
      // Only a new request scrolls: a status change must not pull the reader down.
      if (added) scrollToBottom();
    }
  };

  window.__a2uiUpdate = function(sid, fileId, payload, live, ts) {
    // A2UI v0.9 surface lifecycle:
    //   - Each render_ui call writes a new envelope (new fileId) but may carry
    //     the same `surfaceId`. We key the DOM bubble by surfaceId so updates
    //     and re-renders land on the same bubble.
    //   - A button click resolves THIS envelope's poll; the surface stays alive.
    //   - The next envelope for the same surfaceId clears the in-flight lock.
    //   - deleteSurface tears the bubble down.
    //
    // `live` is the 4th arg: true only when the envelope's parent octomind
    // subprocess is still running this session. Replayed / cross-session /
    // post-restart surfaces are NOT live — no render_ui call is waiting, so
    // clicks have nowhere to land. We render them anyway (history is useful)
    // but suppress clicks with a toast.
    const isLive = live === true;
    // Saved cards from before the 1.0 wire format use bindings this renderer no
    // longer reads. Show a note instead, and keep no block for the card, so a
    // later pending-state push for the same call id finds nothing to revive.
    if (Array.isArray(payload && payload.messages)
        && payload.messages.some(m => m && m.version !== '1.0')) {
      if (a2uiBubbleByFile.has(fileId)) return;
      const stale = a2uiEnsureBlock(sid, fileId, ts);
      if (!stale) return;
      const note = document.createElement('div');
      note.className = 'a2ui-text muted';
      note.textContent = 'This card was made by an older version of Octoweb.';
      a2uiBubbleByFile.get(fileId).querySelector('.a2ui-body').appendChild(note);
      a2uiBlocks.delete(fileId);
      return;
    }
    const newSurfaceId = a2uiSniffSurfaceId(payload);
    // Guard: vacuous envelopes (no surfaceId, no messages, no live block for
    // this fileId) would create an orphan "Loading…" bubble. The agent emits
    // these by mistake (empty probe calls). Drop them on the floor.
    const hasMessages = Array.isArray(payload && payload.messages) && payload.messages.length > 0;
    if (!a2uiBlocks.has(fileId) && newSurfaceId == null && !hasMessages) {
      return;
    }
    const sess = sessions.get(sid);
    const replaying = !!(sess && sess.replaying);
    const logged = sess ? sess.log.findIndex(r => r.role === 'ui' && r.text === fileId) : -1;
    // A surface is one card, at its newest record, which folds in the older
    // ones. Drawing an older record would bring back outdated content, or a
    // card that was deleted since.
    if (replaying && newSurfaceId != null
        && sess.log.slice(logged + 1).some(r => r.role === 'ui' && a2uiSniffSurfaceId(r.a2ui) === newSurfaceId)) {
      return;
    }
    let block = a2uiBlocks.get(fileId);
    const drawn = !!block;
    // A known call without a card of its own: later calls changed or deleted
    // the surface. Its answer locks the card and leaves the content alone.
    if (!block && !replaying && logged >= 0) {
      sess.log[logged].a2ui = { ...sess.log[logged].a2ui, ...payload };
      const newer = a2uiBlocks.get(a2uiSurfaceIndex.get(a2uiSurfaceKey(sid, newSurfaceId)));
      if (newer && newer.pollFileId === fileId) {
        newer.pollFileId = null;
        newer.resolved = newer.live && payload.status === 'resolved';
        newer.closed = a2uiClosedAfter(newer.closed, payload);
        a2uiRerender(newer);
      }
      return;
    }
    if (!block && newSurfaceId != null) {
      const key = a2uiSurfaceKey(sid, newSurfaceId);
      const existingFile = a2uiSurfaceIndex.get(key);
      if (existingFile && a2uiBlocks.has(existingFile)) {
        block = a2uiBlocks.get(existingFile);
        // Rebind: same DOM bubble, new envelope identity.
        a2uiBlocks.delete(existingFile);
        a2uiBlocks.set(fileId, block);
        const wrap = a2uiBubbleByFile.get(existingFile);
        if (wrap) {
          a2uiBubbleByFile.delete(existingFile);
          a2uiBubbleByFile.set(fileId, wrap);
          // A new call on a reused surfaceId is a new question: move the card
          // to where the conversation is now. Updated in place it stays where
          // the surface first appeared, possibly far up the scrollback, and
          // the user never sees it.
          if (sess) {
            mountMsg(sess, block.pointer || wrap);
            const time = wrap.querySelector('.msg-time');
            if (time) time.textContent = fmtTime((typeof ts === 'number' && ts > 0) ? new Date(ts) : new Date());
          }
        }
        block.fileId = fileId;
      }
    }
    if (!block) {
      block = a2uiEnsureBlock(sid, fileId, ts);
      if (!block) return;
      a2uiFoldEarlierRecords(block, sid, fileId, newSurfaceId, payload);
    }
    // `live` is sticky-on: once we've seen a live envelope for this block
    // (or a same-surfaceId block we just rebound from), the surface is
    // wired into a running agent and clicks can resolve normally. Replays
    // and ghosts never flip it on.
    if (isLive) block.live = true;
    // pollFileId tracks which envelope render_ui is currently waiting on for a
    // click. Set when an envelope arrives with non-empty await_events and
    // pending status. Cleared below if THIS envelope is the active poll AND
    // it just transitioned to a terminal status.
    const awaiting = Array.isArray(payload.await_events) && payload.await_events.length > 0;
    const incomingStatusEarly = payload && payload.status;
    const isPendingEarly = !incomingStatusEarly || incomingStatusEarly === 'pending';
    if (awaiting && isPendingEarly && isLive) {
      block.pollFileId = fileId;
      block.holdsTurn = payload.holds_turn === true;
    }
    // Pin surfaceId on the block BEFORE applying messages — a deleteSurface
    // that lands on a fresh (never-seen-createSurface) block must still match
    // its target by surfaceId. Same goes for updateComponents/DataModel that
    // arrive in isolated envelopes.
    if (newSurfaceId != null) {
      block.surfaceId = newSurfaceId;
      a2uiSurfaceIndex.set(a2uiSurfaceKey(sid, newSurfaceId), fileId);
    }
    // Resolved-state logic differs for live vs ghost:
    //   LIVE: "resolved" means the render_ui call is mid-flight after a click;
    //         we lock the bubble into "Processing…" until the next envelope.
    //   GHOST: "resolved" is the frozen end-state of a prior session — there
    //          IS no next envelope coming. Locking ghosts blocks the
    //          replay-event click path. So we never lock ghosts.
    const incomingStatus = payload && payload.status;
    const isTerminal = incomingStatus === 'resolved'
                    || incomingStatus === 'expired'
                    || incomingStatus === 'cancelled'
                    || incomingStatus === 'skipped';
    if (!isTerminal) {
      block.resolved = false;
    }
    block.closed = a2uiClosedAfter(block.closed, payload);
    // The end of a call changes only the card's state. Its messages are on the
    // card already, and applying them again would empty a form the user filled in.
    if (!isTerminal || !drawn) a2uiApplyMessages(block, payload.messages || []);
    if (isTerminal && block.live) {
      block.resolved = incomingStatus !== 'skipped';
    } else if (isTerminal) {
      // Ghost surface arriving with terminal status — keep clickable.
      block.resolved = false;
    }
    // If THIS envelope's poll just exhausted (transitioned to terminal),
    // clear the hint; the next click reports the block's own fileId instead.
    if (isTerminal && block.pollFileId === fileId) {
      block.pollFileId = null;
    }
    a2uiRerender(block);
    // Mirror Rust's `upsert_a2ui_msg`: one log record per call id, updated in
    // place, so a surface is searchable and survives a window re-render.
    if (sess && !replaying) {
      // A push that only marks a card live again carries no messages.
      if (logged >= 0) sess.log[logged].a2ui = { ...sess.log[logged].a2ui, ...payload };
      else sess.log.push({ role: 'ui', text: fileId, ts: Date.now(), a2ui: payload });
      // A new call brings its card to the user, also one who scrolled up; a
      // chat in the background opens on it. After the render: a scroll before
      // it stops above a card that was still empty.
      if (logged < 0 && !block.deleted) {
        if (block.pointer) {
          // It stands above the message box, wherever the chat is scrolled.
          if (sid !== activeSid) sess.askShown = block;
          else if (!usingWaiting()) showWaiting(block);
        } else if (sid === activeSid) scrollToBottom(true);
        else sess.atBottom = true;
      }
    }
  };

  // Legacy hook — kept for any callers still posting a separate "resolved"
  // event. Equivalent to flipping the in-flight lock on and clearing the
  // active poll for this fileId.
  window.__a2uiResolved = function(sid, fileId, payload) {
    const block = a2uiBlocks.get(fileId);
    if (!block) return;
    if (block.live) block.resolved = true;
    if (block.pollFileId === fileId) block.pollFileId = null;
    a2uiRerender(block);
  };

  // ── Inject prompt (from Rust "Ask AI") ───────────────────────────────
  window.__injectPrompt = function(text) {
    send(text); // Explicit Ask AI actions do not consume the user's draft.
  };

</script>
</body>
</html>"#.replace("/*@@THEME@@*/", crate::theme::CSS)
        .replace("/* A2UI_CORE_JS */", crate::a2ui_js::CORE)
        .replace("/* SPECIALIST_JS */", include_str!("specialist.js"))
        .replace("/* TOOL_DETAIL_JS */", include_str!("tool_detail.js"))
        .replace("/* PROMPT_HISTORY_JS */", prompt_history_js)
        .replace("/* KEYBINDINGS_JSON */", &keybindings_json)
        .replace("/* MAX_SESSIONS */", &crate::MAX_SESSIONS.to_string())
        .replace(
            "/* MAX_PROMPT_HISTORY */",
            &max_ai_prompt_history.to_string(),
        )
        .replace("/* ACCOUNT_EXPANDED */", &account_expanded.to_string())
        .replace("/* ICON_OCTOPUS_BRAND */", crate::icons::OCTOPUS_BRAND)
        .replace("/* ICON_CHECK */", crate::icons::CHECK)
        .replace("/* ICON_CHECK_CIRCLE */", crate::icons::CHECK_CIRCLE)
        .replace("/* ICON_X_CIRCLE */", crate::icons::X_CIRCLE)
}

/// An external MCP caller has no sidebar turn to finish. Release its click lock
/// only if the displayed chat is idle; otherwise Done or BackgroundDone owns it.
pub fn after_a2ui_answer(sid: u64, caller_sid: Option<u64>, turn_active: bool) -> Option<String> {
	(caller_sid != Some(sid) && !turn_active)
		.then(|| format!("window.__setThinking && window.__setThinking({sid},false)"))
}

#[cfg(test)]
mod tests {
	/// The sidebar is one long inline script assembled from several Rust
	/// consts. A syntax error anywhere in it kills the whole panel at runtime
	/// with nothing in the build to warn you, so parse it here instead.
	#[test]
	fn the_inline_script_parses() {
		let html = super::html(50, false);
		let open = html.find("<script>").expect("inline script");
		let start = open + "<script>".len();
		let end = start + html[start..].find("</script>").expect("script close");
		let Some(out) = crate::a2ui_js::run_node("sidebar", &html[start..end], &["--check"]) else {
			return;
		};
		assert!(
			out.status.success(),
			"sidebar script does not parse:\n{}",
			String::from_utf8_lossy(&out.stderr),
		);
	}

	#[test]
	fn workspace_movie_link_is_a_button_not_an_inert_label() {
		let html = super::html(50, false);
		let renderer = &html[html.find("function isLocalMovie(").unwrap()..html.find("// ── DOM refs").unwrap()];
		let escape = &html[html.find("function escapeHtml(").unwrap()
			..html
				.find("messagesHost.addEventListener('click', e => {\n    const button")
				.unwrap()];
		let script = format!(
			r#"
			const marked = require({lib}), assert = require('node:assert/strict');
			{escape}
			{renderer}
			const render = target => marked.parse('▶ **[Play the finished demo](' + target + ')**');
			for (const target of ['/workspace/demo.mp4','./render/cut.MOV','file:///workspace/a%20b.m4v']) {{
				assert.match(render(target), /<button [^>]*class="play-video"[^>]*>Play the finished demo<\/button>/);
			}}
			for (const target of ['/workspace/.env','javascript:demo.mp4','data:video.mp4','//server/demo.mp4']) {{
				assert.doesNotMatch(render(target), /<(button|a)\b/);
			}}
			assert.match(render('https://example.com/guide'), /<a href=/);
		"#,
			lib = serde_json::to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/lib/marked.min.js")).unwrap()
		);
		if let Some(out) = crate::a2ui_js::run_node("movie-link", &script, &[]) {
			assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		}
	}

	/// The tool-detail renderer, spliced from `tool_detail.js`: the `code` step
	/// as today's server sends it, the same step with the calls its script made,
	/// and the generic card every other tool keeps — live and restored alike.
	#[test]
	fn code_step_detail_renders_the_same_live_and_restored() {
		let html = super::html(50, false);
		assert!(!html.contains("/* TOOL_DETAIL_JS */"), "marker not replaced");
		let source = format!(
			"{}\ncheckToolDetail({});",
			include_str!("tool_detail_test.js"),
			serde_json::to_string(&html).unwrap(),
		);
		let Some(out) = crate::a2ui_js::run_node("tool_detail", &source, &[]) else {
			return;
		};
		assert!(
			out.status.success(),
			"tool detail failed:\n{}",
			String::from_utf8_lossy(&out.stderr)
		);
	}

	#[test]
	fn tap_run_log_lives_in_its_tap_step() {
		let source = format!(
			"{}\ncheckSpecialist({}, {});",
			include_str!("specialist_test.js"),
			serde_json::to_string(&super::html(50, false)).unwrap(),
			serde_json::to_string(include_str!("specialist.js")).unwrap(),
		);
		let Some(out) = crate::a2ui_js::run_node("specialist", &source, &[]) else {
			return;
		};
		assert!(
			out.status.success(),
			"specialist UI failed:\n{}",
			String::from_utf8_lossy(&out.stderr)
		);
	}

	#[test]
	fn specialist_deltas_trim_and_evict_without_rebuilding() {
		let source = format!(
			"{}\ncheckSpecialistDeltas({}, {});",
			include_str!("specialist_test.js"),
			serde_json::to_string(&super::html(50, false)).unwrap(),
			serde_json::to_string(include_str!("specialist.js")).unwrap()
		);
		let Some(out) = crate::a2ui_js::run_node("specialist_deltas", &source, &[]) else {
			return;
		};
		assert!(
			out.status.success(),
			"specialist deltas failed:\n{}",
			String::from_utf8_lossy(&out.stderr)
		);
	}

	/// What the agent runtime writes for the model (a background job's output, a
	/// monitor's batch, a skill, a validator's verdict) shows as a folded card
	/// without its wrapper; what was written to be read stays a bubble.
	#[test]
	fn runtime_messages_fold_into_cards() {
		let source = format!(
			"{}\ncheckInjected({});",
			include_str!("specialist_test.js"),
			serde_json::to_string(&super::html(50, false)).unwrap(),
		);
		let Some(out) = crate::a2ui_js::run_node("injected", &source, &[]) else {
			return;
		};
		assert!(
			out.status.success(),
			"injected messages failed:\n{}",
			String::from_utf8_lossy(&out.stderr)
		);
	}

	/// Answering in a popup closes it: it covers the sidebar, and the card under
	/// it locks until the agent replies. A button that only opens a link is not
	/// an answer and leaves it open.
	#[test]
	fn an_answer_given_in_a_popup_closes_it() {
		let html = super::html(50, false);
		let from = html.find("const A2UI_BUTTON_VARIANTS").unwrap();
		let renderer = &html[from..from + html[from..].find("function captureA2uiFocus(").unwrap()];
		let script = format!(
			r##"
			const assert = require('node:assert/strict');
			class Element {{
				constructor() {{
					this.nodeType = 1; this.children = []; this.dataset = {{}}; this.style = {{}};
					this.listeners = []; this.className = '';
				}}
				appendChild(child) {{ this.children.push(child); child.parent = this; }}
				addEventListener(type, run, capture) {{ if (type === 'click') this.listeners.push({{ run, capture: !!capture }}); }}
				setAttribute() {{}}
				removeAttribute() {{}}
				closest() {{ return this; }}
				contains(el) {{ for (; el; el = el.parent) if (el === this) return true; return false; }}
				all() {{ return [this, ...this.children.flatMap(child => child.all())]; }}
				click() {{
					const path = [];
					for (let el = this; el; el = el.parent) path.push(el);
					let stopped = false;
					const event = {{ target: this, stopPropagation() {{ stopped = true; }} }};
					const fire = (el, capture) => !stopped && el.listeners.forEach(l => l.capture === capture && l.run(event));
					[...path].reverse().forEach(el => fire(el, true));
					path.forEach(el => fire(el, false));
				}}
			}}
			const sent = [], sessions = new Map();
			const document = {{ createElement: () => new Element() }};
			const window = {{ ipc: {{ postMessage: json => sent.push(JSON.parse(json)) }} }};
			const requestAnimationFrame = () => {{}};
			const renderMd = text => text;
			{core}
			{renderer}
			let root;
			function a2uiRerender(block) {{
				root = new Element();
				root.appendChild(a2uiRenderNode(block, block.componentsMap.get('root'), {{ root: {{}}, local: null, modelPath: null }}));
			}}
			const text = id => ({{ id, component: 'Text', text: id }});
			const button = (id, action) => ({{ id, component: 'Button', child: 'label', action }});
			const block = {{ sid: 1, fileId: 'f', surfaceId: 's', dataModel: {{}}, componentsMap: new Map([
				{{ id: 'root', component: 'Modal', trigger: 'open', content: 'body' }},
				button('open', {{ event: {{ name: 'open' }} }}),
				{{ id: 'body', component: 'Column', children: ['link', 'draft'] }},
				button('link', {{ functionCall: {{ '@call': 'openUrl', args: {{ url: 'https://example.com/' }} }} }}),
				button('draft', {{ event: {{ name: 'draft' }} }}),
				text('label'),
			].map(def => [def.id, def])) }};
			const click = id => root.all().find(el => el.dataset.a2uiId === id).click();
			const isOpen = () => root.all().some(el => el.className === 'a2ui-modal-overlay');

			a2uiRerender(block);
			assert.equal(isOpen(), false);
			click('open');
			assert.equal(isOpen(), true);
			click('link');
			assert.equal(isOpen(), true, 'a link is not an answer');
			click('draft');
			assert.equal(isOpen(), false, 'the answer closes the popup');
			assert.equal(block.resolved, true);
			assert.deepEqual(sent.map(m => m.action ? m.action.name : m.type), ['a2ui_open_url', 'draft']);

			// The agent replied: the card unlocks, and the popup opens only on a click.
			block.resolved = false;
			a2uiRerender(block);
			assert.equal(isOpen(), false);
			click('open');
			assert.equal(isOpen(), true);
		"##,
			core = crate::a2ui_js::CORE,
		);
		if let Some(out) = crate::a2ui_js::run_node("a2ui-popup", &script, &[]) {
			assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		}
	}

	/// The A2UI core is spliced in by marker; a renamed marker would silently
	/// ship a sidebar with no renderer in it.
	#[test]
	fn the_a2ui_core_is_injected() {
		let html = super::html(50, false);
		assert!(!html.contains("/* A2UI_CORE_JS */"), "marker not replaced");
		assert!(html.contains("function a2uiResolveValue"), "core missing");
	}
}
