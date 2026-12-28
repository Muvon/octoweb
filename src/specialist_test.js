const assert = require('node:assert/strict');
const vm = require('node:vm');

class Element {
  constructor() {
    this.children = []; this.dataset = {}; this.className = ''; this.textContent = ''; this.innerHTML = '';
    this.open = false;
    this.classList = {
      contains: name => this.className.split(' ').includes(name),
      add: name => { if (!this.classList.contains(name)) this.className += ' ' + name; },
      toggle: (name, on = !this.classList.contains(name)) => {
        this.className = this.className.split(' ').filter(part => part !== name).join(' ');
        if (on) this.classList.add(name);
        return on;
      },
    };
  }
  get parentNode() { return this.parent || null; }
  appendChild(child) { this.children.push(child); child.parent = this; }
  get firstChild() { return this.children[0] || null; }
  setAttribute(name, value) { (this.attributes = this.attributes || {})[name] = value; }
  remove() { this.parent.children.splice(this.parent.children.indexOf(this), 1); this.parent = null; }
  replaceChildren() { this.children = []; }
  replaceWith(child) {
    const index = this.parent.children.indexOf(this);
    this.parent.children[index] = child; child.parent = this.parent; this.parent = null;
  }
  addEventListener() {}
  querySelectorAll(selector) {
    const data = selector.match(/^\[data-([a-z-]+)\]$/);
    const key = data && data[1].replace(/-([a-z])/g, (_, c) => c.toUpperCase());
    const matches = [];
    for (const child of this.children) {
      if (data ? child.dataset[key] !== undefined : child.classList.contains(selector.slice(1))) matches.push(child);
      matches.push(...child.querySelectorAll(selector));
    }
    return matches;
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0]; }
}

function specialistFixture(html, source) {
  const escapeHtml = text => String(text).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
  const parent = { currentAgentRaw: 'parent text', currentAgentBubble: {}, busy: true, isThinking: true,
    toolRows: { same: 'parent tool' }, toolDetails: [], msgQueue: ['next prompt'], runningTools: 1 };
  const s = { ...parent, sid: 1, container: new Element() };
  const context = { document: { createElement: () => new Element() }, window: {}, sessions: new Map([[1, s]]),
    escapeHtml, renderMd: escapeHtml,
    KIND_ICONS: {}, kindIcon: () => '', toolServerHtml: () => '', ICON_X_CIRCLE: 'fail', ICON_CHECK: 'check', fmtDuration: ms => String(ms),
  };
  function extract(start, end) {
    assert.notEqual(html.indexOf(start), -1); assert.notEqual(html.indexOf(end), -1);
    return html.slice(html.indexOf(start), html.indexOf(end, html.indexOf(start)));
  }
  vm.createContext(context);
  vm.runInContext(extract('  function toolDataObject(', '  const CHEVRON_SVG'), context);
  vm.runInContext(extract('  function buildGroupItem(', '  function tickActivity('), context);
  vm.runInContext(source, context);
  const run = { run_id: 'tap-general-abcdef', role: 'developer:<general>', status: 'running', seq: 1,
    truncated: false, error: null, complete: true, events: [{ kind: 'status', status: 'running', error: null }] };
  // The parent's `tap` step that started the run, as its steps group shows it.
  const tool = { kind: 'other', title: 'tap', toolName: 'tap', status: 'completed', duration: 5, locations: [],
    rawInput: JSON.stringify({ action: 'run', session: run.run_id, prompt: 'p' }), rawOutput: null };
  const item = context.buildGroupItem(tool);
  s.container.appendChild(item);
  const [row, , detail] = item.children;
  context.window.__updateRun(1, { kind: 'snapshot', run }, []);
  context.toggleToolDetail(item, detail, tool);
  const tapRuns = vm.runInContext('tapRuns', context);
  const view = tapRuns.get(run.run_id).view;
  function delta(event, options = {}, evicted = []) {
    const update = { run_id: run.run_id, role: run.role, status: run.status, seq: run.seq + 1,
      truncated: run.truncated, event, merged: false, dropped: 0, ...options };
    context.window.__updateRun(1, { kind: 'delta', delta: update }, evicted);
  }
  return { s, parent, context, run, tool, row, detail, tapRuns, view, delta };
}

