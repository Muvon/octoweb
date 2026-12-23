/// Returns the HTML for the inline AI edit modal (⌘⇧E).
/// Frosted-glass pill that floats at cursor position, auto-expands with input.
/// Features: prompt history (Ctrl+P/N), reverse search (Ctrl+R), ghost autocomplete (Ctrl+E).
/// IPC messages: inline_edit_submit, inline_edit_close, inline_edit_resize.
pub fn html() -> String {
	let prompt_history_js = crate::prompt_history_js::prompt_history_js();
	r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<style>
/*@@THEME@@*/
  *, *::before, *::after { box-sizing: border-box; margin: 0; padding: 0; }

  html, body {
    width: 100%; height: 100%;
    background: transparent;
    overflow: hidden;
    -webkit-font-smoothing: antialiased;
    font-family: var(--font-text);
    -webkit-user-select: none; user-select: none;
  }

  #bar {
    position: fixed;
    top: 4px;
    left: 4px;
    right: 4px;
    display: flex;
    align-items: flex-start;
    gap: 1px;
    min-height: 30px;
    padding: 4px 3px 4px 10px;
    border-radius: var(--r-card);
    animation: editIn var(--t-pop) var(--spring);
  }

  @keyframes editIn {
    from { opacity: 0; transform: translateY(-4px) scale(0.97); }
    to { opacity: 1; transform: none; }
  }

  #ghost-wrap {
    position: relative;
    flex: 1;
    min-height: 22px;
    background: var(--fill);
    border-radius: var(--r-capsule);
    transition: background var(--t-fast) var(--ease);
  }
  #ghost-wrap:hover { background: var(--fill-hover); }
  #ghost-wrap:focus-within { background: var(--fill-press); }
  #ghost-wrap.multiline,
  #ghost-wrap.multiline #input { border-radius: var(--r-ctl); }

  #input {
    width: 100%;
    min-height: 22px;
    max-height: 120px;
    border: none;
    outline: none;
    background: transparent;
    border-radius: var(--r-capsule);
    font-size: 13px;
    line-height: 18px;
    letter-spacing: -0.01em;
    color: var(--label);
    font-family: inherit;
    resize: none;
    overflow-y: auto;
    padding: 2px 8px;
    position: relative;
    z-index: 1;
  }
  #input::placeholder { color: var(--label-2); }
  #input:disabled { opacity: 0.5; }

  #ghost {
    position: absolute;
    top: 0; left: 0; right: 0;
    min-height: 22px;
    font-size: 13px;
    line-height: 18px;
    letter-spacing: -0.01em;
    font-family: inherit;
    color: var(--label-2);
    pointer-events: none;
    padding: 2px 8px;
    white-space: pre-wrap;
    word-wrap: break-word;
    overflow: hidden;
    z-index: 0;
  }

  .controls {
    display: flex;
    align-items: center;
    gap: 1px;
    flex-shrink: 0;
    padding-top: 1px;
  }

  .sep {
    width: 0.5px;
    height: 16px;
    background: var(--hairline);
    margin: 0 2px;
    flex-shrink: 0;
  }

  #spinner {
    display: none;
    width: 14px;
    height: 14px;
    border: 1.5px solid transparent;
    border-top-color: var(--label-2);
    border-radius: 50%;
    animation: spin 0.6s linear infinite;
    flex-shrink: 0;
    margin: 0 4px;
  }
  #spinner.active { display: block; }

  #working {
    display: none;
    flex-shrink: 0;
    padding: 0 4px;
    font-size: 13px;
    color: var(--label-2);
  }

  @keyframes spin { to { transform: rotate(360deg); } }

  #error-msg {
    display: none;
    font-size: 11px;
    color: var(--err);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 200px;
    padding: 0 4px;
  }

  #apply {
    min-width: 52px;
    padding: 0 10px;
    background: var(--accent);
    color: var(--on-accent);
    font-size: 13px;
  }
  #apply:hover { background: color-mix(in srgb, var(--accent) 90%, var(--fill-hover)); color: var(--on-accent); }
  #apply:disabled { opacity: 0.55; cursor: default; }

  button {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 24px; height: 24px;
    border: none;
    background: var(--fill);
    border-radius: var(--r-capsule);
    cursor: pointer;
    color: var(--label-2);
    padding: 0 5px;
    gap: 3px;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease), transform var(--t-fast) var(--ease);
  }
  button:hover { background: var(--fill-hover); color: var(--label); }
  button:active { background: var(--fill-press); transform: scale(0.96); }

  button svg {
    width: 9px; height: 9px;
    stroke: currentColor;
    fill: none;
    stroke-width: 2.2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  @media (prefers-reduced-motion: reduce) {
    #bar { animation: none; }
    #spinner.active { display: none; }
    #working.active { display: block; }
  }
</style>
</head>
<body>
<div id="bar" class="glass-panel">
  <div id="ghost-wrap">
    <textarea id="input" rows="1" placeholder="How should I edit this?" autocomplete="off" spellcheck="false"></textarea>
    <div id="ghost" aria-hidden="true"></div>
  </div>
  <div class="controls">
    <div id="spinner" role="status" aria-label="Working"></div>
    <span id="working" role="status">Working…</span>
    <span id="error-msg" role="status" aria-live="polite"></span>
    <button id="apply" type="button">Apply</button>
    <div class="sep"></div>
    <button id="hide" title="Hide (keep processing)" style="display:none">
      <svg viewBox="0 0 10 10"><polyline points="1,4 5,8 9,4"/></svg>
    </button>
    <button id="close" title="Cancel (Esc)">
      <svg viewBox="0 0 10 10"><line x1="2" y1="2" x2="8" y2="8"/><line x1="8" y1="2" x2="2" y2="8"/></svg>
      <span class="kbd">esc</span>
    </button>
  </div>
</div>
<script>
(function() {
  var input = document.getElementById('input');
  var spinner = document.getElementById('spinner');
  var working = document.getElementById('working');
  var errorMsg = document.getElementById('error-msg');
  var bar = document.getElementById('bar');
  var hideBtn = document.getElementById('hide');
  var applyBtn = document.getElementById('apply');
  var ghost = document.getElementById('ghost');
  var lastH = 0;

  function ipc(msg) {
    window.ipc.postMessage(JSON.stringify(msg));
  }

  hideBtn.addEventListener('click', function() {
    ipc({ type: 'inline_edit_hide' });
  });

  function autoResize() {
    input.style.height = '22px';
    var contentHeight = input.scrollHeight;
    input.style.height = Math.min(contentHeight, 120) + 'px';
    document.getElementById('ghost-wrap').classList.toggle('multiline', contentHeight > 22);
    var h = bar.offsetHeight + 8;
    if (h !== lastH) {
      lastH = h;
      ipc({ type: 'inline_edit_resize', height: h });
    }
  }

  // ── Prompt history (shared module) ──────────────────────────────────────
  /* PROMPT_HISTORY_JS */
  var _ph = createPromptHistory(input, ghost, 'How should I edit this?', autoResize);

  function submit() {
    var prompt = input.value.trim();
    if (!prompt || input.disabled) return;
    ipc({ type: 'inline_edit_submit', prompt: prompt });
  }

  // ── Keyboard handler (non-history keys) ─────────────────────────────────
  input.addEventListener('keydown', function(e) {
    // An input method takes Enter and Escape for its own candidates (229: Safari
    // ends the composition before the Enter that confirmed it).
    if (e.isComposing || e.keyCode === 229) return;
    if (_ph.isInSearchMode()) return;
    if (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && (e.key === 'j' || e.key === 'J' || e.code === 'KeyJ')) {
      // Ctrl+J → newline (mirrors Shift+Enter via the same WKWebView path)
      e.preventDefault();
      document.execCommand('insertText', false, '\n');
      // Trailing "\n" doesn't expand scrollHeight, so caret can fall off the
      // clipped textarea — keep it visible the same way Shift+Enter does.
      input.scrollTop = input.scrollHeight;
    } else if (e.key === 'Enter' && !e.shiftKey && input.value.trim()) {
      e.preventDefault();
      submit();
    }
  });

  // On the document, not the input: that is disabled while the AI works, which
  // is when Escape cancels.
  document.addEventListener('keydown', function(e) {
    if (e.key !== 'Escape' || e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
    if (_ph.isInSearchMode()) return;
    e.preventDefault();
    ipc({ type: 'inline_edit_close' });
  });

  applyBtn.addEventListener('click', submit);

  document.getElementById('close').addEventListener('click', function() {
    ipc({ type: 'inline_edit_close' });
  });

  // ── API called from Rust ────────────────────────────────────────────────

  window.__focus = function() {
    lastH = 0;
    _ph.resetState();
    input.focus();
    input.select();
  };

  window.__clear = function() {
    input.value = '';
    input.style.height = '22px';
    document.getElementById('ghost-wrap').classList.remove('multiline');
    input.disabled = false;
    spinner.classList.remove('active');
    working.classList.remove('active');
    applyBtn.disabled = false;
    hideBtn.style.display = 'none';
    errorMsg.style.display = 'none';
    lastH = 0;
    _ph.resetState();
  };

  window.__setProcessing = function(on) {
    input.disabled = on;
    spinner.classList.toggle('active', on);
    working.classList.toggle('active', on);
    applyBtn.disabled = on;
    hideBtn.style.display = on ? '' : 'none';
    errorMsg.style.display = 'none';
  };

  window.__setError = function(msg) {
    spinner.classList.remove('active');
    working.classList.remove('active');
    input.disabled = false;
    applyBtn.disabled = false;
    hideBtn.style.display = 'none';
    errorMsg.textContent = msg;
    errorMsg.style.display = 'block';
    input.focus();
    input.select();
  };

  window.__setHistory = _ph.setHistory;
})();
</script>
</body>
</html>"#.replace("/*@@THEME@@*/", crate::theme::CSS)
        .replace("/* PROMPT_HISTORY_JS */", prompt_history_js)
}
