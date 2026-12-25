//! Builders for the injected DOM-interaction scripts used by the MCP tools
//! (click / hover / type / press_key / select_option / scroll).
//!
//! All scripts share one actionability pipeline, modelled on Playwright's
//! auto-waiting:
//!
//! 1. **Resolve** the target (`@ref` from `window.__octoweb_refs` or a CSS
//!    selector), retrying until the deadline — elements that appear late
//!    (lazy render, route transition) are found instead of erroring.
//!    `stale` refs and `invalid:` selectors fail fast: they never self-heal.
//! 2. **Stabilise** (click/hover only): wait until the bounding box stops
//!    moving between ticks. If the deadline hits while still moving
//!    (carousels never settle), act anyway — acting beats erroring.
//! 3. **Occlusion check** (click only): `elementFromPoint` at the click
//!    point must hit the element or something inside/around it, otherwise
//!    retry (overlays animating out) and finally report `occluded:<desc>`
//!    so the AI knows *what* to dismiss.
//! 4. **Act**. Pointer and key actions do NOT dispatch synthetic events any
//!    more: the harness only *locates* the target (top-document CSS px) and
//!    Rust delivers a trusted native event (native_input.rs). Typing does
//!    the same for short single-line text (`TypeMode::Paced`); longer text
//!    and `select_option` set the value in JS.
//! 5. **Effect capture**. Before acting, `__pre()` records URL, title,
//!    focus, dialogs and network position and starts a MutationObserver.
//!    After the action settles, `diff()` reports what changed — the AI gets
//!    "added text: Request sent" instead of "clicked successfully".
//!
//! The scripts evaluate to a `Promise<string>` — same mechanism as
//! `readiness_js` — resolving to `'true'` (plain success), `'true|<json>'`
//! (success + effect summary), `'{"x":..}'` (located target), or a status
//! string understood by `mcp::interpret_dom_result`.
//!
//! Timers use `setTimeout`, never `requestAnimationFrame`: rAF is suspended
//! in hidden webviews, and MCP-driven tabs are background tabs by design.

use crate::mcp::output::ScrollPosition;

/// How long an action retries before reporting its last failure reason.
pub const RETRY_MS: u64 = 2500;

/// Watchdog ceiling for action callbacks: retry window + expectation poll +
/// page-load slack. Only hit when the JS callback is discarded outright.
pub const WATCHDOG_MS: u64 = RETRY_MS + SETTLE_MS + 5000;

/// How long after an action we watch the page before summarising its effect
/// when no expectation is given. Long enough for XHR round-trips on a LAN and
/// framework re-renders, short enough that every click doesn't feel sluggish.
pub const EFFECT_MS: u64 = 450;

/// Max time to poll for a supplied `expect` condition before reporting it
/// unmet. Matches the feel of an explicit wait without a separate call.
pub const SETTLE_MS: u64 = 6000;

/// Keystroke budget per character. A slow rich editor takes ~4 ms per key
/// (LinkedIn: 975 chars in ~4 s); 2.5× that leaves room for a slower page.
/// The wait ends as soon as the last keystroke lands, so the budget is only a
/// ceiling for a page that keeps receiving keys.
pub const KEY_BUDGET_MS: u64 = 10;

/// Floor of the keystroke wait, for short text.
pub const KEY_WAIT_MIN_MS: u64 = 3000;

/// Stop waiting early once no keyup has arrived for this long: the page
/// swallowed one, or the character had no key code. A slow editor still
/// delivers a keyup every few ms, so it never looks stalled.
pub const KEY_STALL_MS: u64 = 1500;

/// Ceiling on waiting for `chars` trusted keystrokes to reach the page.
pub fn key_wait_ms(chars: usize) -> u64 {
	(chars as u64 * KEY_BUDGET_MS).max(KEY_WAIT_MIN_MS)
}

/// Watchdog for a `browser_type` of `chars` characters: the action watchdog
/// plus the keystroke wait, and the typing itself at its slowest pace.
pub fn type_watchdog_ms(chars: usize, mode: TypeMode) -> u64 {
	let typing = match mode {
		TypeMode::Paced => (chars as f64 * 60_000.0 / TYPE_CPM_MIN) as u64,
		TypeMode::Paste | TypeMode::Keys => 0,
	};
	WATCHDOG_MS + key_wait_ms(chars) + typing
}

/// How `browser_type` enters text.
///
/// The assistant should use a site the way its user does. A value set by
/// script fires one `input` event and no key events, so whatever a site does
/// while someone types never ran. The uneven pace is a typist's rhythm, not a
/// way past bot checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeMode {
	/// Trusted keystrokes at a typist's pace, so the page's own typing
	/// behaviour runs: suggestions, masks, as-you-type checks.
	Paced,
	/// The whole text at once, as a paste.
	Paste,
	/// Trusted keystrokes as fast as the page takes them.
	Keys,
}

/// Pace of [`TypeMode::Paced`], in characters per minute: each text gets a
/// speed in this range.
const TYPE_CPM_MIN: f64 = 500.0;
const TYPE_CPM_MAX: f64 = 700.0;

/// How far one keystroke's gap strays from the text's speed, either way.
const TYPE_JITTER: f64 = 0.35;

/// Longest text typed at a pace (about half a minute). Past it a person
/// pastes too, and the caller would be left waiting.
const PACED_MAX_CHARS: usize = 300;

/// The mode `text` is entered with when the caller names none. A line break is
/// never typed: Enter submits a field and sends in most chat boxes; Tab would
/// leave the field.
pub fn auto_mode(text: &str) -> TypeMode {
	if text.chars().count() <= PACED_MAX_CHARS && !text.chars().any(char::is_control) {
		TypeMode::Paced
	} else {
		TypeMode::Paste
	}
}

/// When each of `chars` keystrokes is due, in ms from the start. The gaps are
/// uneven, but the whole text takes exactly what its speed says, however short.
pub fn typing_schedule(chars: usize) -> Vec<u64> {
	let cpm = TYPE_CPM_MIN + (TYPE_CPM_MAX - TYPE_CPM_MIN) * random();
	let gaps: Vec<f64> = (0..chars)
		.map(|_| 1.0 - TYPE_JITTER + 2.0 * TYPE_JITTER * random())
		.collect();
	let scale = chars as f64 * 60_000.0 / cpm / gaps.iter().sum::<f64>();
	let mut at = 0.0;
	gaps.iter()
		.map(|gap| {
			at += gap * scale;
			at.ceil() as u64
		})
		.collect()
}

/// 0.0 to 1.0, from std's randomly seeded hasher: typing rhythm needs no more.
fn random() -> f64 {
	use std::hash::{BuildHasher, Hasher};
	let bits = std::collections::hash_map::RandomState::new().build_hasher().finish();
	bits as f64 / u64::MAX as f64
}

/// Before each paced keystroke: wait `wait_ms`, then say whether run `id`
/// still has the keyboard — `'ok'`, or why not.
pub fn typing_step_script(id: u64, wait_ms: u64) -> String {
	format!(
		"new Promise(function(r){{ setTimeout(function(){{ var t = window.__octoweb_typing; \
		 r(!t ? 'the page changed' : t.id !== {id} ? 'another action started typing' : t.check()); }}, {wait_ms}); }})"
	)
}

/// Is an expectation satisfied right now? `exp` is {kind, value} or null.
const CHECK_JS: &str = r#"// What `root` shows. A shadow root has no innerText of its own, and a child that
    // is not rendered answers with all its source text, so those are left out.
    function rootText(root) {
      if (!root.host) return root.body ? root.body.innerText : '';
      var view = root.host.ownerDocument.defaultView;
      return Array.prototype.map.call(root.childNodes, function (c) {
        if (c.nodeType === 3) return c.data;
        return c.nodeType === 1 && view.getComputedStyle(c).display !== 'none' ? c.innerText || '' : '';
      }).join('\n');
    }
    // `roots`: the documents and shadow roots around the target; the top document when absent.
    function check(exp, roots) {
      if (!exp) return true;
      // innerText forces a layout flush and walks the document — only the two
      // text kinds need it, and the callers poll.
      var v = exp.value;
      var all = roots || [document];
      function shows() { return all.some(function (r) { return rootText(r).indexOf(v) !== -1; }); }
      function has() { return all.some(function (r) { return !!r.querySelector(v); }); }
      if (exp.kind === 'text') return shows();
      if (exp.kind === 'text_gone') return !shows();
      if (exp.kind === 'url') return location.href.indexOf(v) !== -1;
      if (exp.kind === 'selector') { try { return has(); } catch (e) { return false; } }
      if (exp.kind === 'selector_gone') { try { return !has(); } catch (e) { return false; } }
      return true;
    }"#;

/// How long the page an action led to gets to meet the action's `expect` once
/// it has settled.
pub const ARRIVAL_EXPECT_MS: u64 = 3000;

/// Wait until the page an action led to has settled, then for `expect` to hold
/// on it. Resolves to `{readiness, title, met}`.
pub fn arrival_script(expect: Option<&str>) -> String {
	format!(
		"(function () {{
  {CHECK_JS}
  // Nothing says where on the new page to look: every open shadow root and readable frame counts.
  function everyRoot(root, found) {{
    found.push(root);
    Array.prototype.forEach.call(root.querySelectorAll('*'), function (e) {{
      var inner = e.shadowRoot;
      try {{ inner = inner || e.contentDocument; }} catch (_) {{}}
      if (inner) everyRoot(inner, found);
    }});
    return found;
  }}
  var exp = {exp};
  return ({readiness}).then(function (r) {{
    var until = performance.now() + {ARRIVAL_EXPECT_MS};
    return new Promise(function (done) {{
      (function poll() {{
        var met = !exp || check(exp, everyRoot(document, []));
        if (met || performance.now() >= until) return done({{ readiness: r, title: document.title, met: met }});
        setTimeout(poll, 100);
      }})();
    }});
  }});
}})()",
		exp = expect_json(expect),
		readiness = crate::readiness_js::READINESS_JS
	)
}