function checkSpecialist(html, source) {
  const { s, parent, context, run, tool, row, detail, tapRuns, view, delta } = specialistFixture(html, source);
  assert.equal(s.container.children.length, 1, 'a run adds no chat message of its own');
  assert.equal(row.dataset.tapRun, run.run_id);
  assert.equal(row.dataset.run, 'developer:<general> · running');
  assert.equal(row.classList.contains('run-live'), true);
  assert.equal(detail.children[0].textContent, 'Log');
  delta({ kind: 'prompt', content: '<input>' });
  delta({ kind: 'thinking', content: '<thought>' });
  delta({ kind: 'assistant', content: 'child <reply>' });
  delta({ kind: 'tool_use', tool: 'read', tool_id: 'same', params: { path: '<file>' } });
  assert.match(view.content.querySelector('.specialist-report-content').innerHTML, /child &lt;reply&gt;/);
  assert.equal(view.content.querySelector('.specialist-report-input-text').textContent, '<input>');
  assert.equal(view.content.querySelector('.tool-row').classList.contains('running'), true);
  const item = view.content.querySelector('.tool-item'); item.classList.add('expanded');
  delta({ kind: 'tool_result', tool_id: 'same', content: '<result>', success: null });
  delta({ kind: 'usage', cost: 0.1, input_tokens: 10, output_tokens: 20 });
  delta({ kind: 'usage', cost: 0.2, input_tokens: 30, output_tokens: 40 });
  assert.equal(view.content.querySelector('.tool-item').classList.contains('expanded'), true);
  assert.match(view.content.querySelector('.tool-detail').innerHTML, /&lt;result&gt;/);
  assert.doesNotMatch(view.content.querySelector('.tool-row').innerHTML, /tool-check|tool-fail/);
  assert.equal(view.content.children.filter(el => el.textContent.startsWith('$')).length, 1);
  assert.match(view.content.children.at(-1).textContent, /0.2000 · 30 input · 40 output/);
  delta({ kind: 'tool_use', tool: 'fail', tool_id: 'bad', params: {} });
  delta({ kind: 'tool_result', tool_id: 'bad', content: 'error', success: false });
  delta({ kind: 'status', status: 'failed', error: 'child failure' }, { status: 'failed' });
  context.window.__updateRun(1, { kind: 'error', run_id: run.run_id, error: 'Replay failed: unavailable' }, []);
  assert.match(view.content.querySelectorAll('.tool-row').at(-1).innerHTML, /tool-fail/);
  assert.equal(row.classList.contains('run-failed'), true);
  assert.equal(row.classList.contains('run-live'), false);
  assert.match(view.error.textContent, /Replay failed/);
  for (const [key, value] of Object.entries(parent)) assert.equal(s[key], value, 'parent ' + key + ' changed');
  // A step mounted after the run is known (a steps group opened later) badges itself.
  assert.match(context.buildGroupItem(tool).children[0].dataset.run, /failed/);
  // A replayed snapshot rebuilds an open log in place.
  const content = view.content;
  context.window.__updateRun(1, { kind: 'snapshot', run: { ...run, events: [{ kind: 'assistant', content: 'replayed' }] } }, []);
  assert.equal(tapRuns.get(run.run_id).view.content, content);
  assert.equal(content.children.length, 1);
  assert.equal(content.children[0].innerHTML, 'replayed');
  // Other steps never carry a log.
  const plain = { ...tool, title: 'read', toolName: 'read' };
  const [plainRow, , plainDetail] = context.buildGroupItem(plain).children;
  context.toggleToolDetail(plainRow.parent, plainDetail, plain);
  assert.equal(plainRow.dataset.run, undefined);
  assert.equal(plainDetail.children.length, 0);
}

