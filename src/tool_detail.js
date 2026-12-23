  // ── Tool detail — what a tool row shows beyond its title ────────────────────
  // The expandable body under a row, and the calls a `code` script made, listed
  // under its row. One renderer for live rows and restored history, so a step
  // looks the same the day it ran and after a restart.

  function formatJson(val) {
    if (val === null || val === undefined) return null;
    try { return JSON.stringify(val, null, 2); } catch(e) { return String(val); }
  }

  // A persisted tool record (snake_case) → the live detail shape, so a
  // restored step renders through exactly the code a live one does.
  function restoredTool(t) {
    return {
      kind: t.kind,
      title: t.title || '',
      toolName: t.title || '',
      status: t.status,
      duration: t.duration_ms || 0,
      rawInput: t.raw_input != null ? t.raw_input : null,
      locations: Array.isArray(t.locations) ? t.locations : [],
      rawOutput: t.raw_output != null ? t.raw_output : null,
      scriptCalls: Array.isArray(t.script_calls) ? t.script_calls : null
    };
  }

  // `code` is the tool that runs a script; it is recognised by its name, not
  // by an input that happens to carry a `script` field. `toolName` is the
  // name the call started with — a progress message may retitle the row.
  function codeScript(t) {
    if ((t.toolName || t.title) !== 'code') return null;
    const input = toolDataObject(t.rawInput);
    return input && typeof input.script === 'string' ? input.script : null;
  }

  // A string output is shown as printed — newlines and all, not `"a\nb"`;
  // anything structured is pretty-printed.
  function toolOutputText(val) {
    return typeof val === 'string' ? val : formatJson(val);
  }

  const SCRIPT_CALL_ROW_CAP = 50;
  const SCRIPT_CALL_ARGS_CAP = 400;

  // `name: value` pairs on one line, the way the CLI's rail prints them.
  function scriptCallArgs(args) {
    const text = args && typeof args === 'object' && !Array.isArray(args)
      ? Object.keys(args).map(k => k + ': ' + JSON.stringify(args[k])).join(', ')
      : JSON.stringify(args);
    if (text == null) return '';
    return text.length > SCRIPT_CALL_ARGS_CAP ? text.slice(0, SCRIPT_CALL_ARGS_CAP) + ' …' : text;
  }

  // One row per call a `code` script made, as the server reported each one
  // when it started and when it ended — never inferred from the source or the
  // output. A row says which tool, with what, and how it went; a call still
  // running has no mark yet. An entry missing what a row is built from is
  // dropped rather than guessed at.
  function renderScriptCalls(calls) {
    if (!Array.isArray(calls)) return '';
    const rows = calls.slice(0, SCRIPT_CALL_ROW_CAP).filter(c => c && typeof c === 'object'
      && typeof c.server === 'string' && typeof c.tool === 'string' && typeof c.status === 'string');
    let html = '';
    for (const c of rows) {
      const outcome = c.status === 'failed' ? 'failed' : c.status === 'completed' ? 'ok' : 'running';
      html += '<div class="tool-call ' + outcome + '"><span class="tool-call-arrow">▸</span>' +
        '<span class="tool-call-name">' + escapeHtml(c.server + '.' + c.tool) + '</span>' +
        '<span class="tool-call-args">(' + escapeHtml(scriptCallArgs(c.arguments)) + ')</span>' +
        '<span class="tool-call-mark">' + (outcome === 'failed' ? ICON_X_CIRCLE : outcome === 'ok' ? ICON_CHECK : '') + '</span></div>';
    }
    return html;
  }

  function renderCodeDetail(t, script) {
    const hasOutput = t.rawOutput !== null && t.rawOutput !== undefined;
    return '<details open><summary class="tool-detail-title">Script</summary><pre>' + escapeHtml(script) + '</pre></details>' +
      (hasOutput
        ? '<details open><summary class="tool-detail-title">Output</summary><pre>' + escapeHtml(toolOutputText(t.rawOutput)) + '</pre></details>'
        : '');
  }

  function renderToolDetail(t) {
    let html = '';
    if (t.locations && t.locations.length > 0) {
      html += '<div class="tool-detail-title">Locations</div>';
      for (const l of t.locations) html += '<div class="tool-loc">' + escapeHtml(l) + '</div>';
    }
    const script = codeScript(t);
    if (script !== null) return html + renderCodeDetail(t, script);
    const inputJson = formatJson(t.rawInput);
    if (inputJson) html += '<div class="tool-detail-title">Input</div><pre>' + escapeHtml(inputJson) + '</pre>';
    const outputJson = formatJson(t.rawOutput);
    if (outputJson) html += '<div class="tool-detail-title">Output</div><pre>' + escapeHtml(outputJson) + '</pre>';
    return html || '<div class="tool-detail-title">No details</div>';
  }

  function fillToolDetail(detail, t) {
    const markup = renderToolDetail(t);
    // Live rows re-render on every update; keep what the user folded.
    const folded = Array.from(detail.querySelectorAll('details')).map(d => d.open);
    detail.innerHTML = markup;
    detail.querySelectorAll('details').forEach((d, i) => { if (i < folded.length) d.open = folded[i]; });
    mountTapRun(detail, t);
  }

  // Toggle the inline detail under a tool row. Re-renders on every open so
  // late-arriving output on live rows is always current.
  function toggleToolDetail(item, detail, t) {
    const open = item.classList.toggle('expanded');
    item.firstChild.setAttribute('aria-expanded', String(open));
    if (open) fillToolDetail(detail, t);
  }