/// Effect-capture helpers, shared by the harness and the standalone effect
/// probe. Installs `window.__octoweb_pre` with a `diff()` method.
const EFFECT_PRE_JS: &str = r#"
  // `el`: the target, or null for the top document alone. `exp`: the expectation,
  // judged here, before the action, to tell a condition the action met from one that
  // held already.
  function __pre(el, exp) {
    try { if (window.__octoweb_pre && window.__octoweb_pre.mo) window.__octoweb_pre.mo.disconnect(); } catch (e) {}
    // A readback belongs to the write that armed it, never to a later action.
    try { delete window.__octoweb_verify; } catch (e) {}
    // Trusted keystrokes (native_input::type_text) reach the page one IPC
    // round trip at a time, and evaluateJavaScript overtakes that queue — so
    // an effect probe sent right after typing reads a half-typed field, and so
    // does the caller's next tool call. Counting keyups on a stable global
    // (capture phase, so a handler calling stopPropagation cannot hide them)
    // lets settle wait for the last one instead of racing it.
    if (!window.__octoweb_keys) {
      window.__octoweb_keys = { want: 0, got: 0 };
      document.addEventListener('keyup', function () { window.__octoweb_keys.got++; }, true);
    }
    // A MutationObserver, innerText and querySelector all stop at a shadow root
    // and at a frame, so each one on the way up from the target is watched too.
    var path = [document];
    for (var n = el; n; ) {
      var root = n.getRootNode();
      if (root !== document && (root.host || root.defaultView)) path.push(root);
      n = root.host || (root.defaultView && root.defaultView !== window ? root.defaultView.frameElement : null);
    }
    // A removed host or frame still answers with its old text: drop it.
    function roots() { return path.filter(function (r) { return r === document || (r.host ? r.host.isConnected : !!r.defaultView); }); }
    function dialogs() {
      return roots().reduce(function (found, r) {
        return found.concat(Array.prototype.slice.call(r.querySelectorAll('[role=dialog],[role=alertdialog],[aria-modal=true],dialog[open]')));
      }, []);
    }
    function dialogText() { var d = dialogs(); if (!d.length) return ''; return (d[d.length - 1].innerText || '').trim().replace(/\s+/g, ' ').substring(0, 160); }
    function focusDesc() {
      var a = document.activeElement;
      while (a && a.shadowRoot && a.shadowRoot.activeElement) a = a.shadowRoot.activeElement;
      if (!a || a === document.body || a === document.documentElement) return '';
      var label = a.getAttribute('aria-label') || a.placeholder || a.name || a.id || '';
      return a.tagName.toLowerCase() + (label ? ' "' + String(label).substring(0, 40) + '"' : '');
    }
    var st = { url: location.href, title: document.title, seq: (window.__octoweb_netseq || 0), t0: performance.now(),
               added: 0, removed: 0, texts: [], textLen: 0, dialogs: dialogs().length, focus: focusDesc(), mo: null };
    function pushText(t) {
      t = String(t || '').trim().replace(/\s+/g, ' ');
      if (!t || st.textLen > 400) return;
      t = t.substring(0, 120);
      if (st.texts.indexOf(t) !== -1) return;
      st.texts.push(t); st.textLen += t.length;
    }
    try {
      st.mo = new MutationObserver(function (rs) {
        for (var i = 0; i < rs.length; i++) {
          var r = rs[i];
          if (r.type === 'characterData') { pushText(r.target.data); continue; }
          st.added += r.addedNodes.length; st.removed += r.removedNodes.length;
          // The text budget fills after ~4 entries; past that the innerText
          // read per added node is pure waste on a busy SPA route change.
          if (st.textLen > 400) continue;
          for (var j = 0; j < r.addedNodes.length; j++) {
            var n = r.addedNodes[j];
            if (n.nodeType === 1) { if (n.tagName !== 'SCRIPT' && n.tagName !== 'STYLE') pushText(n.innerText); }
            else if (n.nodeType === 3) pushText(n.data);
          }
        }
      });
      path.forEach(function (r) { st.mo.observe(r.documentElement || r, { childList: true, subtree: true, characterData: true }); });
    } catch (e) {}
    if (exp) st.before = check(exp, roots());
    st.diff = function () {
      try { if (st.mo) st.mo.disconnect(); } catch (e) {}
      var out = {};
      if (location.href !== st.url) out.url = location.href;
      // A new address always comes with its title, also when that stayed the same.
      if (out.url || document.title !== st.title) out.title = document.title;
      var net = (window.__octoweb_net || []).concat(window.__octoweb_res || []).filter(function (e) { return e.seq > st.seq; });
      net.sort(function (a, b) { return a.seq - b.seq; });
      if (net.length) out.net = net.slice(0, 20).map(function (e) {
        // Status 0 alone is not failure: an opaque fetch (no-cors) succeeds with it.
        var failed = !!e.error || (e.type === 'xhr' && !e.status) || e.status >= 400;
        return { method: e.method, url: String(e.url), status: e.status || undefined, failed: failed };
      });
      if (st.added || st.removed) out.dom = '+' + st.added + '/-' + st.removed;
      if (st.texts.length) out.text = st.texts.join(' | ').substring(0, 300);
      var d = dialogs().length;
      if (d > st.dialogs) out.dialog = dialogText();
      var f = focusDesc();
      if (f !== st.focus) out.focus = f || 'none';
      // Did this action throw away text the caller typed? An SPA route change
      // can remount a composer and silently discard everything in it, and the
      // only trace in `out` is an anonymous '+2100/-1800 nodes' that reads
      // exactly like "the new view rendered" — which is also true. Only warn
      // when the text is genuinely no longer anywhere in the document, so a
      // click that legitimately consumed it (a search suggestion, a submit)
      // stays quiet.
      try {
        var typed = window.__octoweb_typed;
        // Only a marker an EARLIER action armed: the typing action's own
        // settle used to consume it, so the click after it never saw one.
        if (typed && typed.at < st.t0) {
          if (out.url) {
            var body = document.body ? document.body.innerText : '';
            var live = document.body ? document.body.innerHTML : '';
            if (body.indexOf(typed.probe) === -1 && live.indexOf(typed.probe) === -1) {
              out.lost = { sel: typed.sel, len: typed.len, head: typed.head };
            }
          }
          // Arm-once. The marker exists to catch the action that immediately
          // follows the typing; leaving it set meant a later SPA route change --
          // where the text is legitimately gone because it was already sent --
          // reported it as lost.
          delete window.__octoweb_typed;
        }
      } catch (e) {}
      return out;
    };
    __CHECK__
    // Settle after an action: with no expectation, wait baseMs then snapshot the
    // diff. With one, poll until it holds (met:true) or maxMs elapses (met:false)
    // — one call decides whether the action achieved its goal. A condition that held
    // before the action is looked at again after baseMs, as a trusted event may still
    // be queued when this starts; `early` says it held both times.
    st.settle = function (exp, baseMs, maxMs) {
      var self = this;
      return new Promise(function (res) {
        var first = !!exp && !!self.before;
        function fin(met, early) {
          var r = { diff: self.diff(), met: met, expect: exp ? (exp.kind + ':' + exp.value) : null };
          if (early) r.early = true;
          if (self.selected) r.selected = self.selected();
          res(r);
        }
        function measure() {
          if (!exp) { setTimeout(function () { fin(true); }, baseMs); return; }
          var start = performance.now();
          function poll() {
            if (check(exp, roots())) return fin(true);
            if (performance.now() - start >= maxMs) return fin(false);
            setTimeout(poll, 100);
          }
          if (!first) return poll();
          setTimeout(function () { if (check(exp, roots())) return fin(true, true); poll(); }, baseMs);
        }
        var k = window.__octoweb_keys, t0 = performance.now(), until = t0 + (k ? k.wait || 0 : 0);
        var seen = k ? k.got : 0, quietUntil = t0 + __KEY_STALL_MS__;
        (function keys() {
          if (!k) return measure();
          var now = performance.now();
          if (k.got !== seen) { seen = k.got; quietUntil = now + __KEY_STALL_MS__; }
          if (k.got >= k.want || now >= until || now >= quietUntil) {
            // The readback reports keystrokes still in flight as such, not as
            // text the page rejected.
            k.target = k.want; k.want = 0; k.wait = 0;
            return measure();
          }
          setTimeout(keys, 20);
        })();
      });
    };
    Object.defineProperty(window, '__octoweb_pre', { value: st, configurable: true, writable: true });
  }
"#;