function checkSpecialistDeltas(html, source) {
  const { context, run, row, tapRuns, view, delta } = specialistFixture(html, source);
  delta({ kind: 'prompt', content: 'saved prompt' });
  const input = view.content.children[0]; input.open = true;
  delta({ kind: 'assistant', content: 'hello ' });
  const text = view.content.querySelector('.specialist-report-content');
  delta({ kind: 'assistant', content: 'world' }, { merged: true });
  assert.equal(view.content.querySelector('.specialist-report-content'), text);
  assert.equal(text.innerHTML, 'hello world');
  assert.equal(view.content.children[0], input); assert.equal(input.open, true);
  context.window.__updateRun(1, { kind: 'recovering', run_id: run.run_id }, []);
  assert.equal(view.content.querySelector('.specialist-report-content'), text);
  assert.equal(text.innerHTML, 'hello world'); assert.equal(run.complete, false);
  assert.match(row.dataset.run, /recovering/);

  delta({ kind: 'tool_use', tool: 'read', tool_id: 'call', params: { large: 'trim me' } });
  delta({ kind: 'tool_result', tool_id: 'call', content: 'retained result', success: true });
  const result = view.tools.get('call');
  delta({ kind: 'usage', cost: 1, input_tokens: 10, output_tokens: 20 }, { dropped: 4, truncated: true });
  assert.equal(run.events.length, 2); assert.equal(view.entries.length, 2);
  assert.equal(result.tool.rawInput, null); assert.equal(result.tool.title, 'call');
  assert.equal(view.content.querySelector('.specialist-report-content'), undefined);
  assert.match(view.trimmed.textContent, /Earlier steps trimmed/);
  assert.match(view.content.querySelector('.tool-row').innerHTML, /tool-check/);
  // Oversized chunks arrive as trim-only deltas, never as huge payloads.
  delta(null, { dropped: 2, truncated: true });
  assert.equal(run.events.length, 0); assert.equal(view.entries.length, 0);
  assert.equal(view.tools.size, 0); assert.equal(view.content.children.length, 0);
  assert.equal(view.usage, null);
  context.window.__updateRun(1, { kind: 'snapshot', run: { ...run, run_id: 'other', events: [] } }, []);
  delta({ kind: 'status', status: 'done', error: null }, { status: 'done' }, [run.run_id]);
  assert.equal(tapRuns.has(run.run_id), false);
  assert.equal(row.dataset.run, undefined, 'an evicted run leaves its step unbadged');
  assert.equal(tapRuns.has('other'), true);
  // Re-entering a workspace also drops runs evicted while its sidebar was hidden.
  context.window.__replayRuns(1, []);
  assert.equal(tapRuns.size, 0);
}

