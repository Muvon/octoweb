const assert = require('node:assert/strict');
const vm = require('node:vm');

// How the sidebar's escapeHtml shows a fixture string. The hostile cases
// below spell their expected markup out instead, so this is not its own oracle.
const escape = text => String(text).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#39;');

// The sidebar's tool-detail renderer: the `code` step as today's server sends
// it, the same step with the calls its script made, and the generic card every
// other tool keeps. Runs the functions sliced out of the shipped sidebar HTML,
// so a marker that stops splicing, or a renamed neighbour, fails here.
function checkToolDetail(html) {
  class Element {
    constructor() {
      this.children = []; this.dataset = {}; this.className = ''; this.tagName = 'DIV';
      this.textContent = ''; this._html = ''; this.open = false;
      this.classList = {
        contains: name => this.className.split(' ').includes(name),
        add: name => { if (!this.classList.contains(name)) this.className += ' ' + name; },
        remove: name => { this.className = this.className.split(' ').filter(part => part !== name).join(' '); },
        toggle: (name, on = !this.classList.contains(name)) => {
          this.className = this.className.split(' ').filter(part => part !== name).join(' ');
          if (on) this.classList.add(name);
          return on;
        },
      };
    }
    // Enough of innerHTML for the renderer: a `<details>` in the markup
    // becomes an element, so folding survives a re-render.
    set innerHTML(markup) {
      this._html = markup;
      this.children = this.children.filter(child => child.tagName !== 'DETAILS');
      for (const m of markup.matchAll(/<details( open)?>/g)) {
        const details = new Element();
        details.tagName = 'DETAILS'; details.open = Boolean(m[1]);
        this.children.push(details);
      }
    }
    get innerHTML() { return this._html; }
    appendChild(child) { this.children.push(child); child.parent = this; }
    addEventListener() {}
    insertAdjacentHTML() {}
    querySelectorAll(selector) {
      const matches = [];
      for (const child of this.children) {
        const byTag = /^[a-z]+$/.test(selector) && child.tagName === selector.toUpperCase();
        if (byTag || (!/^[a-z]+$/.test(selector) && child.classList.contains(selector.slice(1)))) matches.push(child);
        matches.push(...child.querySelectorAll(selector));
      }
      return matches;
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0]; }
  }
  const session = { toolDetails: [], toolRows: {}, runningTools: 0, tapRunPrompts: new Map(), thinking: new Element() };
  const context = {
    assert, console, document: { createElement: () => new Element() },
    sessions: new Map([[1, session]]), activeSid: 1, scrollToBottom() {},
    KIND_ICONS: {}, kindIcon: () => '', ICON_X_CIRCLE: 'fail', ICON_CHECK: 'check',
    fmtElapsed: ms => String(ms), fmtDuration: ms => String(ms),
    ensureActivityHeader() {}, syncActivitySteps() {}, syncFeed() {},
    toolServerHtml: () => '', bindTapRow() {}, mountTapRun() {}, clearRetry() {},
  };
  context.window = context;
  function slice(start, end) {
    assert.notEqual(html.indexOf(start), -1, 'missing ' + start);
    assert.notEqual(html.indexOf(end), -1, 'missing ' + end);
    return html.slice(html.indexOf(start), html.indexOf(end));
  }
  vm.createContext(context);
  const escapeHtml = slice('  function escapeHtml(s) {', '  function escapeAttr(');
  vm.runInContext(escapeHtml, context);
  vm.runInContext(slice('  function toolDataObject(', '  const CHEVRON_SVG'), context);
  vm.runInContext(slice('  function isRenderUiTool(', '  function toolServerHtml('), context);
  vm.runInContext(slice('  function buildGroupItem(', '  function tickActivity('), context);

  // A live step: start, expand while it runs, then the result lands.
  function liveStep(id, title, input, output, calls) {
    context.window.__toolStart(1, id, title, 'core', input, [], 0);
    const step = session.toolRows[id];
    step.item.classList.add('expanded');
    context.window.__toolUpdate(1, id, '', 'completed', output, calls);
    return step;
  }
  // The same step after a restart: its persisted record through the steps group.
  function restoredStep(record) {
    const tool = context.restoredTool(JSON.parse(JSON.stringify(record)));
    const item = context.buildGroupItem(tool);
    const [row, detail] = item.children;
    context.toggleToolDetail(item, detail, tool);
    return detail.innerHTML;
  }

  // ── Today's server: the outer result only ─────────────────────────────────
  const script = 'const r = await Promise.all([core.read("a.rs"), core.read("b.rs")]);\nfor (const x of r.slice(2)) print(x);';
  const output = '{"path":"a.rs","lines":12}\n{"path":"b.rs","lines":30}';
  const today = liveStep('c1', 'code', { script }, output).detail.innerHTML;
  // Source as code, not wrapped in the input's JSON object.
  assert.match(today, /<details open><summary class="tool-detail-title">Script<\/summary><pre>/);
  assert.ok(today.includes(escape(script)), 'script source is shown as written');
  assert.doesNotMatch(today, /"script":|tool-detail-title">Input</);
  // Output as printed: real newlines, no JSON quotes or backslash escapes.
  assert.ok(today.includes('<summary class="tool-detail-title">Output</summary><pre>' + escape(output) + '</pre></details>'));
  assert.doesNotMatch(today, /\\n/);
  // Open the moment the step expands, and nothing is invented from the text.
  assert.equal(today.match(/<details open>/g).length, 2);
  assert.doesNotMatch(today, /tool-call|Calls</);
  // A restored record of the same step renders identically.
  assert.equal(restoredStep({ kind: 'core', title: 'code', status: 'completed', duration_ms: 9,
    raw_input: { script }, raw_output: output }), today);

  // Text stays text.
  const hostile = 'print("<img src=x onerror=\"alert(1)\">") & \' < /script>';
  const safe = liveStep('c1a', 'code', { script: hostile }, '<b>gone</b> & done').detail.innerHTML;
  assert.ok(safe.includes('&lt;img src=x onerror=&quot;alert(1)&quot;&gt;'));
  assert.ok(safe.includes('&lt;b&gt;gone&lt;/b&gt; &amp; done'));
  assert.doesNotMatch(safe, /<img|<b>/);

  // Structured output is pretty-printed; a running step shows its script only.
  const structured = liveStep('c1b', 'code', { script }, { ok: true, files: ['a'] }).detail.innerHTML;
  assert.ok(structured.includes('<pre>' + escape('{\n  "ok": true,\n  "files": [\n    "a"\n  ]\n}') + '</pre>'));
  context.window.__toolStart(1, 'c1c', 'code', 'core', { script }, [], 0);
  const running = session.toolRows.c1c;
  context.toggleToolDetail(running.item, running.detail, session.toolDetails.at(-1));
  assert.match(running.detail.innerHTML, /Script<\/summary>/);
  assert.doesNotMatch(running.detail.innerHTML, /Output/);

  // ── A server that reports the calls the script made ──────────────────────
  const calls = [
    { server: 'core', tool: 'read', arguments: { path: 'a.rs' }, error: false },
    { server: 'core', tool: 'write', arguments: { path: 'b.rs', content: 'x' }, error: true },
    { server: 'github', tool: 'issue.create', arguments: {}, error: true, denied: true },
    { server: 'core', tool: 'edit', arguments: '<img onerror=x>', error: false },
  ];
  // A progress message retitles the row; the step is still the `code` call.
  context.window.__toolStart(1, 'c2', 'code', 'core', { script }, [], 0);
  const withCalls = session.toolRows.c2;
  withCalls.item.classList.add('expanded');
  context.window.__toolUpdate(1, 'c2', '[core] working', 'completed', output, calls);
  const rows = withCalls.detail.innerHTML;
  assert.ok(rows.indexOf('Calls') < rows.indexOf('Script'), 'the calls come first');
  const row = (outcome, name, args, mark) =>
    '<div class="tool-call ' + outcome + '"><span class="tool-call-arrow">▸</span><span class="tool-call-name">' + name +
    '</span><span class="tool-call-args">(' + escape(args) + ')</span><span class="tool-call-mark">' + mark + '</span></div>';
  assert.ok(rows.includes(row('ok', 'core.read', 'path: "a.rs"', 'check')));
  assert.ok(rows.includes(row('failed', 'core.write', 'path: "b.rs", content: "x"', 'fail')));
  assert.ok(rows.includes(row('denied', 'github.issue.create', '', 'denied')));
  assert.ok(rows.includes(row('ok', 'core.edit', '"<img onerror=x>"', 'check')));
  assert.doesNotMatch(rows, /<img/);
  // Rows say how each call went; what it printed is not repeated per call.
  assert.equal(rows.match(/class="tool-call /g).length, 4);
  // Script and Output fold away underneath, each open on demand.
  assert.equal(rows.match(/<details>/g).length, 2);
  assert.doesNotMatch(rows, /<details open>/);
  assert.ok(rows.endsWith('<summary class="tool-detail-title">Output</summary><pre>' + escape(output) + '</pre></details>'));
  assert.equal(restoredStep({ kind: 'core', title: 'code', status: 'completed', duration_ms: 9,
    raw_input: { script }, raw_output: output, script_calls: calls }), rows);
  // A later update keeps what the user folded.
  const [scriptBlock, outputBlock] = withCalls.detail.querySelectorAll('details');
  scriptBlock.open = false; outputBlock.open = true;
  context.window.__toolUpdate(1, 'c2', '[core] still working', '', null);
  const [scriptAgain, outputAgain] = withCalls.detail.querySelectorAll('details');
  assert.equal(scriptAgain.open, false); assert.equal(outputAgain.open, true);
  // Opened while running — Script open, nothing on record — then the result
  // brings its calls: the live row takes the calls layout's defaults, exactly
  // the markup the restored record renders.
  context.window.__toolStart(1, 'c6', 'code', 'core', { script }, [], 0);
  const opened = session.toolRows.c6;
  opened.item.classList.add('expanded');
  context.window.__toolUpdate(1, 'c6', '[core] working', '', null);
  assert.match(opened.detail.innerHTML, /^<details open><summary class="tool-detail-title">Script<\/summary>/);
  assert.doesNotMatch(opened.detail.innerHTML, /Output|tool-call/);
  context.window.__toolUpdate(1, 'c6', '', 'completed', output, calls);
  assert.equal(opened.detail.innerHTML, rows);
  // A message with no call metadata leaves the rows as they are; only the
  // server's own (empty) list would clear them.
  const [openedScript, openedOutput] = opened.detail.querySelectorAll('details');
  openedScript.open = false; openedOutput.open = true;
  context.window.__toolUpdate(1, 'c6', '[core] working', '', null);
  context.window.__toolUpdate(1, 'c6', '', 'completed', output, undefined);
  assert.ok(opened.detail.innerHTML.includes(row('denied', 'github.issue.create', '', 'denied')), 'no metadata keeps the rows');
  const [keptScript, keptOutput] = opened.detail.querySelectorAll('details');
  assert.equal(keptScript.open, false); assert.equal(keptOutput.open, true);
  // Rows that lost their shape are no metadata, not a guess.
  const shapeless = liveStep('c3', 'code', { script }, output, [{ tool: 'read', error: false }]).detail.innerHTML;
  assert.equal(shapeless, today);
  const notAList = liveStep('c4', 'code', { script }, output, 'core.read()').detail.innerHTML;
  assert.equal(notAList, today);
  // Long arguments stay a summary.
  const long = liveStep('c5', 'code', { script }, output,
    [{ server: 'core', tool: 'write', arguments: { content: 'y'.repeat(1000) }, error: false }]).detail.innerHTML;
  assert.ok(long.includes('y'.repeat(390) + ' …'), 'a long argument is cut to a summary');
  assert.ok(!long.includes('y'.repeat(391)));

  // ── Every other tool keeps its generic card ──────────────────────────────
  const generic = liveStep('g1', 'write', { path: 'a.rs', script: 'x' }, output).detail.innerHTML;
  assert.ok(generic.includes('Input</div><pre>' + escape('{\n  "path": "a.rs",\n  "script": "x"\n}') + '</pre>'));
  assert.ok(generic.includes('Output</div><pre>' + escape(JSON.stringify(output)) + '</pre>'));
  assert.doesNotMatch(generic, /details|tool-call/);
  // A `code` call without a script is not a code card.
  const noScript = liveStep('g2', 'code', { file: 'a.rs' }, output).detail.innerHTML;
  assert.match(noScript, /Input<\/div>/);
  assert.match(restoredStep({ kind: 'core', title: 'write', status: 'failed', duration_ms: 1,
    raw_input: { path: 'a.rs' }, raw_output: 'nope' }), /Input<\/div>/);
}