/// Shared harness. Placeholders: `__SEL__` (JSON string or `null`),
/// `__RETRY_MS__`, `__GATE__` (per-action element checks, may retry),
/// `__STABILITY__` (`true`/`false`), `__OCCLUSION__` (`true`/`false`),
/// `__EFFECT__` (`true`: wrap `__done('true')` with an effect diff),
/// `__ACT__` (uses `el`, `rect`, `x`, `y`, `top`; must call `__done(...)`).
const HARNESS: &str = r#"
new Promise(function(__resolve){
  'use strict';
  var SEL = __SEL__;
  var DEADLINE = performance.now() + __RETRY_MS__;
  var lastErr = 'missing';
  var prevRect = null;
  __PRE__
  // Actions that WRITE something (currently browser_type) leave a verifier on
  // window.__octoweb_verify. It runs after the settle window, not immediately,
  // because that is when a controlled React input has reverted the value or a
  // remount has thrown the field away. Setting a value and reporting success is
  // an assertion; this is the observation.
  function __vfy() {
    var f = window.__octoweb_verify;
    try { delete window.__octoweb_verify; } catch (e) { window.__octoweb_verify = null; }
    if (!f) return undefined;
    try { return f(); } catch (e) { return { ok: false, err: String((e && e.message) || e) }; }
  }
  function __done(v) {
    if (!__EFFECT__ || v !== 'true') { __vfy(); return __resolve(v); }
    var p = window.__octoweb_pre;
    if (!p) return __resolve('true|' + __octoweb_json({ diff: {}, met: !__EXPECT__, val: __vfy() }));
    p.settle(__EXPECT__, __EFFECT_MS__, __SETTLE_MS__).then(function (r) {
      r.val = __vfy();
      __resolve('true|' + __octoweb_json(r));
    });
  }

  function resolve() {
    if (SEL === null) {
      // The element with the keyboard may sit inside shadow roots and frames.
      var a = document.activeElement || document.body, inner;
      while ((inner = (a.shadowRoot && a.shadowRoot.activeElement) || (a.contentDocument && a.contentDocument.activeElement))) a = inner;
      return { el: a };
    }
    if (SEL[0] === '@') {
      var m = window.__octoweb_refs;
      if (!m) return { err: 'stale' };
      var r = m.get(SEL);
      if (!r) return { err: 'stale' };
      if (!r.isConnected) return { err: 'detached' };
      return { el: r };
    }
    var el;
    try { el = document.querySelector(SEL); } catch (e) { return { err: 'invalid:' + e.message }; }
    if (!el) return { err: 'missing' };
    return { el: el };
  }

  function within(a, b) { /* b inside a, crossing shadow boundaries */
    for (var n = b; n; n = n.parentNode || n.host) if (n === a) return true;
    return false;
  }

  // Dispatch a synthetic event, isolating the PAGE's own handlers. Those run
  // synchronously inside this Promise executor; if one throws, WebKit surfaces
  // the exception and rejects the promise — so an action we DID deliver gets
  // reported as failed, and the AI retries into a double-fire. A real browser
  // reports a throwing listener and keeps dispatching, so we do the same.
  function fire(t, ev) { try { return t.dispatchEvent(ev); } catch (e) { return true; } }

  function describe(n) {
    if (!n || !n.tagName) return 'unknown element';
    var d = n.tagName.toLowerCase();
    if (n.id) d += '#' + n.id;
    else if (n.classList && n.classList.length) d += '.' + Array.prototype.slice.call(n.classList, 0, 3).join('.');
    return d.substring(0, 80);
  }

  // Element centre in TOP-document CSS px: rects inside same-origin iframes
  // are relative to the frame's viewport, so add each frame's offset. Native
  // input is delivered to the top-level webview and needs top coordinates.
  function top(el, x, y) {
    var w = el.ownerDocument.defaultView;
    while (w && w !== window && w.frameElement) {
      var fr = w.frameElement.getBoundingClientRect();
      x += fr.left + w.frameElement.clientLeft;
      y += fr.top + w.frameElement.clientTop;
      w = w.parent;
    }
    return { x: x, y: y };
  }

  // Where to aim: the element's own box, or — for a `display: contents`
  // wrapper or an inline around blocks — its first rendered descendant's.
  // Null when nothing renders (display:none, a collapsed menu): aiming at that
  // zero box sent the trusted click to (0,0), whatever sits top-left.
  function box(el) {
    var r = el.getBoundingClientRect();
    if (r.width >= 1 && r.height >= 1) return r;
    var kids = el.querySelectorAll('*');
    for (var i = 0; i < kids.length && i < 50; i++) {
      var k = kids[i].getBoundingClientRect();
      if (k.width >= 1 && k.height >= 1) return k;
    }
    return null;
  }

  function retry() {
    if (performance.now() >= DEADLINE) return __done(lastErr);
    setTimeout(attempt, 120);
  }

  function attempt() {
    var r = resolve();
    if (r.err) {
      lastErr = r.err;
      if (r.err === 'stale' || r.err.indexOf('invalid:') === 0) return __done(r.err);
      return retry();
    }
    var el = r.el;
    __GATE__
    // Pointer actions only (__STABILITY__): bringing the target into view is
    // how a click reaches it, but it re-centred a scroll action's anchor and
    // undid the very scroll that followed.
    var rect = el.getBoundingClientRect();
    if (__STABILITY__) {
      try { el.scrollIntoView({ block: 'center', behavior: 'instant' }); } catch (e) {}
      rect = box(el);
      if (!rect) { lastErr = 'hidden'; return retry(); }
    }
    if (__STABILITY__ && performance.now() < DEADLINE) {
      if (!prevRect || Math.abs(rect.left - prevRect.left) > 1 || Math.abs(rect.top - prevRect.top) > 1) {
        prevRect = rect;
        lastErr = 'detached';
        return setTimeout(attempt, 120);
      }
    }
    var x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
    if (__OCCLUSION__ && rect.width >= 2 && rect.height >= 2) {
      var root = el.getRootNode();
      var hitDoc = (root && root.elementFromPoint) ? root : el.ownerDocument;
      var hit = null;
      try { hit = hitDoc.elementFromPoint(x, y); } catch (e) {}
      if (hit && hit !== el && !within(el, hit) && !within(hit, el)) {
        lastErr = 'occluded:' + describe(hit);
        return retry();
      }
      // Inside a same-origin frame that test saw only the frame's document;
      // the native click lands in the top one, where a wall over the whole
      // frame takes it.
      if (el.ownerDocument !== document) {
        var outer = el.ownerDocument.defaultView.frameElement;
        while (outer && outer.ownerDocument !== document) outer = outer.ownerDocument.defaultView.frameElement;
        var tp = top(el, x, y), topHit = null;
        try { topHit = document.elementFromPoint(tp.x, tp.y); } catch (e) {}
        if (outer && topHit && topHit !== outer && !within(outer, topHit)) {
          lastErr = 'occluded:' + describe(topHit);
          return retry();
        }
      }
    }
    var W = el.ownerDocument.defaultView || window;
    if (__EFFECT__) __pre(el, __EXPECT__);
    __ACT__
  }

  attempt();
})
"#;

/// Build a script from the harness. `sel_json` must already be a JSON string
/// literal (or `null`); `expect_json` a `{kind,value}` literal or `null`.
fn build(sel_json: &str, gate: &str, stability: bool, occlusion: bool, expect_json: &str, act: &str) -> String {
	HARNESS
		.replace("__SEL__", sel_json)
		.replace("__RETRY_MS__", &RETRY_MS.to_string())
		.replace("__PRE__", EFFECT_PRE_JS)
		.replace("__CHECK__", CHECK_JS)
		.replace("__EFFECT_MS__", &EFFECT_MS.to_string())
		.replace("__SETTLE_MS__", &SETTLE_MS.to_string())
		.replace("__KEY_STALL_MS__", &KEY_STALL_MS.to_string())
		.replace("__EXPECT__", expect_json)
		.replace("__GATE__", gate)
		.replace("__STABILITY__", if stability { "true" } else { "false" })
		.replace("__OCCLUSION__", if occlusion { "true" } else { "false" })
		.replace("__EFFECT__", "true")
		.replace("__ACT__", act)
}

/// Translate the `expect` DSL into a `{kind,value}` JSON literal (or `null`).
/// Forms: `text:…` (default when no known prefix), `gone:…`/`text_gone:…`,
/// `url:…`, `selector:…`/`css:…`, `selector_gone:…`. A value containing a
/// colon but no known prefix (e.g. a URL) is treated as plain text.
pub fn expect_json(expect: Option<&str>) -> String {
	let Some(raw) = expect.map(str::trim).filter(|s| !s.is_empty()) else {
		return "null".into();
	};
	let (kind, value) = match raw.split_once(':') {
		Some((k, v)) => match k.trim() {
			"text" => ("text", v.trim()),
			"gone" | "text_gone" => ("text_gone", v.trim()),
			"url" => ("url", v.trim()),
			"selector" | "css" => ("selector", v.trim()),
			"selector_gone" | "gone_selector" => ("selector_gone", v.trim()),
			_ => ("text", raw),
		},
		None => ("text", raw),
	};
	format!("{{\"kind\":{},\"value\":{}}}", json(kind), json(value))
}

