const assert = require('node:assert/strict');
const vm = require('node:vm');

function checkSearch(html) {
  const nodes = new Map(), messages = [], timers = new Map();
  let timerId = 0;
  class Element {
    constructor() {
      this.value = ''; this.style = {}; this.dataset = {}; this.textContent = ''; this.listeners = new Map(); this.children = [];
      const classes = new Set();
      this.classList = {
        add: (...names) => names.forEach(name => classes.add(name)),
        remove: (...names) => names.forEach(name => classes.delete(name)),
        contains: name => classes.has(name),
        toggle: (name, on) => { if (on) classes.add(name); else classes.delete(name); },
      };
    }
    set innerHTML(value) {
      this.markup = value;
      this.children.forEach(id => nodes.delete(id));
      this.children = Array.from(value.matchAll(/\bid="([^"]+)"/g), match => match[1]);
      this.children.forEach(id => nodes.set(id, new Element()));
    }
    get innerHTML() { return this.markup; }
    addEventListener(type, listener) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(listener);
    }
    fire(type) { this.listeners.get(type).forEach(listener => listener({ target: this })); }
    querySelector(selector) {
      if (selector === '.ic-enter' || selector === '.ic-exit') return new Element();
      return null;
    }
    querySelectorAll() { return []; }
    matches() { return false; }
    scrollIntoView() {}
    focus() { context.document.activeElement = this; }
  }
  const start = html.indexOf('<script>') + '<script>'.length;
  for (const match of html.slice(0, start).matchAll(/\bid="([^"]+)"/g)) nodes.set(match[1], new Element());
  const context = {
    document: { body: new Element(), getElementById: id => nodes.get(id), addEventListener() {} },
    window: { ipc: { postMessage: json => messages.push(JSON.parse(json)) }, addEventListener() {} },
    URLSearchParams,
    matchMedia: () => ({ matches: true }),
    setTimeout: fn => { timers.set(++timerId, fn); return timerId; },
    clearTimeout: id => timers.delete(id),
  };
  vm.runInNewContext(html.slice(start, html.indexOf('</script>', start)), context);
  const mail = context.window.__mail;
  const search = nodes.get('search'), list = nodes.get('list');
  search.tagName = 'INPUT';
  const last = () => messages[messages.length - 1];
  function setup(ws) { mail.setup({ ws, ai: true, accounts: [{ key: 'acc', address: 'me@example.com' }] }); }
  function type(query) {
    search.value = query; search.fire('input');
    for (const [id, fn] of timers) { timers.delete(id); fn(); }
    mail.search({ query, hits: [], searching: false, error: null });
  }
  function ask() { nodes.get('ask-ai').fire('click'); return last(); }
  function ready(request, query = 'from:Anna invoice', ws = 'work') {
    mail.searchReady({ ws, id: request.id, query });
  }

  setup('work'); type('invoice');
  assert.deepEqual(last(), { ws: 'work', type: 'search', query: 'invoice', server: true });
  assert.match(list.innerHTML, /Results · All mail/);
  mail.search({ query: 'invoice', hits: [], searching: true, error: null });
  assert.match(list.innerHTML, /Searching all mail…/);
  assert.doesNotMatch(list.innerHTML, /Nothing found/);
  mail.search({ query: 'invoice', hits: [], searching: false, error: null });
  assert.doesNotMatch(list.innerHTML, /Searching all mail…/);
  assert.match(list.innerHTML, /Nothing found/);
  mail.search({ query: 'invoice', hits: [], searching: false, error: 'Archive <offline>' });
  assert.match(list.innerHTML, /role="alert">Archive &lt;offline&gt;/);
  search.value = 'new query'; search.fire('input');
  mail.search({ query: 'invoice', hits: [], searching: false, error: 'Stale failure' });
  assert.doesNotMatch(list.innerHTML, /Stale failure/);

  type('the invoice Anna sent');
  const first = ask();
  assert.equal(first.type, 'search_ai');
  assert.equal(first.query, 'the invoice Anna sent');
  assert.match(list.innerHTML, /Searching…/);
  assert.match(list.innerHTML, /id="ask-ai"[^>]* disabled/);
  assert.match(list.innerHTML, /Finding mail…/);
  const count = messages.length;
  ready(first, 'from:Wrong', 'other');
  ready({ id: first.id + 1 });
  assert.equal(messages.length, count);
  ready(first);
  assert.equal(search.value, 'from:Anna invoice');
  assert.deepEqual(last(), { ws: 'work', type: 'search', query: 'from:Anna invoice', server: true });
  ready(first, 'from:Duplicate');
  assert.equal(search.value, 'from:Anna invoice');
  mail.search({ query: search.value, hits: [], searching: false, error: null });
  assert.doesNotMatch(list.innerHTML, /Searching…/);

  type('invoice');
  const failed = ask();
  mail.searchFailed({ ws: 'work', id: failed.id, message: 'Agent <offline>' });
  assert.match(list.innerHTML, /role="alert">Agent &lt;offline&gt;/);
  const retry = ask();
  assert.ok(retry.id > failed.id);
  mail.searchFailed({ ws: 'work', id: failed.id, message: 'Old failure' });
  assert.doesNotMatch(list.innerHTML, /Old failure/);
  ready(failed, 'from:Old');
  assert.equal(search.value, 'invoice');
  ready(retry);

  type('invoice');
  const edited = ask();
  search.value = 'a different question'; search.fire('input');
  ready(edited);
  assert.equal(search.value, 'a different question');

  type('invoice');
  const entered = ask();
  search.focus();
  mail.key({ key: 'Enter', shift: false });
  assert.deepEqual(last(), { ws: 'work', type: 'search', query: 'invoice', server: true });
  ready(entered);
  assert.equal(search.value, 'invoice');
  nodes.get('back-inbox').fire('click');
  ready(entered);
  assert.equal(search.value, '');

  type('invoice');
  const switched = ask();
  setup('other'); assert.equal(search.value, ''); setup('work');
  ready(switched);
  assert.equal(search.value, 'invoice');
  type('invoice');
  const newer = ask();
  assert.ok(newer.id > switched.id);
  ready(switched);
  assert.equal(search.value, 'invoice');
  ready(newer);
  assert.equal(search.value, 'from:Anna invoice');
  const draft = { key: 'new:1', account: 'acc', mode: 'new', subject: 'Original subject', to: 'a@x', body: '', attachments: [] };
  mail.openDraft(draft);
  const subject = nodes.get('c-subject');
  subject.value = 'Edited just before switching'; subject.fire('input');
  setup('other');
  assert.ok(messages.some(m => m.ws === 'work' && m.type === 'save_draft' && m.draft.subject === subject.value));
  assert.ok(!nodes.get('panel').classList.contains('detail'));
  setup('work');
  assert.ok(nodes.get('panel').classList.contains('detail'));
  assert.match(nodes.get('detail-pane').innerHTML, /value="Edited just before switching"/);

  mail.mailto('mailto:user@example.com?subject=Meeting%20%26%20notes');
  assert.match(nodes.get('detail-pane').innerHTML, /value="Meeting &amp; notes"/);
  // Two accounts can have the same thread id. Click a saved reply whose
  // From was changed: it belongs under the original account's messages.
  function team() { mail.setup({ ws: 'team', accounts: [{ key: 'from' }, { key: 'owner' }] }); }
  team();
  const reply = { ...draft, key: 'reply:owner:same', mode: 'reply', account: 'from', thread_account: 'owner',
    thread: 'same', message: 7, subject: 'Re: Proposal', body: 'Reply text' };
  const inbox = { view: { new_senders: [], important: [], other: [] }, drafts: [reply] };
  mail.inbox(inbox);
  assert.match(list.innerHTML, /Drafts[\s\S]*Re: Proposal/);
  mail.open('from', 'same', false);
  const message = { id: 7, date: 1, subject: 'Proposal', from: {addr: 'a@x'}, to: [], cc: [], text: 'Context', seen: true, body_loaded: true };
  mail.thread({ account: 'from', thread: 'same', messages: [{ ...message, subject: 'Wrong conversation' }] });
  list.listeners.get('click')[0]({ target: { closest: selector => selector === '.row' ? { dataset: {i: '0'} } : null } });
  assert.deepEqual(last(), { ws: 'team', type: 'thread', account: 'owner', thread: 'same' });
  mail.thread({ account: 'owner', thread: 'same', messages: [message] });
  assert.match(nodes.get('detail-pane').innerHTML, /<h1 class="subject">Proposal<\/h1>/);
  assert.match(nodes.get('reply-slot').innerHTML, /value="Re: Proposal"/);
  assert.match(nodes.get('reply-slot').innerHTML, /Reply text/);
  setup('other');
  mail.draftSaved({ ws: 'team', draft: { ...reply, subject: 'Revised subject', body: 'AI revision' } });
  assert.ok(!nodes.get('panel').classList.contains('detail'));
  team();
  assert.match(nodes.get('detail-pane').innerHTML, /Context/);
  assert.match(nodes.get('reply-slot').innerHTML, /value="Revised subject"/);
  assert.match(nodes.get('reply-slot').innerHTML, /AI revision/);
  mail.setup({ws: 'team', accounts: [{key: 'from'}]});
  assert.ok(!nodes.get('panel').classList.contains('detail'), 'revoked account cannot be restored');
  assert.ok(messages.every(message => message.type !== 'ai'));
}
