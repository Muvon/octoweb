const assert = require('node:assert/strict');
const vm = require('node:vm');

// One mail page in a fresh context. Nothing of it survives a restart but
// what its save_draft messages put in the store.
function boot(html) {
  const nodes = new Map(), messages = [], timers = new Map();
  let timerId = 0;
  // What a browser gives back as an element's own innerHTML: the markup between
// its opening tag and the matching close.
const VOID = new Set(['input', 'br', 'img', 'hr', 'meta', 'link', 'source']);
function innerHtml(markup, open) {
  let depth = 0;
  const tags = /<(\/?)([a-zA-Z][\w:-]*)\b[^>]*>/g;
  tags.lastIndex = open.end;
  for (let m; (m = tags.exec(markup));) {
    if (m[2] !== open.name || /\/>$/.test(m[0])) continue;
    if (m[1]) { if (depth-- === 0) return markup.slice(open.end, m.index); }
    else depth++;
  }
  return markup.slice(open.end);
}
class Element {
    constructor() {
      this.value = ''; this.style = {}; this.dataset = {}; this.listeners = new Map(); this.children = [];
      this.attributes = new Map();
      const classes = new Set();
      this.classList = {
        add: (...names) => names.forEach(name => classes.add(name)),
        remove: (...names) => names.forEach(name => classes.delete(name)),
        contains: name => classes.has(name),
        toggle: (name, on) => { if (on) classes.add(name); else classes.delete(name); },
      };
    }
    // Text as a browser derives it from markup, until it is set outright.
    get textContent() { return this.text != null ? this.text : String(this.markup || '').replace(/<[^>]+>/g, ''); }
    set textContent(value) { this.text = value; }
    get innerText() { return this.textContent; }
    set innerHTML(value) {
      this.markup = value;
      this.children.forEach(id => nodes.delete(id));
      this.children = [];
      this.parts = [];
      for (const m of value.matchAll(/<([a-zA-Z][\w:-]*)([^>]*)>/g)) {
        const id = /\bid="([^"]+)"/.exec(m[2]);
        if (!id) continue;
        const child = new Element();
        if (!VOID.has(m[1]) && !/\/>$/.test(m[0])) {
          const start = m.index + m[0].length;
          child.markup = innerHtml(value, { name: m[1], end: start });
          this.parts.push({ child, start, end: start + child.markup.length, markup: child.markup });
        }
        nodes.set(id[1], child);
        this.children.push(id[1]);
      }
    }
    // As in a browser, a descendant redrawn on its own shows in this element's markup.
    get innerHTML() {
      let html = '', from = 0;
      for (const part of this.parts || []) {
        // Inside a descendant already taken whole, or untouched since this markup was set.
        if (part.start < from || part.child.markup === part.markup) continue;
        html += this.markup.slice(from, part.start) + part.child.innerHTML;
        from = part.end;
      }
      return from ? html + this.markup.slice(from) : this.markup;
    }
    addEventListener(type, listener) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(listener);
    }
    fire(type, target = this) { this.listeners.get(type).forEach(listener => listener({ target })); }
    querySelector(selector) {
      if (this === nodes.get('bar')) {
        if (selector === '#close-btn') return nodes.get('close-btn');
        if (selector === '.seg') return paneTabs;
      }
      if (['.ic-enter', '.ic-exit', '[data-w="close"]'].includes(selector)) return new Element();
      return null;
    }
    querySelectorAll() { return []; }
    matches() { return false; }
    closest() { return null; }
    contains(node) { return node === this || this.children.some(id => nodes.get(id)?.contains(node)); }
    get ownerDocument() { return context.document; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    removeAttribute(name) { this.attributes.delete(name); }
    // This harness has no layout; empty boxes still obey the geometry API.
    getBoundingClientRect() { return { x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 }; }
    scrollIntoView() {}
    focus() { context.document.activeElement = this; }
  }
  const start = html.indexOf('<script>') + '<script>'.length;
  for (const match of html.slice(0, start).matchAll(/\bid="([^"]+)"/g)) nodes.set(match[1], new Element());
  const paneTabs = new Element();
  // A file reads as a timer: it finishes when the test runs the timers.
  class FileReader {
    readAsDataURL(file) { timers.set(++timerId, () => { this.result = 'data:' + file.type + ';base64,QUJD'; this.onload(); }); }
  }
  const document = new Element();
  Object.assign(document, { body: new Element(), activeElement: new Element(), getElementById: id => nodes.get(id) });
  const context = {
    document,
    ResizeObserver: class { observe() {} },
    MutationObserver: class { observe() {} },
    FileReader,
    crypto: require('node:crypto').webcrypto,
    window: { ipc: { postMessage: json => messages.push(JSON.parse(json)) }, addEventListener() {} },
    URLSearchParams,
    matchMedia: () => ({ matches: true, addEventListener() {} }),
    getComputedStyle: () => ({ paddingRight: '0px' }),
    innerWidth: 1280, innerHeight: 800,
    setTimeout: fn => { timers.set(++timerId, fn); return timerId; },
    clearTimeout: id => timers.delete(id),
  };
  vm.runInNewContext(html.slice(start, html.indexOf('</script>', start)), context);
  const search = nodes.get('search'), list = nodes.get('list');
  search.tagName = 'INPUT';
  function keydown(keys) {
    const event = { target: document.activeElement, ...keys, preventDefault() { this.defaultPrevented = true; } };
    for (const listener of document.listeners.get('keydown')) listener(event);
    return !!event.defaultPrevented;
  }
  const mail = context.window.__mail;
  function searchReply(data) {
    const request = messages.filter(m => m.type === 'search' && m.query === data.query).pop();
    assert.ok(request, 'A search reply needs a corresponding request');
    mail.search({ id: request.id, ...data });
  }
  return { nodes, messages, timers, mail, document, search, list, keydown, searchReply };
}

// A workspace account as Rust hands it over, its own address first.
function identity(key, address, ...aliases) {
  return { key, address, default_from: address, identities: [address, ...aliases].map(a => ({ address: a, name: '' })) };
}