fn json(s: &str) -> String {
	serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

const GATE_ENABLED: &str = "if (el.disabled) { lastErr = 'disabled'; return retry(); }";
// Typing target must be a real text field. Without this check, typing into a
// non-editable element (e.g. a placeholder/label node overlaying the real
// editor) silently "succeeds" and inserts nothing — the false success that
// makes callers conclude the editor is broken.
const GATE_TYPE: &str = "if (!(el.isContentEditable || el.tagName === 'INPUT' || el.tagName === 'TEXTAREA')) { lastErr = 'noteditable'; return retry(); } if (el.disabled || el.readOnly) { lastErr = 'disabled'; return retry(); } if (el.tagName === 'INPUT' && /^(checkbox|radio|button|submit|reset|image|file|hidden)$/.test(el.type)) return __done('notfillable');";

/// Located target: top-document CSS px centre plus a short description for
/// the effect summary ("clicked button 'Request access' → …").
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Target {
	pub x: f64,
	pub y: f64,
	#[serde(default)]
	pub desc: String,
}

/// Parse a harness result: `Ok(Some(target))` when the script located the
/// element, `Ok(None)` when it finished the action itself (`'true'`, used for
/// file inputs), `Err(status)` for the failure statuses.
pub fn parse_target(val: &str) -> Result<Option<Target>, String> {
	let inner: String = serde_json::from_str(val).unwrap_or_else(|_| val.to_string());
	let s = inner.trim();
	if s == "true" {
		return Ok(None);
	}
	if s.starts_with('{') {
		return serde_json::from_str::<Target>(s)
			.map(Some)
			.map_err(|e| format!("bad target payload: {e}"));
	}
	Err(s.to_string())
}

const LOCATE_ACT: &str = r#"
    var d = (el.getAttribute('aria-label') || el.innerText || el.value || el.placeholder || '').trim().replace(/\s+/g, ' ').substring(0, 40);
    var p = top(el, x, y);
    __resolve(__octoweb_json({ x: p.x, y: p.y, desc: el.tagName.toLowerCase() + (d ? ' "' + d + '"' : '') }));
"#;

/// Locate a click target. File inputs are activated in JS (the native click()
/// path opens the armed chooser); everything else is returned as coordinates
/// for a trusted native click.
pub fn click_locate_script(selector: &str, expect: Option<&str>) -> String {
	let act = format!(
        "if (el.tagName === 'INPUT' && el.type === 'file') {{ try {{ el.click(); }} catch (e) {{}} return __resolve('true'); }}{LOCATE_ACT}"
    );
	build(&json(selector), GATE_ENABLED, true, true, &expect_json(expect), &act)
}

/// Locate a hover target (no occlusion gate — hovering the overlay is fine),
/// AND dispatch synthetic enter events. Native `mouseMoved:` gives a trusted
/// hover on the *visible* tab (real CSS `:hover`), but WebKit drops it on a
/// hidden background tab — where MCP work happens. The synthetic
/// pointerover/mouseover/mouseenter cover JS hover menus there (most don't
/// gate on isTrusted); the native move that follows still upgrades a visible
/// tab to a trusted hover.
pub fn hover_locate_script(selector: &str, expect: Option<&str>) -> String {
	let act = r#"
    var o = { bubbles: true, cancelable: true, composed: true, view: W, clientX: x, clientY: y };
    var p = Object.assign({}, o, { pointerId: 1, pointerType: 'mouse', isPrimary: true });
    fire(el, new PointerEvent('pointerover', p));
    fire(el, new PointerEvent('pointerenter', Object.assign({}, p, { bubbles: false })));
    fire(el, new MouseEvent('mouseover', o));
    fire(el, new MouseEvent('mouseenter', Object.assign({}, o, { bubbles: false })));
    fire(el, new PointerEvent('pointermove', p));
    fire(el, new MouseEvent('mousemove', o));
    var d = (el.getAttribute('aria-label') || el.innerText || el.value || el.placeholder || '').trim().replace(/\s+/g, ' ').substring(0, 40);
    var pt = top(el, x, y);
    __resolve(__octoweb_json({ x: pt.x, y: pt.y, desc: el.tagName.toLowerCase() + (d ? ' "' + d + '"' : '') }));
"#;
	build(&json(selector), "", true, false, &expect_json(expect), act)
}

/// Focus the key target (or keep the current focus when `selector` is None)
/// and arm effect capture; the key itself is delivered natively.
pub fn key_focus_script(selector: Option<&str>, expect: Option<&str>) -> String {
	let act = r#"
    if (SEL !== null && el.focus) try { el.focus(); } catch (e) {}
    var d = (el.getAttribute('aria-label') || el.placeholder || el.name || el.innerText || '').trim().replace(/\s+/g, ' ').substring(0, 40);
    var p = top(el, x, y);
    __resolve(__octoweb_json({ x: p.x, y: p.y, desc: el.tagName.toLowerCase() + (d ? ' "' + d + '"' : '') }));
"#;
	let sel_json = match selector {
		Some(s) => json(s),
		None => "null".into(),
	};
	build(&sel_json, "", false, false, &expect_json(expect), act)
}

/// The dismiss control an overlay scan located.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct DismissTarget {
	/// Present when a safe control (reject/close) was found and should be clicked.
	pub x: Option<f64>,
	pub y: Option<f64>,
	#[serde(default)]
	pub desc: String,
	/// "reject" | "close" | "accept-only" | "none".
	pub kind: String,
}

/// Scan the page (main document, open shadow roots, same-origin iframes) for a
/// cookie/consent/newsletter overlay and the best control to get PAST it.
/// Ranks Reject/Decline highest (dismisses without granting consent), then
/// Close/×. Accept/Agree is NEVER auto-selected — granting consent is the
/// user's decision — it's only reported as `accept-only` so the agent can
/// choose. This clears the single most common blocker on real sites.
pub fn dismiss_overlay_script() -> String {
	// `return (` on the same line — DISMISS_BODY starts with a newline, so a bare
	// `return` would trip ASI into `return;` and drop the Promise.
	format!(
		"(function(){{{pre}\nreturn ({body});}})()",
		pre = EFFECT_PRE_JS
			.replace("__CHECK__", CHECK_JS)
			.replace("__KEY_STALL_MS__", &KEY_STALL_MS.to_string()),
		body = DISMISS_BODY
	)
}

const DISMISS_BODY: &str = r##"
new Promise(function(__resolve){
  function frameOffset(el){
    var w = el.ownerDocument.defaultView, x = 0, y = 0;
    while (w && w !== window && w.frameElement){ var fr = w.frameElement.getBoundingClientRect(); x += fr.left; y += fr.top; try { w = w.parent; } catch(e){ break; } }
    return { x: x, y: y };
  }
  function visible(el){
    try { var s = getComputedStyle(el); if (s.display === 'none' || s.visibility === 'hidden' || s.opacity === '0') return false; var r = el.getBoundingClientRect(); return r.width > 4 && r.height > 4; } catch(e){ return false; }
  }
  function txt(el){ return ((el.getAttribute && (el.getAttribute('aria-label') || el.getAttribute('title'))) || el.innerText || el.textContent || '').trim().replace(/\s+/g, ' ').substring(0, 60); }

  var REJECT = /\b(reject|decline|refuse|only necessary|only essential|essential only|necessary only|disagree|deny|opt.?out)\b/i;
  var CLOSE = /\b(close|dismiss|no thanks|not now|skip|maybe later)\b|^[\s]*[×✕✖⨯xX✗✘]\s*$/;
  var ACCEPT = /\b(accept|agree|allow|got it|enable|consent|i understand)\b/i;
  var CTX = /cookie|consent|gdpr|ccpa|privacy|banner|modal|overlay|popup|popover|newsletter|subscribe|onetrust|cookiebot|truste|didomi|usercentrics|cmp|backdrop/i;

  var clickables = [];
  function collect(root, depth){
    if (depth > 4 || !root) return;
    var els; try { els = root.querySelectorAll('button,a[href],[role=button],[onclick],input[type=button],input[type=submit],[aria-label]'); } catch(e){ return; }
    for (var i = 0; i < els.length; i++){ if (visible(els[i])) clickables.push(els[i]); }
    var all; try { all = root.querySelectorAll('*'); } catch(e){ all = []; }
    for (var k = 0; k < all.length; k++){ if (all[k].shadowRoot) collect(all[k].shadowRoot, depth + 1); }
    var ifr; try { ifr = root.querySelectorAll('iframe'); } catch(e){ ifr = []; }
    for (var j = 0; j < ifr.length; j++){ try { if (ifr[j].contentDocument) collect(ifr[j].contentDocument, depth + 1); } catch(e){} }
  }
  collect(document, 0);

  function inOverlay(el){
    for (var n = el; n && n.nodeType === 1 && n !== document.body; n = n.parentNode || n.host){
      var role = n.getAttribute && n.getAttribute('role');
      if (role === 'dialog' || role === 'alertdialog') return true;
      if (n.getAttribute && n.getAttribute('aria-modal') === 'true') return true;
      var s; try { s = getComputedStyle(n); } catch(e){ continue; }
      if ((s.position === 'fixed' || s.position === 'sticky') && (parseInt(s.zIndex) || 0) >= 10) return true;
      var idc = ((n.id || '') + ' ' + (n.className && n.className.toString ? n.className.toString() : '')).toLowerCase();
      if (CTX.test(idc)) return true;
    }
    return false;
  }

  var best = null, bestScore = -1, acceptFallback = null;
  for (var i = 0; i < clickables.length; i++){
    var el = clickables[i], t = txt(el); if (!t) continue;
    var kind = REJECT.test(t) ? 'reject' : CLOSE.test(t) ? 'close' : ACCEPT.test(t) ? 'accept' : null;
    // Overlay controls only: the page's own "Close" (an editor, a chat
    // panel) is not ours to press, and with no overlay there is nothing to get past.
    if (!kind || !inOverlay(el)) continue;
    if (kind === 'accept') { if (!acceptFallback) acceptFallback = t; continue; }
    var score = kind === 'reject' ? 100 : 80;
    if (score > bestScore){ bestScore = score; best = { el: el, t: t, kind: kind }; }
  }

  if (best){
    var r = best.el.getBoundingClientRect(), off = frameOffset(best.el);
    try { __pre(best.el); } catch(e){}  // arm effect capture so the follow-up probe sees the overlay leave
    return __resolve(__octoweb_json({ x: r.left + r.width / 2 + off.x, y: r.top + r.height / 2 + off.y, desc: best.t, kind: best.kind }));
  }
  if (acceptFallback) return __resolve(__octoweb_json({ kind: 'accept-only', desc: acceptFallback }));
  return __resolve(__octoweb_json({ kind: 'none' }));
})
"##;

/// Parse the overlay scan result.
pub fn parse_dismiss(val: &str) -> Result<DismissTarget, String> {
	let inner: String = serde_json::from_str(val).unwrap_or_else(|_| val.to_string());
	serde_json::from_str::<DismissTarget>(inner.trim()).map_err(|e| format!("bad dismiss payload: {e}"))
}

/// Standalone effect+expectation probe for the native-input path (click / hover
/// / press_key / keystroke typing). Reads `window.__octoweb_pre` (armed by the
/// locate phase) and resolves to `{diff, met, expect, val?}` — the same payload
/// shape the harness emits after `true|`, including the readback a keystroke
/// `browser_type` left in `__octoweb_verify`. With no expectation it waits
/// `EFFECT_MS`; with one it polls up to `SETTLE_MS` for it to hold. It throws on
/// a page that has no probe armed: the action led to a new document, which the
/// caller then has to judge instead.
pub fn effect_script(expect: Option<&str>) -> String {
	let exp = expect_json(expect);
	format!(
        "new Promise(function(r){{ var p = window.__octoweb_pre;          if (!p) throw new Error('the page changed before its effect was read');          p.settle({exp}, {EFFECT_MS}, {SETTLE_MS}).then(function(x){{            var f = window.__octoweb_verify;            if (f) {{ try {{ delete window.__octoweb_verify; }} catch (e) {{}} try {{ x.val = f(); }} catch (e) {{ x.val = {{ ok: false }}; }} }}            r(__octoweb_json(x)); }}); }})",
    )
}