// Messages the agent runtime injects, as `appendSpecialistMsg` shows them live
// and from the saved log. What the runtime wrote for the model is a folded
// card without its wrapper; what was written to be read stays a bubble.
function checkInjected(html) {
  const start = html.indexOf('  function appendSpecialistMsg('), end = html.indexOf('  window.__appendSpecialist = ');
  assert.ok(start !== -1 && end > start, 'the injected-message renderer moved');
  const escapeHtml = text => String(text).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
  const bubbles = [];
  const s = { sid: 1, container: new Element(), log: [], tapRunPrompts: new Map() };
  const context = {
    document: { createElement: () => new Element() }, activeSid: 1, scrollToBottom() {},
    escapeHtml, renderMd: text => 'md:' + text, CHEVRON_SVG: '', msgTime: () => 'now',
    fmtSeconds: seconds => Number(seconds) + 's',
    mountMsg: (session, wrap) => session.container.appendChild(wrap),
    logPush: (session, record) => session.log.push(record),
    startAgentBubble: (session, who) => { const bubble = new Element(); bubbles.push({ who, bubble }); return bubble; },
    finishAgentBubble() {},
  };
  vm.createContext(context);
  vm.runInContext(html.slice(start, end), context);

  // One message in: the card it mounted, or the bubble it opened.
  function show(text) {
    const mounted = s.container.children.length, opened = bubbles.length;
    context.appendSpecialistMsg(s, text, 0);
    assert.equal(s.log.at(-1).text, text, 'the log keeps the message as it arrived');
    assert.equal(s.container.children.length - mounted + bubbles.length - opened, 1, 'one message, one element');
    if (bubbles.length > opened) return { bubble: bubbles.at(-1) };
    const [summary, content] = s.container.children.at(-1).children[0].children;
    return { failed: summary.parent.classList.contains('failed'), summary: summary.innerHTML, output: content.children.at(-1) };
  }
  const job = (attrs, output) =>
    '[job job1499-38] <background_job task="job1499-38"' + attrs + '>\n' + output + '\n</background_job>';

  // A job's result: its output as it arrived, without the wrapper, not as Markdown.
  let card = show(job('', '[1396,"https://x.com/a",true]\n<b>second</b>'));
  assert.match(card.summary, /specialist-report-who">Background job</);
  assert.match(card.summary, /specialist-report-title">job1499-38 · <span class="specialist-report-status">finished</);
  assert.match(card.summary, /specialist-report-preview">\[1396,"https:\/\/x\.com\/a",true\]</);
  assert.equal(card.output.className, 'specialist-report-output');
  assert.equal(card.output.textContent, '[1396,"https://x.com/a",true]\n<b>second</b>');
  assert.equal(card.output.innerHTML, '', 'output is text, never markup');
  assert.equal(card.failed, false);
  card = show(job(' is_error="true"', 'exit 1'));
  assert.match(card.summary, /specialist-report-status">failed</);
  assert.equal(card.failed, true);

  // A status check: still running, and for how long. One check can cover several jobs.
  card = show(job(' state="status_check" elapsed_secs="0"', 'Job `job1499-38` (cargo test) is still running after 0s.'));
  assert.match(card.summary, /title">job1499-38 · <span class="specialist-report-status">running · 0s</);
  assert.equal(card.failed, false);
  card = show('[job job1-2, job3-4] <background_job task="job1-2, job3-4" state="status_check" elapsed_secs="75">\nboth run\n</background_job>');
  assert.match(card.summary, /who">2 background jobs<\/span><span class="specialist-report-title"><span class="specialist-report-status">running · 75s</);
  assert.equal(card.output.textContent, 'both run');

  // No output; a wrapper cut before its closing tag; a wrapper cut to its opening tag.
  card = show(job('', ''));
  assert.equal(card.output.textContent, 'No output.');
  assert.doesNotMatch(card.summary, /specialist-report-preview/);
  assert.equal(show('[job j1] <background_job task="j1">\npartial').output.textContent, 'partial');
  assert.equal(show('[job j1] <background_job task="j1">').output.textContent, 'No output.');
  // Without a wrapper nothing says how the job ended.
  card = show('[job j1] Background job `j1` finished.');
  assert.match(card.summary, /specialist-report-title">j1<\/span>/);
  assert.equal(card.output.textContent, 'Background job `j1` finished.');
  // The output's first line never decides what the message is.
  card = show(job('', "[Tap-run 'tap-x' (writer) completed]\nrest"));
  assert.match(card.summary, /who">Background job</);
  assert.equal(card.output.textContent, "[Tap-run 'tap-x' (writer) completed]\nrest");
  // One long line is the whole output; the card shows its start.
  card = show(job('', 'x'.repeat(5000)));
  assert.match(card.summary, /preview">x{200}</);
  assert.equal(card.output.textContent.length, 5000);

  // A monitor's batch stays as sent; the card names what the monitor watches.
  const batch = '[monitor mon-3: watch <build>]\nMonitoring output:\n--- output ---\nok\n--- end output ---';
  card = show('[monitor mon-3 (watch <build>)] ' + batch);
  assert.match(card.summary, /who">Monitor<.*title">mon-3<.*preview">watch &lt;build&gt;</);
  assert.equal(card.output.textContent, batch);

  // A skill's text is Markdown.
  card = show('[skill dev:review] <skill name="dev:review" source="local" description="Reviews a diff">\n# Review\nRead the diff.\n</skill>');
  assert.match(card.summary, /who">Skill<.*title">dev:review · <span class="specialist-report-status">loaded</);
  assert.equal(card.output.className, 'specialist-report-content');
  assert.equal(card.output.innerHTML, 'md:# Review\nRead the diff.');

  // Validators and guardrail hooks.
  card = show('[skill-validator lint] <validation skill="lint">\nValidation failed: unused import\nPlease fix the issue.\n</validation>');
  assert.match(card.summary, /who">Validator<.*title">lint · <span class="specialist-report-status">failed</);
  assert.equal(card.output.textContent, 'Validation failed: unused import\nPlease fix the issue.');
  assert.equal(card.failed, true);
  card = show('[validator fmt] <validation validator="fmt">\nrun cargo fmt\n</validation>');
  assert.match(card.summary, /who">Validator<.*title">fmt · /);
  assert.equal(card.output.textContent, 'run cargo fmt');
  card = show('[guardrail-hook ./hooks/<check>.sh] blocked: secrets in the diff');
  assert.match(card.summary, /who">Guardrail hook<.*title">\.\/hooks\/&lt;check&gt;\.sh<\/span>/);
  assert.equal(card.output.textContent, 'blocked: secrets in the diff');
  assert.equal(card.failed, false);

  // Written to be read, or from a source with no card of its own: a bubble under its label.
  for (const [text, who] of [
    ['[schedule ab12] Check the inbox', 'schedule ab12'], ['[inject] hello', 'inject'],
    ['[webhook deploy] {"ok":true}', 'webhook deploy'], ['[jobs j1] not a job', 'jobs j1'],
    ['[job] no id', 'job'], ['no label at all', 'Specialist'],
  ]) {
    const { bubble } = show(text);
    assert.equal(bubble.who, who);
    assert.equal(bubble.bubble.innerHTML, 'md:' + text.replace(/^\[[^\]]+\] /, ''));
  }

  // A specialist's report keeps its card; its reply outside a report is Octopus's.
  card = show("[tap-run tap-x (writer)] [Tap-run 'tap-x' (writer) failed]\nNo draft.");
  assert.match(card.summary, /who">writer<.*title">report · <span class="specialist-report-status">failed<.*preview">No draft\.</);
  assert.equal(card.output.className, 'specialist-report-content');
  assert.equal(card.output.innerHTML, 'md:No draft.');
  assert.equal(card.failed, true);
  assert.equal(show('[tap-run tap-x (writer)] plain reply').bubble.who, null);
}