// A draft picked in the list: the page asks for it, and Rust sends the stored one.
function openStored(page, stored) {
  const ask = page.messages.filter(m => m.type === 'draft').pop();
  page.mail.draft(Object.assign({}, stored.find(d => d.key === ask.key)));
}
// What Rust keeps of a page's drafts (mail.rs store_draft): the last write of
// a key wins, attachments only when they come, newest first.
function storedDrafts(messages, ws) {
  const store = new Map();
  for (const m of messages) {
    if (m.ws !== ws) continue;
    if (m.type === 'save_draft') {
      const old = store.get(m.draft.key) || {};
      store.delete(m.draft.key);
      store.set(m.draft.key, Object.assign({}, old, m.draft, m.keep_attachments ? { attachments: old.attachments || [] } : {}));
    } else if (m.type === 'delete_draft') store.delete(m.key);
    else if (m.type === 'send') store.delete(m.draft.key);
  }
  return Array.from(store.values()).reverse();
}

function checkAliases(html) {
  // A reply goes out from the address Rust picked, and reply all writes to
  // none of the account's own addresses.
  const shop = boot(html);
  const lastDraft = () => shop.messages.filter(m => m.type === 'save_draft').pop().draft;
  const shopAccounts = [{ ...identity('shop', 'me@shop.test', 'sales@brand.test'), default_from: 'sales@brand.test' }, identity('home', 'me@home.test')];
  shop.mail.setup({ ws: 'work', ai: true, accounts: shopAccounts });
  shop.mail.open('shop', 't1', false);
  const order = { id: 1, date: 1, subject: 'Order', from: { name: '', addr: 'anna@x.test' }, to: [{ name: '', addr: 'Sales@brand.test' }, { name: '', addr: 'bob@x.test' }],
    cc: [{ name: '', addr: 'me@shop.test' }], text: 'Hi', seen: true, body_loaded: true };
  shop.mail.thread({ account: 'shop', thread: 't1', messages: [order], reply_from: 'me@shop.test' });
  assert.match(shop.nodes.get('detail-pane').innerHTML, /to me, bob@x\.test, me/);
  shop.mail.key({ key: 'a' });
  const slot = () => shop.nodes.get('reply-slot').innerHTML;
  assert.match(slot(), /id="c-to" value="anna@x\.test"/);
  assert.match(slot(), /id="c-cc" value="bob@x\.test"/);
  assert.match(slot(), /<optgroup label="me@shop\.test">/);
  assert.match(slot(), /selected>me@shop\.test</);
  const from = shop.nodes.get('c-from');
  from.value = JSON.stringify(['shop', 'sales@brand.test']); from.fire('change');
  assert.equal(lastDraft().account, 'shop');
  assert.equal(lastDraft().from, 'sales@brand.test');
  // A removed alias falls back to the account's default.
  shop.mail.openDraft({ key: 'new:old', account: 'shop', from: 'gone@brand.test', mode: 'new', to: '', cc: '', bcc: '', subject: '', body: '', attachments: [] });
  assert.match(shop.nodes.get('detail-pane').innerHTML, /selected>sales@brand\.test</);
  // A refused message leaves the composer in use alone, and opens in a free one.
  const turnedDown = { key: 'new:no', account: 'shop', from: 'sales@brand.test', mode: 'new', to: 'z@x', cc: '', bcc: '', subject: 'Refused', body: '', attachments: [] };
  shop.mail.sendRefused({ id: 9, draft: turnedDown, error: 'Sender not allowed' });
  assert.doesNotMatch(shop.nodes.get('detail-pane').innerHTML, /Refused/);
  const idle = boot(html);
  idle.mail.setup({ ws: 'work', ai: true, accounts: shopAccounts });
  idle.mail.sendRefused({ id: 9, draft: turnedDown, error: 'Sender not allowed' });
  assert.match(idle.nodes.get('detail-pane').innerHTML, /value="Refused"/);
  assert.match(idle.nodes.get('detail-pane').innerHTML, /Sender not allowed/);
}

// A mail that answers nothing has the writer a reply has (AI-3), working from
// its recipients and subject.
function checkNewMailWriter(html) {
  const page = ai => {
    const p = boot(html);
    p.mail.setup({ ws: 'work', ai, accounts: [identity('acc', 'me@example.com')] });
    p.mail.inbox({ view: { new_senders: [], important: [], other: [] }, drafts: [] });
    p.mail.mailto('mailto:');
    return p;
  };
  assert.ok(!page(false).nodes.get('c-write'), 'no writer while Mail AI is off');

  const p = page(true);
  const pane = () => p.nodes.get('detail-pane').innerHTML;
  const asked = () => p.messages.filter(m => m.type === 'ai');
  const enter = () => p.keydown({ key: 'Enter', target: p.nodes.get('w-input') });
  const edit = (id, value) => { const el = p.nodes.get(id); el.value = value; el.fire('input'); };
  p.nodes.get('c-write').fire('click');
  assert.match(pane(), /placeholder="What should it say\?"/);
  enter();
  assert.equal(asked().length, 0, 'nothing says what to write yet');
  assert.ok(p.nodes.get('w-input'), 'the writer waits to be told');

  edit('c-to', 'Ann <ann@x>'); edit('c-subject', 'Day off');
  enter();
  const [{ key, request_id, ...ask }] = asked();
  assert.deepEqual(ask, { ws: 'work', type: 'ai', kind: 'draft', item: null, to: 'Ann <ann@x>', subject: 'Day off',
    text: '', body: '', from_account: 'acc', from: 'me@example.com' });

  // Another conversation opened meanwhile stops nothing: the text keeps
  // coming, and the mail opens from Drafts with it.
  p.mail.draftStream({ key, request_id, text: 'Hi', html: '<p>Hi</p>', done: false });
  p.mail.open('acc', 't1', false);
  p.mail.thread({ account: 'acc', thread: 't1', reply_from: 'me@example.com', messages: [{ id: 1, date: 1, subject: 'Plan', from: { addr: 'ann@x' }, to: [], cc: [], text: 'Hi', seen: true, body_loaded: true }] });
  assert.ok(!p.nodes.get('w-draft'), 'the conversation has no writer of its own');
  p.mail.draftStream({ key, request_id, text: 'Hi Ann', html: '<p>Hi Ann</p>', done: true });
  assert.ok(!p.messages.some(m => m.type === 'draft_stop'));
  const [stored] = storedDrafts(p.messages, 'work');
  assert.equal(stored.key, key);
  p.mail.draft(stored);
  assert.match(pane(), /value="Day off"[\s\S]*<p>Hi Ann<\/p>[\s\S]*data-w="keep"/);
  assert.match(pane(), /id="c-send" disabled/);

  // A forward still has none.
  p.mail.open('acc', 't1', false);
  p.keydown({ key: 'f' });
  assert.match(p.nodes.get('reply-slot').innerHTML, /Fwd: Plan/);
  assert.ok(!p.nodes.get('c-write'));
}