pub fn type_script(selector: &str, text: &str, expect: Option<&str>, mode: TypeMode) -> String {
	// `Paced` aims as below, then resolves `'typed:<run>'`: Rust sends the
	// text key by key, asking `__octoweb_typing.check()` before each whether
	// the field still has the keyboard. A field that cannot be typed into that
	// way (a date picker, one that refuses focus) takes the paste paths.
	//
	// Otherwise two paths, both replace (don't append) per the tool contract:
	//
	//  - contenteditable → a fallback chain, because no single primitive works
	//    across editors AND background tabs:
	//      1. Synthetic `paste` (DataTransfer text/plain, plus text/html with
	//         one <p> per line when there are several). Model-backed editors
	//         (Lexical, DraftJS, ProseMirror, Medium) keep their own model and
	//         have paste handlers that route through it, so the model updates
	//         and any submit button gated on it enables. Focus-independent, so
	//         it works on background tabs too. Medium puts plain-text lines
	//         into one block; the HTML gives it a title and real paragraphs.
	//      2. If the paste didn't land (plain contenteditable has no paste
	//         handler), WebKit's editing commands — one block per line, so
	//         paragraphs survive instead of collapsing into one.
	//      3. If neither landed, resolve `'keys'`: the target is focused and
	//         cleared, and Rust types the text with trusted native keystrokes
	//         (native_input::type_text) — the one input every editor accepts.
	//    "Landed" is judged by the editor's own DOM, not a literal substring:
	//    rich editors split lines into blocks (textContent loses the `\n`),
	//    swap spaces for nbsp and re-typeset quotes, so a literal match on the
	//    pasted text fails on exactly the editors the paste path exists for —
	//    and a false "failed" would double-insert via the next step.
	//    Nothing is deleted ahead of the paste: deleting the whole target also
	//    deleted the block structure the editor's model hangs on (Medium's
	//    title and body grafs), and the text that followed landed as loose
	//    DIVs the editor did not recognise. An empty target (placeholders
	//    only) gets a caret in its first block; a filled one gets its content
	//    selected, which the editor's paste replaces. Only the editing-command
	//    fallback deletes — that path is for editors with no model to break.
	//
	//  - <input>/<textarea> → set value via the prototype setter (bypasses
	//    React's controlled-input cache) and fire input+change.
	//
	// `Keys` skips the paste/command attempts: aim the same way, then
	// `'keys'` — keystrokes typed over a selection replace it natively.
	//
	// Value setter must come from the element's own interface AND window
	// (iframe elements have their own constructors); WebKit brand-checks
	// prototype setters, so HTMLInputElement's setter throws on <textarea>.
	let act = r#"
    var TXT = __TXT__, KEYS_ONLY = __KEYS_ONLY__, PACED = __PACED__;
    var advanced = false;
    // Does `n` have the keyboard, in its own root and every frame above it?
    function holds(n) {
      var a = n.getRootNode().activeElement;
      if (!a || (a !== n && !n.contains(a))) return false;
      for (var w = n.ownerDocument.defaultView; w && w !== window; w = w.parent) {
        var f = w.frameElement;
        if (!f || f.getRootNode().activeElement !== f) return false;
      }
      return true;
    }
    // Smart quotes, smart dashes and autocorrect rewrite what is typed key by
    // key. WebKit skips them on a field with spellcheck off, so the field has
    // it off while the keys arrive and gets its own setting back at the readback.
    function typeAsSent(n) {
      var undo = window.__octoweb_spellcheck, was = n.getAttribute('spellcheck');
      n.setAttribute('spellcheck', 'false');
      window.__octoweb_spellcheck = function () {
        if (undo) undo();
        if (was === null) n.removeAttribute('spellcheck'); else n.setAttribute('spellcheck', was);
      };
    }
    function typedAsSent() {
      var undo = window.__octoweb_spellcheck;
      try { delete window.__octoweb_spellcheck; } catch (e) {}
      if (undo) undo();
    }
    function armPaced(field) {
      var id = window.__octoweb_typing_run = (window.__octoweb_typing_run || 0) + 1;
      window.__octoweb_typing = { id: id, check: function () {
        if (field.isConnected && holds(field)) return 'ok';
        // A full one-character box hands over to the next: code entry fields.
        var a = field.isConnected ? field.getRootNode().activeElement : null;
        if (a && a.tagName === 'INPUT' && field.maxLength > 0 && field.value.length >= field.maxLength) {
          field = a; advanced = true;
          typeAsSent(a);
          return 'ok';
        }
        // The rest is not coming: the readback must not wait for it.
        if (window.__octoweb_keys) window.__octoweb_keys.want = 0;
        return field.isConnected ? 'the keyboard focus moved to another element' : 'the field was removed from the page';
      } };
      armKeys();
      return 'typed:' + id;
    }
    // One keyup per character Rust is about to send — `\r` is the only one it
    // drops; Array.from counts code points, as Rust's chars() does. Absolute
    // target, not a reset, so a stray keyup cannot uncount it.
    function armKeys() {
      // A run the watchdog answered never reached its readback.
      typedAsSent();
      typeAsSent(el.isContentEditable ? host : el);
      var k = window.__octoweb_keys;
      if (!k) return;
      // A keyup for a field inside an iframe lands in that frame's document,
      // where the top-level listener never sees it.
      var d = el.ownerDocument;
      if (d !== document && !d.__octoweb_keys_bound) {
        d.__octoweb_keys_bound = true;
        d.addEventListener('keyup', function () { k.got++; }, true);
      }
      k.want = k.got + Array.from(String(TXT).replace(/\r/g, '')).length;
      k.wait = __KEY_WAIT__;
    }
    // Marker for the NEXT action's effect diff: did it throw this text away?
    function armTyped() {
      var t = String(TXT || '');
      if (t.length < 40) { try { delete window.__octoweb_typed; } catch (e) {} return; }
      window.__octoweb_typed = { sel: String(SEL), len: t.length, probe: t.substring(0, 24), head: t.substring(0, 60), at: performance.now() };
    }
    try { el.focus(); } catch (e) {}
    if (el.isContentEditable) {
      var doc = el.ownerDocument;
      var host = el;
      while (host.parentElement && host.parentElement.isContentEditable) host = host.parentElement;
      function selAll() {
        try {
          var root = el.getRootNode();
          var s = (root.getSelection ? root : doc).getSelection();
          var rg = doc.createRange(); rg.selectNodeContents(el);
          s.removeAllRanges(); s.addRange(rg);
        } catch (e) {}
      }
      // Letters and digits only: blind to block splitting, nbsp, smart quotes.
      function norm(s) { return String(s || '').replace(/[^\p{L}\p{N}]+/gu, ''); }
      // Placeholder text some editors render as real nodes (Medium's "Title" /
      // "Tell your story…") is not content.
      function realText(n) {
        return Array.prototype.reduce.call(
          n.querySelectorAll('[class*="placeholder" i],[class*="defaultvalue" i]'),
          function (t, p) { return t.replace(p.textContent, ''); }, n.textContent);
      }
      var BLOCKS = 'h1,h2,h3,h4,h5,h6,p,li,pre,blockquote,[data-block]';
      var empty = !norm(realText(el));
      // What the target held before, so the readback can tell a replace from
      // an insert in front of the old text — both contain what was sent.
      var oldProbe = norm(realText(el)).substring(0, 24);
      // The markup just before the write, for text with no letter or digit
      // (an emoji, "?") that `norm` cannot find again.
      var markup;
      function sel(range) {
        try {
          var root = el.getRootNode(), s = (root.getSelection ? root : doc).getSelection();
          s.removeAllRanges(); s.addRange(range);
        } catch (e) {}
      }
      // An empty target gets a caret at the start of its first block; a
      // filled one (the cut below did not empty it) gets its content selected.
      function aim() {
        if (!empty) return selAll();
        var block = el.querySelector(BLOCKS) || el, rg = doc.createRange();
        rg.setStart(block, 0); rg.collapse(true); sel(rg);
      }
      // A filled target is emptied the way a user would: select its blocks
      // and cut. Editors delete a cut selection through their own model
      // (Medium, Draft.js, Lexical, ProseMirror) and keep their block
      // structure; pasting over the selection did not — Medium inserted in
      // front of it. Draft.js removes the fragment on a timer, hence the wait.
      function cut(next) {
        function write() { markup = host.innerHTML; next(); }
        if (empty) return write();
        try {
          var blocks = el.querySelectorAll(BLOCKS), rg = doc.createRange();
          if (blocks.length) {
            var last = blocks[blocks.length - 1];
            rg.setStart(blocks[0], 0); rg.setEnd(last, last.childNodes.length);
          } else rg.selectNodeContents(el);
          sel(rg);
          el.dispatchEvent(new ClipboardEvent('cut', { bubbles: true, cancelable: true, clipboardData: new DataTransfer() }));
        } catch (e) {}
        setTimeout(function () { empty = !norm(realText(el)); write(); }, 60);
      }
      var want = norm(TXT), probe = want.substring(0, 24);
      // Read back after the settle window — on every path, the native
      // keystrokes too: landed() only proves the first 24 characters
      // arrived, and a rich editor that truncated at its character limit, or
      // dropped the tail, is the difference between a posted draft and a
      // silently mangled one.
      function armVerify() {
        window.__octoweb_verify = function () {
          typedAsSent();
          var live = host.isConnected;
          var now = live ? norm(host.textContent) : '';
          var stale = !!oldProbe && want.indexOf(oldProbe) === -1 && now.indexOf(oldProbe) !== -1;
          var k = window.__octoweb_keys;
          return {
            ok: live && (want === '' ? TXT === '' || host.innerHTML !== markup : now.indexOf(want) !== -1) && !stale,
            connected: live,
            stale: stale,
            got: (live ? String(host.textContent || '') : '').substring(0, 60),
            len: now.length,
            want: want.length,
            keys_left: k && k.target ? Math.max(0, k.target - k.got) : 0
          };
        };
        armTyped();
      }
      // Clearing is a deliberate wipe, in either mode.
      if (TXT === '') {
        selAll();
        try { doc.execCommand('delete', false, null); } catch (e) {}
        armVerify();
        return __done('true');
      }
      if (KEYS_ONLY) return cut(function () { aim(); armKeys(); armVerify(); __resolve('keys'); });
      if (PACED) {
        if (!holds(host)) { try { host.focus(); } catch (e) {} }
        if (holds(host)) return cut(function () { aim(); armVerify(); __resolve(armPaced(host)); });
      }
      cut(function () {
        var orig = norm(host.textContent), before = orig.length, mutated = 0, mo = null;
        try {
          mo = new MutationObserver(function (rs) { mutated += rs.length; });
          mo.observe(host, { childList: true, subtree: true, characterData: true });
        } catch (e) {}
        function landed() {
          var now = norm(host.textContent);
          if (probe) return now.indexOf(probe) !== -1 || (mutated > 0 && now !== orig && now.length > before);
          return mutated > 0;
        }
        function finish(ok) {
          try { if (mo) mo.disconnect(); } catch (e) {}
          armVerify();
          // Typed key by key, a line break is Enter, which sends a message half
          // written: text of several lines is reported as not landed instead.
          if (!ok && !/[\n\t]/.test(TXT.replace(/\r/g, '\n'))) { armKeys(); return __resolve('keys'); }
          return __done('true');
        }
        var paras = TXT.replace(/\r\n?/g, '\n').split('\n');
        try {
          aim();
          var dt = new DataTransfer(); dt.setData('text/plain', TXT);
          if (paras.length > 1) {
            dt.setData('text/html', paras.map(function (l) {
              return '<p>' + (l ? l.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;') : '<br>') + '</p>';
            }).join(''));
          }
          el.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt }));
        } catch (e) {}
        var tries = 0;
        (function check() {
          if (landed()) return finish(true);
          if (tries++ < 8) return setTimeout(check, 40);
          selAll();
          try { doc.execCommand('delete', false, null); } catch (e) {}
          before = norm(host.textContent).length; mutated = 0;
          for (var i = 0; i < paras.length; i++) {
            try {
              if (i > 0) doc.execCommand('insertParagraph', false, null);
              if (paras[i]) doc.execCommand('insertText', false, paras[i]);
            } catch (e) {}
          }
          setTimeout(function () { finish(landed()); }, 40);
        })();
      });
      return;
    }
    var setter;
    if (el instanceof W.HTMLTextAreaElement) setter = Object.getOwnPropertyDescriptor(W.HTMLTextAreaElement.prototype, 'value').set;
    else if (el instanceof W.HTMLInputElement) setter = Object.getOwnPropertyDescriptor(W.HTMLInputElement.prototype, 'value').set;
    var IE = W.InputEvent || Event;
    function armFieldVerify() {
      window.__octoweb_verify = function () {
        typedAsSent();
        var live = el.isConnected;
        var now = live ? String(el.value == null ? '' : el.value) : '';
        var k = window.__octoweb_keys;
        return {
          ok: live && (now === TXT || advanced),
          connected: live,
          got: now.substring(0, 60),
          len: now.length,
          want: String(TXT).length,
          keys_left: k && k.target ? Math.max(0, k.target - k.got) : 0
        };
      };
      armTyped();
    }
    if (KEYS_ONLY) {
      if (setter) setter.call(el, ''); else el.value = '';
      fire(el, new IE('input', { bubbles: true, composed: true, inputType: 'deleteContentBackward' }));
      armKeys();
      armFieldVerify();
      return __resolve('keys');
    }
    var typable = el.tagName === 'TEXTAREA' || /^(text|search|email|url|tel|password|number)$/.test(el.type);
    if (PACED && TXT !== '' && typable && holds(el)) {
      if (el.value !== '') {
        if (setter) setter.call(el, ''); else el.value = '';
        fire(el, new IE('input', { bubbles: true, composed: true, inputType: 'deleteContentBackward' }));
      }
      armFieldVerify();
      return __resolve(armPaced(el));
    }
    if (setter) setter.call(el, TXT); else el.value = TXT;
    fire(el, new IE('input', { bubbles: true, composed: true, inputType: 'insertReplacementText', data: TXT }));
    fire(el, new Event('change', { bubbles: true }));
    armFieldVerify();
    __done('true');
"#
    .replace("__KEYS_ONLY__", if mode == TypeMode::Keys { "true" } else { "false" })
    .replace("__PACED__", if mode == TypeMode::Paced { "true" } else { "false" })
    .replace("__KEY_WAIT__", &key_wait_ms(text.chars().count()).to_string())
    // Last: the text itself may contain a placeholder's name.
    .replace("__TXT__", &json(text));
	build(&json(selector), GATE_TYPE, false, false, &expect_json(expect), &act)
}

pub fn select_option_script(selector: &str, value: &str, expect: Option<&str>) -> String {
	// Matches by option value first, visible label second.
	let act = r#"
    if (el.tagName !== 'SELECT') return __done('not-select');
    var VAL = __VAL__;
    var opt = Array.prototype.find.call(el.options, function (o) { return o.value === VAL; })
           || Array.prototype.find.call(el.options, function (o) { return o.text.trim() === VAL; });
    if (!opt) return __done('no-such-option');
    // Read after the settle window; a select the page replaced says nothing.
    window.__octoweb_pre.selected = function () { return el.isConnected ? el.value === opt.value : undefined; };
    el.value = opt.value;
    fire(el, new Event('input', { bubbles: true }));
    fire(el, new Event('change', { bubbles: true }));
    __done('true');
"#
	.replace("__VAL__", &json(value));
	build(&json(selector), GATE_ENABLED, false, false, &expect_json(expect), &act)
}

/// How long a `scroll-behavior: smooth` page gets before its position is read.
const SCROLL_SETTLE_MS: u64 = 150;

/// JS function: where scroller `s` is, as `output::ScrollPosition`. A chat list
/// laid out with `column-reverse` counts from its end: 0 is the bottom and
/// further up is negative.
const SCROLL_POSITION_JS: &str = "(function (s) { \
	var max = Math.max(0, Math.round(s.scrollHeight - s.clientHeight)); \
	var reversed = getComputedStyle(s).flexDirection === 'column-reverse'; \
	var top = Math.round(s.scrollTop) + (reversed ? max : 0); \
	return { top: top, max: max, viewport: Math.round(s.clientHeight), at_bottom: top >= max - 2 }; })";

/// Read the answer of either scroll script.
pub fn parse_scroll(val: &str, selector: &str) -> Result<ScrollPosition, String> {
	let position = crate::mcp::interpret_dom_result(val, selector)?;
	serde_json::from_str(&position).map_err(|e| format!("Unreadable scroll position: {e}"))
}

/// JS function: does `c` scroll up and down? A box that only scrolls sideways
/// would report itself at the bottom.
const SCROLLS_DOWN_JS: &str = "(function (c) { \
	return /(auto|scroll|overlay)/.test(c.ownerDocument.defaultView.getComputedStyle(c).overflowY) && c.scrollHeight > c.clientHeight + 1; })";

/// Scroll the window. Reports where the page ended up: a feed is paged until
/// the bottom, and "scrolled down" alone never says when that is.
pub fn window_scroll_script(direction: &str, pixels: Option<i32>) -> String {
	let distance = pixels.map_or("(window.innerHeight - 100)".to_string(), |px| format!("({px})"));
	let scroll = match direction {
		"top" => "w.scrollTo(0, 0)".to_string(),
		"bottom" => {
			"w.scrollTo(0, Math.max(document.body.scrollHeight, document.documentElement.scrollHeight))".to_string()
		}
		"up" => format!("w.scrollBy(0, -{distance})"),
		_ => format!("w.scrollBy(0, {distance})"),
	};
	// An app page can clip `html` and scroll `body`. While `html` overflows
	// visibly, the body's overflow is the window's own.
	format!(
		"new Promise(function (r) {{ var h = document.documentElement, b = document.body; \
		 var box = b && getComputedStyle(h).overflowY !== 'visible' && {SCROLLS_DOWN_JS}(b) ? b : null; \
		 var w = box || window; {scroll}; setTimeout(function () {{ \
		 r('true|' + __octoweb_json({SCROLL_POSITION_JS}(box || document.scrollingElement || h))); \
		 }}, {SCROLL_SETTLE_MS}); }})"
	)
}