function checkSelection(html) {
  const accounts = [identity('acc', 'me@example.com'), identity('other', 'me@other.test')];
  const thread = (account, id) => ({ account, thread: id, from_addr: 'sender@example.com', subject: id, key: 1 });
  const first = thread('acc', 'same'), second = thread('acc', 'grouped'), third = thread('other', 'same');
  const group = { addr: 'sender@example.com', threads: [second, third, first], unread: 0 };
  const inbox = (important = [], other = []) => ({ view: { important, other, new_senders: [] } });
  const cmdA = { key: 'a', metaKey: true };
  function page(data) {
    const p = boot(html);
    p.mail.setup({ ws: 'work', accounts, ai: true });
    p.mail.inbox(structuredClone(data));
    p.list.focus();
    return p;
  }
  const count = p => p.nodes.get('sel-count').textContent;
  const actions = p => p.messages.filter(m => m.type === 'act');
  function checkAction(p, key, verb, rows) {
    const before = actions(p).length;
    p.keydown({ key, shiftKey: key === 'E' || key === '!' });
    assert.deepEqual(actions(p).slice(before), rows.length ? [{
      ws: 'work', type: 'act', verb, items: rows.map(({ account, thread }) => ({ account, thread })), until: null,
    }] : []);
  }

  const collapsed = page(inbox([], [group]));
  assert.doesNotMatch(collapsed.list.innerHTML, /role="option"/);
  assert.equal(collapsed.keydown(cmdA), true);
  assert.equal(count(collapsed), '3 selected', 'Cmd+A includes collapsed conversations');
  assert.match(collapsed.list.innerHTML, /class="row group selected\b/);
  checkAction(collapsed, 'e', 'done', [second, third, first]);

  const tapped = page(inbox([], [group]));
  tapped.mail.selectAll();
  assert.equal(count(tapped), '3 selected', 'Cmd+A sent by the key tap selects the list');

  const mixed = page({
    ...inbox([first], [group]),
    drafts: [{ key: 'new:1', account: 'acc', subject: 'Only a draft' }],
    scheduled: [{ id: 1, account: 'acc', at: 1 }],
  });
  for (let i = 0; i < 3; i++) mixed.keydown({ key: 'ArrowDown' });
  mixed.keydown({ key: 'Enter' }); // Expand the focused group.
  assert.match(mixed.list.innerHTML, /class="row group open\b/);
  mixed.keydown(cmdA);
  mixed.keydown(cmdA);
  assert.equal(count(mixed), '3 selected', 'Expanded copies are counted once per account and thread');
  assert.equal([...mixed.list.innerHTML.matchAll(/class="row[^"]*\bselected\b/g)].length, 5);
  checkAction(mixed, '!', 'spam', [first, second, third]);

  const brief = page(inbox());
  brief.mail.brief({ ws: 'work', groups: [{ title: 'First', items: [first] }, { title: 'Second', items: [second] }] });
  brief.keydown(cmdA);
  checkAction(brief, 'E', 'done', [first, second]);
  const noSelection = page(inbox());
  noSelection.mail.brief({ ws: 'work', groups: [{ title: 'First', items: [first] }, { title: 'Second', items: [second] }] });
  checkAction(noSelection, 'E', 'done', [first]);

  const results = page(inbox([first, second]));
  results.keydown(cmdA);
  results.search.focus();
  assert.equal(results.keydown(cmdA), false, 'Cmd+A in search still selects text');
  assert.equal(results.keydown({ key: 'e' }), false);
  assert.equal(actions(results).length, 0);
  results.search.value = 'invoice';
  results.keydown({ key: 'Enter' });
  assert.equal(count(results), '0 selected', 'Entering search drops inbox selection before results arrive');
  results.searchReply({ query: 'invoice', hits: [third], searching: true });
  results.keydown(cmdA);
  assert.equal(count(results), '1 selected');
  results.searchReply({ query: 'invoice', hits: [first], searching: false });
  assert.equal(count(results), '0 selected', 'A refreshed list drops disappeared selections');
  results.keydown(cmdA);
  checkAction(results, 'e', 'done', [first]);
  const pending = page(inbox([first]));
  pending.search.value = 'invoice';
  pending.search.focus();
  pending.keydown({ key: 'Enter' });
  pending.searchReply({ query: 'invoice', hits: [third], searching: false });
  pending.keydown(cmdA);
  pending.search.value = 'new query';
  pending.search.fire('input');
  for (const [id, fn] of pending.timers) { pending.timers.delete(id); fn(); }
  pending.keydown(cmdA);
  assert.equal(count(pending), '0 selected', 'Pending results cannot select a previous query');
  checkAction(pending, 'e', 'done', []);
  pending.searchReply({ query: 'new query', hits: [], searching: false });
  pending.keydown(cmdA);
  assert.equal(count(pending), '0 selected');
  checkAction(pending, '!', 'spam', []);

  const snoozed = page(inbox([first, second]));
  snoozed.keydown(cmdA);
  snoozed.keydown({ key: 'h' });
  snoozed.mail.inbox(inbox([second]));
  assert.equal(count(snoozed), '1 selected');
  snoozed.keydown({ key: '1' });
  assert.equal(actions(snoozed).length, 1);
  assert.equal(actions(snoozed)[0].verb, 'snooze');
  assert.deepEqual(actions(snoozed)[0].items, [{ account: 'acc', thread: 'grouped' }]);

  // The reader owns its actions even if a bulk selection is still visible in split view.
  for (const fullscreen of [false, true]) {
    const reader = page(inbox([first, second]));
    reader.mail.fullscreen(fullscreen);
    reader.keydown(cmdA);
    reader.keydown({ key: 'Enter' });
    assert.equal(reader.document.activeElement, reader.nodes.get('detail-pane'));
    checkAction(reader, '!', 'spam', [first]);

    const toolbar = page(inbox([first, second]));
    toolbar.mail.fullscreen(fullscreen);
    toolbar.keydown(cmdA);
    toolbar.keydown({ key: 'Enter' });
    const detail = toolbar.nodes.get('detail-pane');
    assert.match(detail.innerHTML, /data-act="snooze"/);
    const snooze = { dataset: { act: 'snooze' }, closest: s => s === '[data-act]' ? snooze : null,
      getBoundingClientRect: () => ({ left: 0, bottom: 0 }) };
    detail.fire('click', snooze);
    toolbar.keydown({ key: '1' });
    assert.equal(actions(toolbar).length, 1);
    assert.equal(actions(toolbar)[0].verb, 'snooze');
    assert.deepEqual(actions(toolbar)[0].items, [{ account: 'acc', thread: 'same' }]);
  }
  const split = page(inbox([first, second]));
  split.mail.fullscreen(true);
  split.keydown(cmdA);
  split.keydown({ key: 'Enter' });
  split.list.focus();
  checkAction(split, '!', 'spam', [first, second]);

  for (const selected of [false, true]) {
    const external = page(inbox([first, second]));
    external.mail.fullscreen(true);
    if (selected) external.keydown(cmdA);
    external.mail.focus(); // show_mail focuses the list before invoking open.
    external.mail.open(second.account, second.thread, false);
    checkAction(external, '!', 'spam', [second]);

    const readerBrief = page(inbox());
    readerBrief.mail.fullscreen(true);
    readerBrief.mail.brief({ ws: 'work', groups: [{ title: 'First', items: [first, second, third] }] });
    if (selected) readerBrief.keydown(cmdA);
    readerBrief.keydown({ key: 'Enter' });
    checkAction(readerBrief, 'E', 'done', [first]);
    checkAction(readerBrief, 'E', 'done', [second]);

    const listBrief = page(inbox());
    listBrief.mail.fullscreen(true);
    listBrief.mail.brief({ ws: 'work', groups: [{ title: 'First', items: [first, second] }, { title: 'Next', items: [third] }] });
    if (selected) listBrief.keydown(cmdA);
    listBrief.keydown({ key: 'Enter' });
    listBrief.list.focus();
    checkAction(listBrief, 'E', 'done', selected ? [first, second, third] : [first, second]);
  }

  const debounce = page(inbox());
  debounce.search.focus();
  debounce.search.value = 'A';
  debounce.keydown({ key: 'Enter' });
  debounce.searchReply({ query: 'A', hits: [second], searching: true });
  debounce.search.focus();
  debounce.search.value = 'B';
  debounce.search.fire('input');
  debounce.searchReply({ query: 'A', hits: [second], searching: false });
  assert.deepEqual(debounce.messages.filter(m => m.type === 'search').map(m => m.query), ['A']);
  debounce.keydown({ key: 'ArrowDown' });
  debounce.keydown(cmdA);
  checkAction(debounce, '!', 'spam', []);
  for (const [id, fn] of debounce.timers) { debounce.timers.delete(id); fn(); }
  assert.deepEqual(debounce.messages.filter(m => m.type === 'search').map(m => m.query), ['A', 'B']);
  debounce.searchReply({ query: 'B', hits: [third], searching: false });
  checkAction(debounce, '!', 'spam', [third]); // Normal unselected shortcut.
  debounce.search.value = 'C';
  debounce.search.fire('input');
  debounce.nodes.get('back-inbox').fire('click');
  for (const [id, fn] of debounce.timers) { debounce.timers.delete(id); fn(); }
  assert.deepEqual(debounce.messages.filter(m => m.type === 'search').map(m => m.query), ['A', 'B']);

  const replaced = page(inbox([first]));
  replaced.keydown(cmdA);
  replaced.mail.inbox(inbox([second, third]));
  checkAction(replaced, '!', 'spam', []);
  checkAction(replaced, '!', 'spam', []); // Repeating the key is not navigation.
  replaced.keydown({ key: 'ArrowDown' });
  checkAction(replaced, '!', 'spam', [third]);

  const refreshedBrief = page(inbox());
  const showBrief = t => refreshedBrief.mail.brief({ ws: 'work', groups: [{ title: 'First', items: [t] }] });
  showBrief(first);
  refreshedBrief.keydown(cmdA);
  showBrief(second);
  checkAction(refreshedBrief, 'E', 'done', []);
  refreshedBrief.keydown(cmdA);
  checkAction(refreshedBrief, 'E', 'done', [second]);

  const composer = page(inbox([first]));
  composer.mail.openDraft({ key: 'new:typing', account: 'acc', to: 'a@x', body: 'Words' });
  const body = composer.nodes.get('c-body');
  body.isContentEditable = true;
  body.focus();
  assert.equal(composer.keydown(cmdA), false, 'Cmd+A in a composer still selects text');
  assert.equal(count(composer), '0 selected');
}

function checkReplies(html) {
  const message = (id, from) => ({ id, date: 1, subject: 'Plan', from: { addr: from }, to: [{ addr: 'me@example.com' }, { addr: 'bo@x' }],
    cc: [{ addr: 'cy@x' }], text: 'Hi', seen: true, body_loaded: true });
  function page() {
    const p = boot(html);
    p.mail.setup({ ws: 'work', ai: true, accounts: [identity('acc', 'me@example.com')] });
    p.mail.inbox({ view: { new_senders: [], important: ['t1', 't2'].map(id => ({ account: 'acc', thread: id, from_addr: 'ann@x', subject: id, key: 1 })), other: [] }, drafts: [] });
    p.list.focus();
    return p;
  }
  const opened = (p, id, draft) => p.mail.thread({ account: 'acc', thread: id, messages: [message(1, 'ann@x')], reply_from: 'me@example.com', draft });
  const saved = p => p.messages.filter(m => m.type === 'save_draft').pop().draft;
  // A reply to one person already begun, then Reply all: everyone is on it.
  for (const [draft, cc] of [
    [{ mode: 'reply', to: 'ann@x', cc: '' }, 'bo@x, cy@x'],
    [{ mode: 'reply', to: 'Ann <ANN@x>', cc: 'Bo <bo@x>, new@x' }, 'Bo <bo@x>, new@x, cy@x'],
    [{ mode: 'reply', to: 'ann@x', cc: '', bcc: 'cy@x' }, 'bo@x'],
    // Taken out of a reply to all on purpose: still out.
    [{ mode: 'all', to: 'ann@x', cc: 'bo@x' }, 'bo@x'],
  ]) {
    const p = page();
    p.mail.open('acc', 't1', false);
    opened(p, 't1', { key: 'reply:acc:t1', account: 'acc', thread: 't1', thread_account: 'acc', message: 1, subject: 'Re: Plan', body: 'Begun', bcc: '', attachments: [], ...draft });
    p.mail.key({ key: 'Escape' });
    p.keydown({ key: 'a' });
    const body = p.nodes.get('c-subject');
    assert.ok(body, 'the composer is open');
    body.fire('input');
    assert.equal(saved(p).cc, cc);
    assert.equal(saved(p).to, draft.to);
    assert.equal(saved(p).body, 'Begun');
  }

  // Reply pressed while one conversation loads does not open on the next.
  const p = page();
  p.keydown({ key: 'r' });
  p.mail.open('acc', 't2', false);
  opened(p, 't2');
  assert.ok(!p.nodes.get('c-send'), 'no reply opens on another conversation');
  // On the one it was pressed for, it does.
  const q = page();
  q.keydown({ key: 'r' });
  opened(q, 't1');
  assert.ok(q.nodes.get('c-send'));

  // A brief that ends while another workspace shows is there on the way back.
  const go = (p, ws) => p.mail.setup({ ws, ai: true, accounts: [identity('acc', 'me@example.com')] });
  for (const end of ['fail', 'done']) {
    const b = page();
    b.nodes.get('brief-btn').fire('click');
    assert.match(b.list.innerHTML, /Sorting your inbox/);
    go(b, 'other');
    if (end === 'fail') b.mail.briefFailed({ ws: 'work', message: 'No answer' });
    else b.mail.brief({ ws: 'work', groups: [{ title: 'Today', items: [{ account: 'acc', thread: 't1', from_addr: 'ann@x', subject: 'Sorted', key: 1 }] }] });
    assert.doesNotMatch(b.list.innerHTML, /No answer|Sorted/);
    go(b, 'work');
    assert.doesNotMatch(b.list.innerHTML, /Sorting your inbox/);
    assert.match(b.list.innerHTML, end === 'fail' ? /No answer/ : /Sorted/);
  }

  const m = page();
  m.mail.mailto('mailto:a@x?cc=b@x&bcc=c@x&subject=S&body=one%0D%0Atwo%20%3Cb%3E');
  assert.match(m.nodes.get('detail-pane').innerHTML, /value="b@x"/);
  assert.match(m.nodes.get('detail-pane').innerHTML, /value="c@x"/);
  assert.match(m.nodes.get('detail-pane').innerHTML, /one<br>two &lt;b&gt;/);
  m.mail.mailto('mailto:a@x');
  assert.doesNotMatch(m.nodes.get('detail-pane').innerHTML, /null|undefined/);
}

function checkSearchRefresh(html) {
  const { mail, messages, timers, search, list, keydown, nodes } = boot(html);
  const flush = () => { for (const [id, fn] of timers) { timers.delete(id); fn(); } };
  const searches = () => messages.filter(m => m.type === 'search');
  const lastSearch = () => searches().pop();
  const setup = ws => mail.setup({ ws, accounts: [identity('acc', 'me@example.com')] });
  const enter = () => { search.focus(); keydown({ key: 'Enter' }); };
  const hit = subject => ({ account: 'acc', thread: 't1', subject, key: 1 });
  function reply(req, hits = [], searching = false, error = null) {
    mail.search({ id: req.id, query: req.query, hits, searching, error });
  }

  setup('work');
  search.value = 'invoice';
  enter();
  const old = lastSearch();
  enter();
  const current = lastSearch();
  assert.ok(current.id > old.id);
  mail.changed();
  flush(); // Before even the cached reply arrives.
  assert.equal(searches().length, 2);
  reply(current, [], true);
  reply(old, [hit('Ignored old result')]);
  mail.changed();
  mail.changed();
  flush();
  assert.equal(searches().length, 2, 'An old final reply cannot clear the current search');
  assert.match(list.innerHTML, /Searching all mail…/);
  assert.doesNotMatch(list.innerHTML, /Ignored old result/);

  mail.changed();
  reply(current, [hit('Stale invoice')], false, 'Archive offline');
  const reread = lastSearch();
  assert.ok(reread.id > current.id);
  assert.deepEqual(reread, { ws: 'work', type: 'search', id: reread.id, query: 'invoice', server: false });
  flush();
  assert.equal(searches().length, 3, 'Dirty changes coalesce into one cache-only reread');
  assert.match(list.innerHTML, /Stale invoice/);
  reply(reread, [hit('Fresh invoice')]);
  assert.match(list.innerHTML, /Fresh invoice/);
  assert.doesNotMatch(list.innerHTML, /Stale invoice|Searching all mail…/);
  assert.match(list.innerHTML, /role="alert">Archive offline/);

  mail.changed();
  flush();
  assert.equal(searches().length, 4, 'A change after completion refreshes the results');
  assert.equal(lastSearch().server, true);
  const refreshing = lastSearch();
  mail.changed();
  search.value = 'receipt';
  search.fire('input');
  reply(refreshing, [hit('Wrong query')]);
  flush(); // The refresh timer runs before the input debounce.
  assert.deepEqual(searches().slice(4).map(m => [m.query, m.server]), [['receipt', true]]);
  assert.doesNotMatch(list.innerHTML, /Wrong query/);

  const beforeSwitch = lastSearch();
  mail.openDraft({ key: 'new:refresh', account: 'acc', mode: 'new', subject: 'Draft subject', body: '', attachments: [] });
  const subject = nodes.get('c-subject');
  subject.value = 'Unsent edit'; subject.fire('input');
  mail.changed();
  setup('other');
  const beforeFlush = messages.length;
  flush();
  assert.equal(messages.length, beforeFlush, 'Switching workspaces cancels the old refresh timer');
  setup('work');
  const restored = lastSearch();
  assert.equal(restored.query, 'receipt');
  assert.ok(restored.id > beforeSwitch.id);
  reply(beforeSwitch, [hit('Wrong workspace generation')]);
  assert.doesNotMatch(list.innerHTML, /Wrong workspace generation/);
  mail.changed();
  reply(restored);
  assert.equal(lastSearch().server, false);
  reply(lastSearch(), [hit('Fresh receipt')]);
  assert.match(list.innerHTML, /Fresh receipt/);
  assert.match(nodes.get('detail-pane').innerHTML, /value="Unsent edit"/);
}

function checkSearch(html) {
  checkSelection(html);
  checkReplies(html);
  checkSearchRefresh(html);
  const page = boot(html);
  const { nodes, messages, timers, mail, search, list, searchReply } = page;
  const last = () => messages[messages.length - 1];
  function setup(ws) { mail.setup({ ws, ai: true, accounts: [identity('acc', 'me@example.com')] }); }
  function type(query, finish = true) {
    search.value = query; search.fire('input');
    for (const [id, fn] of timers) { timers.delete(id); fn(); }
    if (finish) searchReply({ query, hits: [], searching: false, error: null });
  }
  function ask() { nodes.get('ask-ai').fire('click'); return last(); }
  function ready(request, query = 'from:Anna invoice', ws = 'work') {
    mail.searchReady({ ws, id: request.id, query });
  }

  setup('work'); type('invoice', false);
  assert.ok(Number.isSafeInteger(last().id));
  assert.deepEqual(last(), { ws: 'work', type: 'search', id: last().id, query: 'invoice', server: true });
  assert.match(list.innerHTML, /Results · All mail/);
  searchReply({ query: 'invoice', hits: [], searching: true, error: null });
  assert.match(list.innerHTML, /Searching all mail…/);
  assert.doesNotMatch(list.innerHTML, /Nothing found/);
  searchReply({ query: 'invoice', hits: [], searching: false, error: null });
  assert.doesNotMatch(list.innerHTML, /Searching all mail…/);
  assert.match(list.innerHTML, /Nothing found/);
  mail.changed();
  for (const [id, fn] of timers) { timers.delete(id); fn(); }
  searchReply({ query: 'invoice', hits: [], searching: false, error: 'Archive <offline>' });
  assert.match(list.innerHTML, /role="alert">Archive &lt;offline&gt;/);
  search.value = 'new query'; search.fire('input');
  searchReply({ query: 'invoice', hits: [], searching: false, error: 'Stale failure' });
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
  assert.ok(Number.isSafeInteger(last().id));
  assert.deepEqual(last(), { ws: 'work', type: 'search', id: last().id, query: 'from:Anna invoice', server: true });
  ready(first, 'from:Duplicate');
  assert.equal(search.value, 'from:Anna invoice');
  searchReply({ query: search.value, hits: [], searching: false, error: null });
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
  assert.ok(Number.isSafeInteger(last().id));
  assert.deepEqual(last(), { ws: 'work', type: 'search', id: last().id, query: 'invoice', server: true });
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
  function team() { mail.setup({ ws: 'team', accounts: [identity('from', 'from@example.com'), identity('owner', 'owner@example.com')] }); }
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
  assert.deepEqual(last(), { ws: 'team', type: 'draft', key: reply.key });
  openStored({ messages, mail }, [reply]);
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
  mail.setup({ws: 'team', accounts: [identity('from', 'from@example.com')]});
  assert.ok(!nodes.get('panel').classList.contains('detail'), 'revoked account cannot be restored');
  assert.ok(messages.every(message => message.type !== 'ai'));

  // ── Draft durability ───────────────────────────────────────────────────────
  // Every edit reaches the store as it is typed, so leaving, closing at once,
  // a send that cannot go or a restart keeps it all, until Discard or Send.
  setup('work');
  nodes.get('back-inbox').fire('click'); // the workspace was left in its search
  mail.openDraft({ key: 'new:kept', account: 'acc', mode: 'new', to: '', cc: '', bcc: '', subject: '', body: '', attachments: [] });
  const saves = () => messages.filter(m => m.ws === 'work' && m.type === 'save_draft' && m.draft.key === 'new:kept');
  const saved = () => saves()[saves().length - 1];
  const kept = () => saved().draft;
  const edit = (at, id, value) => { const el = at.nodes.get(id); el.value = value; el.fire('input'); };
  edit(page, 'c-to', 'to@x'); edit(page, 'c-subject', 'Typed, then gone at once');
  const typed = nodes.get('c-body'); typed.innerHTML = 'Rich <b>text</b>'; typed.fire('input');
  assert.equal(kept().to, 'to@x');
  assert.equal(kept().subject, 'Typed, then gone at once');
  assert.match(kept().body, /Rich <b>text<\/b>/);
  // Attachments travel once, not with every word typed after them.
  const shot = { name: 'shot.png', mime: 'image/png', data: 'QUJD' };
  mail.files('new:kept', [shot]);
  assert.deepEqual(kept().attachments, [shot]);
  edit(page, 'c-subject', 'Typed more');
  assert.equal(kept().subject, 'Typed more');
  assert.equal(saved().keep_attachments, true);
  assert.equal(kept().attachments, undefined);
  // Escape at once: the words are already kept, and the list has the draft.
  nodes.get('c-subject').focus(); mail.key({ key: 'Escape' });
  assert.ok(!nodes.get('panel').classList.contains('detail'));
  const whole = Object.assign({}, kept(), { attachments: [shot] });
  mail.inbox({ view: { new_senders: [], important: [], other: [] }, drafts: [whole] });
  assert.match(list.innerHTML, /Typed more/);
  list.listeners.get('click')[0]({ target: { closest: s => s === '.row' ? { dataset: { i: '0' } } : null } });
  openStored(page, [whole]);
  assert.match(nodes.get('detail-pane').innerHTML, /value="Typed more"/);
  assert.match(nodes.get('detail-pane').innerHTML, /shot\.png/);
  // A send that cannot go leaves the draft open and kept, as typed.
  edit(page, 'c-to', '');
  nodes.get('c-send').fire('click');
  assert.match(nodes.get('detail-pane').innerHTML, /Add a recipient\./);
  assert.ok(!messages.some(m => m.type === 'send'));
  assert.equal(kept().to, '');
  edit(page, 'c-to', 'to@x');

  // Restart: a new page has only the store, and the workspace's newest draft
  // comes back as it was left.
  const accounts = [identity('acc', 'me@example.com')];
  const view = { new_senders: [], important: [], other: [] };
  const again = boot(html);
  again.mail.setup({ ws: 'work', ai: true, accounts });
  // The list can be a refresh behind, and never has the files.
  again.mail.inbox({ view, drafts: storedDrafts(messages, 'work').map(d => Object.assign({}, d, { subject: 'Older words', attachments: [] })) });
  again.list.listeners.get('click')[0]({ target: { closest: s => s === '.row' ? { dataset: { i: '0' } } : null } });
  openStored(again, storedDrafts(messages, 'work'));
  const pane = again.nodes.get('detail-pane').innerHTML;
  assert.ok(again.nodes.get('panel').classList.contains('detail'));
  assert.match(pane, /value="Typed more"/);
  assert.match(pane, /value="to@x"/);
  assert.match(pane, /Rich <b>text<\/b>/);
  assert.match(pane, /shot\.png/);
  // Words typed into it do not send the store its own attachments again.
  edit(again, 'c-subject', 'Resumed');
  const resumed = again.messages.filter(m => m.type === 'save_draft').pop();
  assert.equal(resumed.draft.subject, 'Resumed');
  assert.equal(resumed.keep_attachments, true);

  // A reply under its conversation is kept the same way. Closed at once and
  // reopened, it shows the last words typed, not the copy from when the
  // conversation loaded.
  const note = { id: 9, date: 1, subject: 'Plan', from: { addr: 'a@x' }, to: [], cc: [], text: 'Context', seen: true, body_loaded: true };
  again.mail.open('acc', 't9', false);
  again.mail.thread({ account: 'acc', thread: 't9', messages: [note] });
  again.mail.key({ key: 'r' });
  const replyBody = again.nodes.get('c-body');
  replyBody.innerHTML = 'Typed <i>reply</i>'; replyBody.fire('input');
  const replySaves = () => again.messages.filter(m => m.type === 'save_draft' && m.draft.key === 'reply:acc:t9');
  assert.match(replySaves().pop().draft.body, /Typed <i>reply<\/i>/);
  again.nodes.get('c-body').focus(); again.mail.key({ key: 'Escape' });
  again.mail.key({ key: 'r' });
  assert.match(again.nodes.get('reply-slot').innerHTML, /Typed <i>reply<\/i>/);

  // Restart again: the reply, now the newest, is back under its conversation.
  const third = boot(html);
  third.mail.setup({ ws: 'work', ai: true, accounts });
  // The store carries over from the page before.
  const left = storedDrafts(messages.concat(again.messages), 'work');
  third.mail.inbox({ view, drafts: left });
  // Rust sends a conversation back with its stored reply.
  third.mail.open('acc', 't9', false);
  third.mail.thread({ account: 'acc', thread: 't9', messages: [note], draft: left.find(d => d.key === 'reply:acc:t9') });
  assert.match(third.nodes.get('reply-slot').innerHTML, /Typed <i>reply<\/i>/);
  // Discard is final: its delete follows the last save, and no save follows it.
  const before = third.messages.length;
  third.nodes.get('c-discard').fire('click');
  assert.deepEqual(third.messages.slice(before).filter(m => m.type !== 'inbox'),
    [{ ws: 'work', type: 'delete_draft', key: 'reply:acc:t9' }]);
  assert.equal(third.nodes.get('reply-slot').innerHTML, '');
  // A copy read before Discard, arriving after: it does not bring the reply back.
  third.mail.thread({ account: 'acc', thread: 't9', messages: [note], draft: left.find(d => d.key === 'reply:acc:t9'), peek: true });
  third.mail.key({ key: 'r' });
  assert.doesNotMatch(third.nodes.get('reply-slot').innerHTML, /Typed <i>reply<\/i>/);
  third.mail.key({ key: 'Escape' });
  // Send carries the whole draft, attachments included, and a cancelled send
  // brings the draft back whole.
  third.list.listeners.get('click')[0]({ target: { closest: s => s === '.row' ? { dataset: { i: '0' } } : null } });
  openStored(third, left);
  assert.match(third.nodes.get('detail-pane').innerHTML, /Resumed/);
  third.nodes.get('c-send').fire('click');
  const sent = third.messages.filter(m => m.type === 'send').pop();
  assert.equal(sent.draft.subject, 'Resumed');
  assert.deepEqual(sent.draft.attachments, [shot]);
  assert.ok(!third.nodes.get('panel').classList.contains('detail'));
  third.mail.queued({ id: 5, at: 0, key: 'new:kept', later: false });
  third.mail.cancelled({ id: 5, ok: true });
  const back = third.messages.filter(m => m.type === 'save_draft').pop();
  assert.equal(back.draft.subject, 'Resumed');
  assert.deepEqual(back.draft.attachments, [shot]);
  assert.ok(third.nodes.get('panel').classList.contains('detail'));
  // A file still reading when Discard is pressed: it does not bring the draft back.
  third.nodes.get('composer').listeners.get('drop')[0]({ preventDefault() {}, dataTransfer: { types: ['Files'], files: [{ name: 'late.pdf', type: 'application/pdf' }] } });
  third.nodes.get('c-discard').fire('click');
  const afterDiscard = third.messages.length;
  for (const [id, fn] of third.timers) { third.timers.delete(id); fn(); }
  assert.deepEqual(third.messages.slice(afterDiscard).filter(m => m.type === 'save_draft'), []);
  assert.deepEqual(storedDrafts(third.messages, 'work'), []);

  // ── The conversation's reply stays its own ───────────────────────────────
  const fourth = boot(html);
  fourth.mail.setup({ ws: 'work', ai: true, accounts });
  fourth.mail.inbox({ view, drafts: [] });
  fourth.mail.open('acc', 't9', false);
  fourth.mail.thread({ account: 'acc', thread: 't9', messages: [note] });
  const write = words => { const el = fourth.nodes.get('c-body'); el.innerHTML = words; el.fire('input'); };
  const escape = () => { fourth.nodes.get('c-body').focus(); fourth.mail.key({ key: 'Escape' }); };
  const slot = () => String(fourth.nodes.get('reply-slot').innerHTML);
  const lastReply = () => fourth.messages.filter(m => m.type === 'save_draft' && m.draft.key === 'reply:acc:t9').pop();
  fourth.mail.key({ key: 'r' });
  write('Reply first');
  // Sync can return the last stored draft while the next edit is still in flight.
  const storedReply = lastReply().draft;
  const bodyBeforeRefresh = fourth.nodes.get('c-body');
  bodyBeforeRefresh.focus();
  write('Latest <i>typing</i>');
  assert.match(fourth.list.innerHTML, /Inbox zero/);
  const beforeRefresh = fourth.messages.length;
  fourth.mail.changed();
  for (const [id, fn] of fourth.timers) { fourth.timers.delete(id); fn(); }
  assert.deepEqual(fourth.messages.slice(beforeRefresh), [{ ws: 'work', type: 'inbox' }]);
  fourth.mail.inbox({ view: { ...view, important: [{ account: 'acc', thread: 'new-mail',
    from_addr: 'new@x', subject: 'New mail arrived', date: 2 }] }, drafts: [storedReply] });
  assert.match(fourth.list.innerHTML, /New mail arrived/);
  assert.doesNotMatch(fourth.list.innerHTML, /Inbox zero/);
  assert.equal(fourth.nodes.get('c-body'), bodyBeforeRefresh);
  assert.equal(fourth.document.activeElement, bodyBeforeRefresh);
  assert.equal(bodyBeforeRefresh.innerHTML, 'Latest <i>typing</i>');
  // A file still reading when the reply is closed and opened again: it joins
  // the copy now open, and the words typed there are the ones kept.
  fourth.nodes.get('composer').listeners.get('drop')[0]({ preventDefault() {}, dataTransfer: { types: ['Files'], files: [{ name: 'late.pdf', type: 'application/pdf' }] } });
  escape();
  fourth.mail.key({ key: 'r' });
  write('Reply first, then more');
  for (const [id, fn] of fourth.timers) { fourth.timers.delete(id); fn(); }
  assert.match(lastReply().draft.body, /then more/);
  assert.deepEqual(lastReply().draft.attachments.map(a => a.name), ['late.pdf']);
  assert.match(slot(), /late\.pdf/);
  // A forward written from the conversation, then discarded, is not its
  // reply: `r` still reopens the reply typed before it.
  escape();
  fourth.mail.key({ key: 'f' });
  write('Forwarded words');
  fourth.nodes.get('c-discard').fire('click');
  fourth.mail.key({ key: 'r' });
  assert.match(slot(), /Reply first, then more/);
  // A full copy of the conversation read before Discard, arriving after it:
  // the discarded reply does not open again.
  const stale = Object.assign({}, lastReply().draft, { body: 'Reply first, then more', attachments: [] });
  fourth.nodes.get('c-discard').fire('click');
  fourth.mail.thread({ account: 'acc', thread: 't9', messages: [note], draft: stale });
  assert.doesNotMatch(slot(), /Reply first/);
  // An agent's draft of the reply is the conversation's from then on: closed
  // unedited, `r` reopens it instead of starting an empty one over it.
  fourth.mail.openDraft(Object.assign({}, stale, { body: 'Agent wrote this' }));
  escape();
  fourth.mail.key({ key: 'r' });
  assert.match(slot(), /Agent wrote this/);

  // ── Taken back ───────────────────────────────────────────────────────────
  // A reminder turned off stays off when the send is undone.
  const fifth = boot(html);
  fifth.mail.setup({ ws: 'work', ai: true, accounts });
  fifth.mail.inbox({ view, drafts: [] });
  fifth.mail.openDraft({ key: 'new:rem', account: 'acc', mode: 'new', to: 'to@x', cc: '', bcc: '', subject: 'Reminded', body: 'Words', attachments: [], remind_after: 259200 });
  const paneOf = page => String(page.nodes.get('detail-pane').innerHTML);
  assert.match(paneOf(fifth), /Remind: 3 days/);
  fifth.nodes.get('c-remind').fire('click');
  fifth.list.focus();
  fifth.mail.key({ key: '4' }); // Don't remind
  assert.doesNotMatch(paneOf(fifth), /Remind: /);
  fifth.nodes.get('c-send').fire('click');
  fifth.mail.queued({ id: 7, at: 0, key: 'new:rem', later: false });
  fifth.mail.cancelled({ id: 7, ok: true });
  assert.match(paneOf(fifth), /value="Reminded"/);
  assert.doesNotMatch(paneOf(fifth), /Remind: /);
  assert.equal(fifth.messages.filter(m => m.type === 'save_draft').pop().draft.remind_after, null);
  // Cancelled while a newer reply holds the conversation's draft: it comes back
  // beside it, not over it.
  fifth.nodes.get('c-send').fire('click');
  fifth.mail.queued({ id: 8, at: 0, key: 'new:rem', later: false });
  fifth.mail.cancelled({ id: 8, ok: true, draft: { key: 'new:beside', account: 'acc', subject: 'Reminded' } });
  assert.equal(fifth.messages.filter(m => m.type === 'save_draft').pop().draft.key, 'new:beside');
  // A scheduled message cancelled by a page that no longer holds its draft
  // (a restart since): Rust hands the draft back, and it opens whole.
  const sixth = boot(html);
  sixth.mail.setup({ ws: 'work', ai: true, accounts });
  sixth.mail.inbox({ view, drafts: [] });
  sixth.mail.cancelled({ id: 3, ok: true, draft: { key: 'new:later', account: 'acc', mode: 'new', to: 'to@x', cc: '', bcc: '', subject: 'Sent later', body: 'Words', attachments: [shot] } });
  assert.match(paneOf(sixth), /value="Sent later"/);
  assert.match(paneOf(sixth), /shot\.png/);
}