/// Scroll the nearest scrollable container of `selector` (or the element
/// itself when it scrolls). Used when `browser_scroll` gets a selector.
pub fn scroll_script(selector: &str, direction: &str, pixels: Option<i32>) -> String {
	let act = r#"
    var DIR = __DIR__, PX = __PX__;
    function container(n) {
      var doc = n.ownerDocument, root = doc.documentElement;
      // Slotted content is often scrolled by a box inside the component, and a
      // shadow root's own parent is its host.
      for (var c = n; c && c !== root; c = c.assignedSlot || c.parentElement || c.getRootNode().host || null) {
        if (c === doc.body && W.getComputedStyle(root).overflowY === 'visible') break;
        if (__SCROLLS_DOWN__(c)) return c;
      }
      return doc.scrollingElement || root;
    }
    var c = container(el);
    var amt = PX !== null ? PX : Math.max(c.clientHeight - 100, 50);
    // Past the top: 0 is the bottom of a `column-reverse` list.
    if (DIR === 'top') c.scrollTop = -c.scrollHeight;
    else if (DIR === 'bottom') c.scrollTop = c.scrollHeight;
    else if (DIR === 'up') c.scrollTop -= amt;
    else c.scrollTop += amt;
    // After 'true|' as an action's effect would, so that a failure status
    // stays distinct from a position.
    setTimeout(function () { __resolve('true|' + __octoweb_json(__POSITION__(c))); }, __SCROLL_SETTLE_MS__);
"#
	.replace("__DIR__", &json(direction))
	.replace(
		"__PX__",
		&pixels.map(|p| p.to_string()).unwrap_or_else(|| "null".into()),
	)
	.replace("__SCROLLS_DOWN__", SCROLLS_DOWN_JS)
	.replace("__POSITION__", SCROLL_POSITION_JS)
	.replace("__SCROLL_SETTLE_MS__", &SCROLL_SETTLE_MS.to_string());
	build(&json(selector), "", false, false, "null", &act)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The page an action led to is asked for what the action expected.
	#[test]
	fn arrival_judges_the_expectation_on_the_new_page() {
		// A clock that jumps to each timer: the waits take no real time.
		const PAGE: &str = "
			var clock = 0, window = {}, location = { href: 'https://x.test/done' };
			var performance = { now: function () { return clock; } };
			var setTimeout = function (f, ms) { Promise.resolve().then(function () { clock += ms; f(); }); };
			var MutationObserver = function () { return { observe: function () {}, disconnect: function () {} }; };
			var text = { nodeType: 3, data: 'In a component' };
			var host = { ownerDocument: { defaultView: window } };
			host.shadowRoot = { host: host, childNodes: [text], querySelectorAll: function () { return []; } };
			var frame = { contentDocument: { body: { innerText: 'In a frame' }, querySelectorAll: function () { return []; } } };
			var foreign = { get contentDocument() { throw new Error('cross-origin'); } };
			var document = { readyState: 'complete', title: 'Done', body: { innerText: 'Saved' },
				querySelectorAll: function () { return [host, foreign, frame]; } };
		";
		let run = |expect: Option<&str>| {
			let source = format!(
				"(async function () {{ {PAGE} process.stdout.write(JSON.stringify(await {})); }})()",
				arrival_script(expect)
			);
			let out = crate::a2ui_js::run_node("arrival", &source, &[])?;
			assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
			Some(serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap())
		};
		let Some(met) = run(Some("text:Saved")) else {
			return;
		};
		assert_eq!(
			met,
			serde_json::json!({"readiness": "ready", "title": "Done", "met": true})
		);
		assert_eq!(run(Some("url:/done")).unwrap()["met"], true);
		assert_eq!(run(Some("text:Refused")).unwrap()["met"], false);
		assert_eq!(run(Some("text:In a component")).unwrap()["met"], true);
		assert_eq!(run(Some("text:In a frame")).unwrap()["met"], true);
		assert_eq!(run(None).unwrap()["met"], true);
	}

	/// A page for node: a clock that jumps to each timer, and a document whose
	/// text, requests and fields the test sets.
	const FAKE_PAGE: &str = r#"
		var clock = 0, location = { href: 'https://x.test/' };
		var performance = { now: function () { return clock; } };
		var setTimeout = function (f, ms) { Promise.resolve().then(function () { clock += ms || 0; f(); }); };
		var observed = [];
		var MutationObserver = function () { return { observe: function (n) { observed.push(n); }, disconnect: function () {} }; };
		var __octoweb_json = JSON.stringify;
		var InputEvent = function () {}, Event = InputEvent, ClipboardEvent = InputEvent, DataTransfer = InputEvent;
		var getComputedStyle = function (e) { return e.style || { display: 'block', overflowY: 'visible' }; };
		var none = function () { return []; };
		var body = { tagName: 'BODY', innerText: '' };
		var document = { title: 'T', body: body, documentElement: {}, querySelectorAll: none, querySelector: function () { return null; },
			addEventListener: function () {} };
		var window = { getComputedStyle: getComputedStyle };
		document.defaultView = window;
		function element(fields) {
			return Object.assign({ isConnected: true, ownerDocument: document, getRootNode: function () { return document; },
				getBoundingClientRect: function () { return { left: 0, top: 0, width: 10, height: 10 }; },
				getAttribute: function () { return null; }, setAttribute: function () {}, removeAttribute: function () {},
				querySelector: function () { return null; }, querySelectorAll: none, focus: function () {},
				dispatchEvent: function () { return true; } }, fields);
		}
	"#;

	/// What `script` resolves to on `FAKE_PAGE` after `setup`, or the error it
	/// rejected with. `None` without node.
	fn run_on_page(setup: &str, script: &str) -> Option<Result<serde_json::Value, String>> {
		let source = format!(
			"(async function () {{ {FAKE_PAGE} {setup}\n var out; try {{ out = {{ ok: await {script} }}; }} \
			 catch (e) {{ out = {{ err: String(e.message) }}; }} process.stdout.write(JSON.stringify(out)); }})()"
		);
		let out = crate::a2ui_js::run_node("actions", &source, &[])?;
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		let mut out: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
		Some(match out.get("err") {
			Some(err) => Err(err.as_str().unwrap().to_string()),
			None => Ok(out["ok"].take()),
		})
	}

	/// The payload after the `true|` or the bare JSON a script resolves to.
	fn payload(out: serde_json::Value) -> serde_json::Value {
		let out = out.as_str().unwrap();
		serde_json::from_str(out.strip_prefix("true|").unwrap_or(out)).unwrap()
	}

	/// `__pre` as the locate scripts arm it, then the effect probe.
	fn probe_after(setup: &str, expect: Option<&str>) -> Option<serde_json::Value> {
		let pre = EFFECT_PRE_JS
			.replace("__CHECK__", CHECK_JS)
			.replace("__KEY_STALL_MS__", &KEY_STALL_MS.to_string());
		let script = format!(
			"(function () {{ {pre} __pre(target, {}); arm(); return {}; }})()",
			expect_json(expect),
			effect_script(expect)
		);
		let setup = format!("var target = null, arm = function () {{}}; {setup}");
		run_on_page(&setup, &script).map(|out| payload(out.unwrap()))
	}

	#[test]
	fn the_effect_probe_throws_on_a_page_that_never_armed_it() {
		let Some(out) = run_on_page("", &effect_script(Some("text:Saved"))) else {
			return;
		};
		assert!(out.unwrap_err().contains("page changed"));
	}

	#[test]
	fn a_condition_true_before_the_page_reacted_is_looked_at_again() {
		// The spinner appears after the first look and leaves later.
		let spinner = "Object.defineProperty(body, 'innerText', { get: function () { \
			return clock >= 100 && clock < 900 ? 'Loading' : ''; } });";
		let Some(seen) = probe_after(spinner, Some("gone:Loading")) else {
			return;
		};
		assert_eq!((seen["met"].as_bool(), seen.get("early")), (Some(true), None), "{seen}");
		let toast = probe_after("body.innerText = 'Saved';", Some("text:Saved")).unwrap();
		assert_eq!(
			(toast["met"].as_bool(), toast["early"].as_bool()),
			(Some(true), Some(true)),
			"{toast}"
		);
	}

	/// A menu that opens as the pointer arrives is there at the first look already.
	#[test]
	fn what_the_action_does_at_once_is_not_taken_for_an_old_state() {
		let Some(menu) = probe_after(
			"arm = function () { body.innerText = 'Settings'; };",
			Some("text:Settings"),
		) else {
			return;
		};
		assert_eq!((menu["met"].as_bool(), menu.get("early")), (Some(true), None), "{menu}");
		for script in [
			click_locate_script("#a", Some("text:Settings")),
			hover_locate_script("#a", Some("text:Settings")),
			key_focus_script(None, Some("text:Settings")),
		] {
			assert!(script.contains(r#"__pre(el, {"kind":"text","value":"Settings"})"#));
		}
	}

	#[test]
	fn a_shadow_root_around_the_target_is_watched_and_read() {
		let shadow = "var shadow = { host: { isConnected: true, ownerDocument: document, getRootNode: function () { return document; } }, \
			childNodes: [{ nodeType: 3, data: 'Bare' }, { nodeType: 8, data: 'Comment' }, { nodeType: 1, innerText: 'Saved' }, \
			{ nodeType: 1, innerText: 'Hidden', style: { display: 'none' } }], querySelectorAll: none }; \
			target = { getRootNode: function () { return shadow; } };";
		let Some(seen) = probe_after(shadow, Some("text:Saved")) else {
			return;
		};
		assert_eq!(seen["met"], true, "{seen}");
		let observed =
			format!("{shadow} arm = function () {{ body.innerText = String(observed.indexOf(shadow) !== -1); }};");
		assert_eq!(probe_after(&observed, Some("text:true")).unwrap()["met"], true);
		for (expect, met) in [("gone:Hidden", true), ("text:Bare", true), ("text:Comment", false)] {
			assert_eq!(probe_after(shadow, Some(expect)).unwrap()["met"], met, "{expect}");
		}
	}

	#[test]
	fn an_opaque_fetch_is_not_a_failed_request() {
		let requests = "var arm = function () { window.__octoweb_net = [ \
			{ seq: 1, type: 'fetch', status: 0 }, { seq: 2, type: 'fetch', status: 0, error: 'offline' }, \
			{ seq: 3, type: 'xhr', status: 0 }, { seq: 4, type: 'fetch', status: 404 } ]; };";
		let Some(seen) = probe_after(requests, None) else {
			return;
		};
		let failed: Vec<bool> = seen["diff"]["net"]
			.as_array()
			.unwrap()
			.iter()
			.map(|r| r["failed"] == true)
			.collect();
		assert_eq!(failed, [false, true, true, true]);
	}

	#[test]
	fn a_checkbox_is_refused_and_left_alone() {
		let setup = "var box = element({ tagName: 'INPUT', type: 'checkbox', value: 'on' }); \
			document.querySelector = function () { return box; };";
		let script = type_script("#terms", "true", None, TypeMode::Paste);
		let Some(out) = run_on_page(
			setup,
			&format!("{script}.then(function (v) {{ return [v, box.value]; }})"),
		) else {
			return;
		};
		assert_eq!(out.unwrap(), serde_json::json!(["notfillable", "on"]));
	}

	#[test]
	fn a_select_says_whether_it_holds_the_choice() {
		let run = |react: &str| {
			let setup = format!(
				"var sel = element({{ tagName: 'SELECT', value: 'a', options: [{{ value: 'a', text: 'A' }}, {{ value: 'b', text: 'B' }}] }}); \
				 sel.dispatchEvent = function (e) {{ {react} }}; document.querySelector = function () {{ return sel; }};"
			);
			run_on_page(&setup, &select_option_script("#s", "b", None)).map(|out| payload(out.unwrap()))
		};
		let Some(kept) = run("") else {
			return;
		};
		assert_eq!(kept["selected"], true);
		assert_eq!(run("sel.value = 'a';").unwrap()["selected"], false);
		assert_eq!(run("sel.isConnected = false;").unwrap().get("selected"), None);
	}

	#[test]
	fn an_emoji_is_kept_only_when_the_editor_changed() {
		let run = |editor_takes_it: bool| {
			let setup = "var editor = element({ tagName: 'DIV', isContentEditable: true, parentElement: null, \
				textContent: '', innerHTML: '' }); document.querySelector = function () { return editor; }; \
				document.getSelection = function () { return { removeAllRanges: function () {}, addRange: function () {} }; }; \
				document.createRange = function () { return { setStart: function () {}, collapse: function () {} }; };";
			let type_it = if editor_takes_it {
				"editor.innerHTML = '<img>';"
			} else {
				""
			};
			let script = type_script("#e", "\u{1F44D}", None, TypeMode::Keys);
			let script = format!("{script}.then(function () {{ {type_it} return window.__octoweb_verify().ok; }})");
			run_on_page(setup, &script).map(|out| out.unwrap())
		};
		let Some(swallowed) = run(false) else {
			return;
		};
		assert_eq!(swallowed, false);
		assert_eq!(run(true).unwrap(), true);
	}

	#[test]
	fn a_scroll_skips_a_box_that_only_scrolls_sideways() {
		let setup = "var scroller = { style: { overflowY: 'auto' }, scrollHeight: 500, clientHeight: 100, scrollTop: 0, \
			ownerDocument: document, parentElement: null, getRootNode: function () { return { host: null }; } }; \
			var wide = { style: { overflowY: 'hidden' }, scrollHeight: 100, clientHeight: 100, ownerDocument: document, \
			assignedSlot: null, parentElement: null, getRootNode: function () { return { host: scroller }; } }; \
			var cell = element({ tagName: 'TD', style: { overflowY: 'visible' }, scrollHeight: 20, clientHeight: 20, parentElement: wide }); \
			document.querySelector = function () { return cell; };";
		let Some(out) = run_on_page(setup, &scroll_script("td", "down", Some(50))) else {
			return;
		};
		let position = payload(out.unwrap());
		assert_eq!(
			(position["top"].as_i64(), position["at_bottom"].as_bool()),
			(Some(50), Some(false)),
			"{position}"
		);
	}

	#[test]
	fn keystroke_wait_scales_with_text_length() {
		assert_eq!(key_wait_ms(10), KEY_WAIT_MIN_MS);
		// LinkedIn's measured pace, ~4 ms per key, fits a 20 000-char article.
		let article = 20_000;
		assert!(key_wait_ms(article) >= article as u64 * 4);
		assert!(type_watchdog_ms(article, TypeMode::Keys) > key_wait_ms(article) + SETTLE_MS);
	}

	#[test]
	fn paced_typing_keeps_a_typists_speed_with_uneven_gaps() {
		assert!(typing_schedule(0).is_empty());
		for chars in [1, 2, 5, 40, PACED_MAX_CHARS].repeat(50) {
			let due = typing_schedule(chars);
			assert_eq!(due.len(), chars);
			let took = due[chars - 1];
			// A millisecond of rounding at the slow end.
			let cpm = chars as f64 * 60_000.0 / took as f64;
			assert!((495.0..=700.0).contains(&cpm), "{chars} characters at {cpm} a minute");
			assert!(type_watchdog_ms(chars, TypeMode::Paced) > took + WATCHDOG_MS);
			let gaps: Vec<u64> = due.windows(2).map(|w| w[1] - w[0]).collect();
			assert!(
				chars < 40 || gaps.iter().any(|g| *g != gaps[0]),
				"every gap is the same"
			);
		}
	}

	#[test]
	fn only_short_single_line_text_is_paced() {
		assert_eq!(auto_mode("Ada Lovelace"), TypeMode::Paced);
		assert_eq!(auto_mode(&"x".repeat(PACED_MAX_CHARS)), TypeMode::Paced);
		assert_eq!(auto_mode(&"x".repeat(PACED_MAX_CHARS + 1)), TypeMode::Paste);
		// Enter would submit or send, Tab would leave the field.
		assert_eq!(auto_mode("hi\nthere"), TypeMode::Paste);
		assert_eq!(auto_mode("a\tb"), TypeMode::Paste);
	}

	#[test]
	fn type_script_budgets_its_own_text_and_keeps_placeholders_in_text() {
		let s = type_script("#e", "__KEY_WAIT__ é", None, TypeMode::Keys);
		assert!(s.contains("k.wait = 3000;"), "budget not substituted");
		assert!(s.contains("\"__KEY_WAIT__ é\""), "text was rewritten by a placeholder");
	}

	#[test]
	fn parse_target_variants() {
		assert_eq!(parse_target("\"true\""), Ok(None));
		let t = parse_target("\"{\\\"x\\\":10.5,\\\"y\\\":20,\\\"desc\\\":\\\"button \\\\\\\"Go\\\\\\\"\\\"}\"")
			.unwrap()
			.unwrap();
		assert_eq!((t.x, t.y), (10.5, 20.0));
		assert_eq!(t.desc, "button \"Go\"");
		assert_eq!(
			parse_target("\"occluded:div#overlay\""),
			Err("occluded:div#overlay".into())
		);
		assert_eq!(parse_target("\"stale\""), Err("stale".into()));
	}

	#[test]
	fn scripts_are_bare_expressions() {
		// async_eval wraps every script as `return (<expr>);` — a trailing
		// semicolon or leftover placeholder would be a SyntaxError at runtime.
		for s in [
			click_locate_script("@1", None),
			hover_locate_script("#a", Some("text:Saved")),
			key_focus_script(None, None),
			key_focus_script(Some("@2"), None),
			type_script("#t", "he\"llo", None, TypeMode::Paced),
			type_script("#t", "x", Some("text:Saved"), TypeMode::Paste),
			type_script("#t", "a\nb", None, TypeMode::Keys),
			typing_step_script(1, 90),
			select_option_script("#s", "v", None),
			scroll_script("#c", "down", Some(10)),
			window_scroll_script("up", None),
			window_scroll_script("bottom", None),
			effect_script(None),
			effect_script(Some("url:/next")),
			dismiss_overlay_script(),
		] {
			assert!(!s.trim_end().ends_with(';'), "trailing semicolon in {s}");
			// Placeholders are `__UPPER__`; every runtime name in these scripts
			// (__resolve, __done, __vfy, __octoweb_pre) is lowercase after the
			// underscores. Scanning beats a list nobody remembers to extend.
			assert!(
				!s.match_indices("__")
					.any(|(i, _)| s[i + 2..].starts_with(|c: char| c.is_ascii_uppercase())),
				"unreplaced placeholder in {s}"
			);
		}
	}

	#[test]
	fn expect_dsl_maps_kinds() {
		assert_eq!(expect_json(None), "null");
		assert_eq!(expect_json(Some("")), "null");
		assert_eq!(
			expect_json(Some("Request sent")),
			"{\"kind\":\"text\",\"value\":\"Request sent\"}"
		);
		assert_eq!(expect_json(Some("text:hi")), "{\"kind\":\"text\",\"value\":\"hi\"}");
		assert_eq!(
			expect_json(Some("gone:Loading")),
			"{\"kind\":\"text_gone\",\"value\":\"Loading\"}"
		);
		assert_eq!(
			expect_json(Some("url:/dashboard")),
			"{\"kind\":\"url\",\"value\":\"/dashboard\"}"
		);
		assert_eq!(
			expect_json(Some("selector:.ok")),
			"{\"kind\":\"selector\",\"value\":\".ok\"}"
		);
		assert_eq!(
			expect_json(Some("selector_gone:.spinner")),
			"{\"kind\":\"selector_gone\",\"value\":\".spinner\"}"
		);
		// Unknown prefix (a URL value) → treated as plain text, kept whole.
		assert_eq!(
			expect_json(Some("https://x.test/a")),
			"{\"kind\":\"text\",\"value\":\"https://x.test/a\"}"
		);
	}

	#[test]
	fn parse_dismiss_variants() {
		let r = parse_dismiss(
			"\"{\\\"x\\\":12,\\\"y\\\":34,\\\"desc\\\":\\\"Reject all\\\",\\\"kind\\\":\\\"reject\\\"}\"",
		)
		.unwrap();
		assert_eq!((r.x, r.y, r.kind.as_str()), (Some(12.0), Some(34.0), "reject"));
		let n = parse_dismiss("\"{\\\"kind\\\":\\\"none\\\"}\"").unwrap();
		assert_eq!(n.kind, "none");
		assert!(n.x.is_none());
		let a = parse_dismiss("\"{\\\"kind\\\":\\\"accept-only\\\",\\\"desc\\\":\\\"Accept all\\\"}\"").unwrap();
		assert_eq!((a.kind.as_str(), a.desc.as_str()), ("accept-only", "Accept all"));
	}

	#[test]
	fn selector_is_json_escaped() {
		let s = click_locate_script("a[href=\"x\"]", None);
		assert!(s.contains("var SEL = \"a[href=\\\"x\\\"]\";"));
		let k = key_focus_script(None, None);
		assert!(k.contains("var SEL = null;"));
	}
}
