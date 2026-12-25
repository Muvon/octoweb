//! `browser_snapshot`: the script that maps a page's controls to numeric refs, and the
//! reader of what it returns.
//!
//! The script discovers interactive elements, assigns `@N` refs, stores a
//! `Map<string, Element>` on `window.__octoweb_refs` for subsequent tool calls
//! (click, type, hover, etc.) to resolve by ref. It returns JSON holding a compact text
//! representation optimised for LLM token efficiency, and the same elements as data.
//! [`answer`] turns that into the tool's answer.
//!
//! Notes:
//! - `__octoweb_refs` (element lookup) and `__octoweb_refkeys` (a WeakMap giving
//!   each element a **stable** `@N` across snapshots) live on `window`, so a
//!   ref keeps pointing at the same element until navigation tears the context
//!   down. Stable refs are what make `diff` meaningful.
//! - Same-origin iframes and open shadow roots are scanned recursively; the
//!   resulting @refs hold direct element references, so click/type work inside
//!   them even though `document.querySelector` can't reach there.
//! - Cross-origin iframe contents and closed shadow roots are skipped.
//! - Sensitive input values (passwords, card numbers, etc.) are never returned.
//! - Header carries page state (title, h1–h3, alert/status/dialog text) and a
//!   count of present-but-hidden controls, so outcome checks ("Request sent",
//!   "Access denied") don't need a `browser_execute_js` round-trip.
//! - `within` scopes the scan to one container (a dialog, a form); `diff`
//!   returns only elements that appeared/changed/left since the last snapshot —
//!   on a busy SPA that's the difference between 8 lines and 200.

use serde::Deserialize;

use crate::mcp::output::{fence_untrusted, Json, Snapshot};
use crate::sanitize::{sanitize_text, sanitize_url};

/// Default cap on emitted element lines. A dense SPA yields several hundred;
/// past this the map costs more context than the task it is supporting.
pub const DEFAULT_LIMIT: usize = 200;

/// Build the snapshot expression. `within` is an optional CSS selector or `@ref`
/// to scope the scan; `diff` limits output to changes since the previous
/// snapshot of the same tab; `find` keeps only lines containing that text; and
/// `limit` caps how many lines are emitted (0 = uncapped).
pub fn snapshot_script(within: Option<&str>, diff: bool, find: Option<&str>, limit: usize) -> String {
	let root_expr = match within {
		Some(sel) if sel.starts_with('@') => {
			let s = serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".into());
			format!("(window.__octoweb_refs && window.__octoweb_refs.get({s})) || null")
		}
		Some(sel) => {
			let s = serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".into());
			format!("(function(){{ try {{ return document.querySelector({s}); }} catch(e) {{ return null; }} }})()")
		}
		None => "document".into(),
	};
	let within_desc = match within {
		Some(sel) => serde_json::to_string(sel).unwrap_or_else(|_| "\"\"".into()),
		None => "null".into(),
	};
	let find_expr = match find.filter(|f| !f.trim().is_empty()) {
		Some(f) => serde_json::to_string(f).unwrap_or_else(|_| "null".into()),
		None => "null".into(),
	};
	SNAPSHOT_TEMPLATE
		.replace("__ROOT__", &root_expr)
		.replace("__WITHIN__", &within_desc)
		.replace("__DIFF__", if diff { "true" } else { "false" })
		.replace("__FIND__", &find_expr)
		.replace("__LIMIT__", &limit.to_string())
		.replace("__URL_SHOWN__", &URL_SHOWN.to_string())
}

/// Characters of the page's address in the text's first line.
const URL_SHOWN: usize = 150;

/// Read what the script's evaluation handed back: a JSON string that holds the JSON object
/// the script built. The text is what the script wrote; the data has secrets in URLs and
/// card numbers in values redacted, and no `href` that carried a secret.
pub fn answer(tab_id: usize, raw: &str) -> Result<Json<Snapshot>, String> {
	let unreadable = |e: serde_json::Error| format!("the page did not return a readable snapshot: {e}");
	let payload: String = serde_json::from_str(raw).map_err(unreadable)?;
	let payload: serde_json::Value = serde_json::from_str(&payload).map_err(unreadable)?;
	if let Some(refusal) = payload["error"].as_str() {
		return Err(refusal.to_string());
	}
	let text = String::deserialize(&payload["text"]).map_err(unreadable)?;
	let mut snapshot = Snapshot::deserialize(&payload).map_err(unreadable)?;
	snapshot.tab_id = tab_id;
	let url = sanitize_url(&snapshot.url);
	let shown = |url: &str| url.chars().take(URL_SHOWN).collect::<String>();
	let text = text.replacen(&shown(&snapshot.url), &shown(&url), 1);
	snapshot.url = url;
	for element in &mut snapshot.elements {
		// A redacted address opens the wrong page, so it is left out rather than altered.
		element.href = element.href.take().filter(|href| sanitize_url(href) == *href);
		element.value = element.value.as_deref().map(sanitize_text);
	}
	Ok(Json::with_text(snapshot, fence_untrusted(&text)))
}

const SNAPSHOT_TEMPLATE: &str = r#"
(function() {
  var DIFF = __DIFF__;
  var WITHIN = __WITHIN__;
  var FIND = __FIND__;
  var LIMIT = __LIMIT__;
  var VALUE_MAX = 2000;       // chars of a field's value in the data; lines cut shorter
  var OPTIONS_SHOWN = 10;     // choices of a select in its line, besides the chosen ones
  // A cut can split a surrogate pair, and Rust cannot parse the lone half.
  function encode(payload) {
    return JSON.stringify(payload, function (k, v) {
      // `this[k]` is the value before any `toJSON`: old libraries give arrays one that
      // returns text.
      var raw = this[k];
      if (typeof raw !== 'object' || Array.isArray(raw)) v = raw;
      return typeof v === 'string' && v.toWellFormed ? v.toWellFormed() : v;
    });
  }
  var root = __ROOT__;
  if (WITHIN !== null && !root) {
    return encode({ error: 'within: no element matched ' + WITHIN + ' — re-snapshot without `within`, or fix the selector.' });
  }
  if (!root) root = document;

  // Stable ref registry: same element → same @N across snapshots.
  if (!window.__octoweb_refkeys) {
    Object.defineProperty(window, '__octoweb_refkeys', { value: new WeakMap(), configurable: true });
  }
  var refkeys = window.__octoweb_refkeys;
  function assignRef(el) {
    var ref = refkeys.get(el);
    if (!ref) {
      window.__octoweb_refctr = (window.__octoweb_refctr || 0) + 1;
      ref = '@' + window.__octoweb_refctr;
      refkeys.set(el, ref);
    }
    return ref;
  }

  var refs = new Map();       // ref -> element (this snapshot's actionable set)
  var seen = new WeakSet();
  var cur = {};               // ref -> line
  var data = {};              // ref -> the same element as data
  var keys = {};              // ref -> line and data
  var order = [];             // refs in document order
  var hiddenControls = 0;
  var crossFrames = 0;        // iframes we could not see into (cross-origin)
  var crossFrameUrls = [];

  // `quiet` checks don't count toward the present-but-hidden note: that note is
  // about the scan, not about probing for a menu trigger.
  function isVisible(el, quiet) {
    if (el.tagName === 'INPUT' && el.type === 'hidden') return true;
    var style = getComputedStyle(el);
    if (style.display === 'none') return false;
    if (style.visibility === 'hidden' || style.opacity === '0') {
      var r0 = el.getBoundingClientRect();
      if (!quiet && r0.width > 0 && r0.height > 0) hiddenControls++;
      return false;
    }
    if (el.offsetParent === null && style.position !== 'fixed' && style.position !== 'sticky') return false;
    var rect = el.getBoundingClientRect();
    return rect.width > 0 || rect.height > 0;
  }

  function getRole(el) {
    var role = el.getAttribute('role');
    if (role) return role;
    var tag = el.tagName.toLowerCase();
    if (tag === 'a') return 'link';
    if (tag === 'button') return 'button';
    if (tag === 'select') return 'combobox';
    if (tag === 'textarea') return 'textbox';
    if (tag === 'input') {
      var t = el.type;
      if (t === 'checkbox') return 'checkbox';
      if (t === 'radio') return 'radio';
      if (t === 'submit' || t === 'button' || t === 'reset' || t === 'image') return 'button';
      if (t === 'hidden') return 'hidden';
      if (t === 'range') return 'slider';
      if (t === 'file') return 'file';
      return 'textbox';
    }
    if (el.isContentEditable) return 'textbox';
    if (el.getAttribute('onclick')) return 'button';
    return tag;
  }

  function labelledBy(el) {
    var ids = el.getAttribute('aria-labelledby');
    if (!ids) return '';
    var doc = el.ownerDocument, out = [];
    ids.split(/\s+/).forEach(function (id) { var n = doc.getElementById(id); if (n) out.push(n.innerText || n.textContent || ''); });
    return out.join(' ');
  }
  function controlLabel(el) {
    var labels = el.labels;
    if (labels && labels.length) return labels[0].innerText || labels[0].textContent || '';
    var wrap = el.closest && el.closest('label');
    if (wrap) return wrap.innerText || wrap.textContent || '';
    return '';
  }
  // Image- and icon-only links and buttons carry their name on a child.
  function childName(el) {
    var n = el.querySelector('img[alt]:not([alt=""]),[aria-label]:not([aria-label=""]),svg title');
    return n ? (n.getAttribute('alt') || n.getAttribute('aria-label') || n.textContent || '') : '';
  }
  // Its value is the label on it.
  function isButtonInput(el) { return el.tagName === 'INPUT' && /^(submit|button|reset)$/.test(el.type); }
  function getText(el) {
    var tag = el.tagName;
    var isControl = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
    var text = el.getAttribute('aria-label')
      || labelledBy(el)
      || (isControl ? controlLabel(el) : '')
      || (isButtonInput(el) ? el.value : '')
      || el.getAttribute('title')
      || el.getAttribute('alt')
      || el.getAttribute('placeholder')
      || (isControl ? '' : (el.innerText || '').trim() || childName(el));
    return clean(text, 80);
  }

  var SENSITIVE_NAMES = /password|passwd|pwd|secret|token|csrf|xsrf|api_key|apikey|auth_token|access_token|refresh_token|session|nonce|ssn|credit.?card|cc.?number|card.?number|card.?no|card.?#|cc.?num|acct.?num|cvv|cvc|csc|cvn|security.?code|verification|card.?identification|otp|expir|exp.?date|exp.?month|exp.?year|ccmonth|cardmonth|card.?holder|name.?on.?card|cc.?name|cc.?full.?name/i;
  // Apart from the list above: "pin" is also inside shipping, typing and opinion.
  var PIN_NAME = /(?:^|[^a-zA-Z])pin(?:$|[^a-z]|code|number)|[a-z]Pin(?:$|[^a-z])|(?:^|[^a-zA-Z])Pin(?:$|[^a-z]|Code|Number)|(?:^|[^A-Z])PIN(?:$|[^A-Z])|pin$/;
  function isSensitiveName(name) { return SENSITIVE_NAMES.test(name) || PIN_NAME.test(name); }
  var SENSITIVE_AC = /^(cc-|new-password|current-password)/;
  function isSensitiveInput(el) {
    if (el.type === 'password' || el.type === 'hidden') return true;
    if (isSensitiveName(el.name || '')) return true;
    if (isSensitiveName(el.id || '')) return true;
    var ac = el.getAttribute('autocomplete') || '';
    if (SENSITIVE_AC.test(ac)) return true;
    return false;
  }

  // innerText keeps a space between blocks; placeholder nodes (Medium's
  // "Title" / "Tell your story…") are not content.
  function editorText(el) {
    var ce = el.innerText || el.textContent || '';
    Array.prototype.forEach.call(el.querySelectorAll('[class*="placeholder" i],[class*="defaultvalue" i]'),
      function (p) { ce = ce.replace(p.innerText || p.textContent, ''); });
    return ce.trim().replace(/\s+/g, ' ');
  }

  // Undefined for what cannot be checked.
  function checkedState(el) {
    if (el.tagName === 'INPUT' && (el.type === 'checkbox' || el.type === 'radio')) return el.checked;
    var aria = el.getAttribute('aria-checked');
    return aria === 'true' ? true : aria === 'false' ? false : undefined;
  }

  function getAttrs(el, text) {
    var parts = [];
    var tag = el.tagName.toLowerCase();
    if (tag === 'a' && el.href) {
      try { parts.push('href=' + new URL(el.href).pathname.substring(0, 60)); }
      catch(e) { parts.push('href=' + el.getAttribute('href')); }
    }
    if (tag === 'input') {
      if (el.type && el.type !== 'text') parts.push('type=' + el.type);
      if (el.placeholder) parts.push('placeholder=' + el.placeholder.substring(0, 40));
    }
    var checked = checkedState(el);
    if (checked !== undefined) parts.push(checked ? 'checked' : 'unchecked');
    if (tag === 'input' && el.value && !isSensitiveInput(el) && !(isButtonInput(el) && text === clean(el.value, 80))) {
      parts.push('val=' + el.value.substring(0, 40));
    }
    if (tag === 'textarea' && el.value && !isSensitiveInput(el)) parts.push('val=' + el.value.substring(0, 40));
    if (tag === 'select') {
      var opts = Array.from(el.options);
      var choice = function (o) { return (o.selected ? '*' : '') + o.text.trim().substring(0, 30) + '=' + o.value; };
      var shown = opts.slice(0, OPTIONS_SHOWN).map(choice);
      if (opts.length > OPTIONS_SHOWN) {
        shown = shown.concat('...', opts.slice(OPTIONS_SHOWN).filter(function (o) { return o.selected; }).map(choice));
      }
      if (shown.length) parts.push('options=[' + shown.join('|') + ']');
    }
    if (el.disabled) parts.push('disabled');
    if (el.required) parts.push('required');
    if (el.readOnly) parts.push('readonly');
    if (el.name) parts.push('name=' + el.name);
    if (el.isContentEditable && tag !== 'input' && tag !== 'textarea') {
      parts.push('contenteditable');
      // getText prefers aria-label, so a rich editor's line was byte-identical
      // whether it held a 280-character draft or nothing at all. Inputs and
      // textareas get val= above; give the editors the same, or "re-read each
      // part before you submit" is not executable on the sites that use them.
      if (!isSensitiveInput(el)) {
        var ce = editorText(el);
        parts.push('val=' + (ce.length > 40 ? ce.substring(0, 40) + '…' : ce));
      }
    }
    return parts.length ? ' ' + parts.join(' ') : '';
  }

  // Keys follow `output::Element`; one with nothing to say is left out.
  function describe(el, ref, role, text) {
    var o = { ref: ref, role: role, name: text };
    if (role === 'clickable') return o;
    var tag = el.tagName.toLowerCase();
    var value = '';
    // An SVG link's href is an object, not a URL.
    if (tag === 'a' && typeof el.href === 'string' && el.href) o.href = el.href;
    if (tag === 'input' && el.type && el.type !== 'text') o.type = el.type;
    var checked = checkedState(el);
    if (checked !== undefined) o.checked = checked;
    if (tag === 'select') {
      o.options = Array.from(el.options).map(function (opt) { return { value: opt.value, label: opt.text.trim() }; });
    }
    if (!isSensitiveInput(el)) {
      if (tag === 'input' || tag === 'textarea' || tag === 'select') value = el.value;
      else if (el.isContentEditable) value = editorText(el);
    }
    if (value) o.value = value.substring(0, VALUE_MAX);
    if (el.disabled) o.disabled = true;
    if (el.required) o.required = true;
    if (el.readOnly) o.readonly = true;
    return o;
  }

  function record(el, role) {
    var ref = assignRef(el);
    refs.set(ref, el);
    var text = getText(el);
    var attrs = role === 'clickable' ? '' : getAttrs(el, text);
    var textPart = text ? ' "' + text.replace(/"/g, '\\"') + '"' : '';
    cur[ref] = ref + ' ' + role + textPart + attrs;
    data[ref] = describe(el, ref, role, text);
    // What `diff` compares. The line leaves out states, later options and long values.
    keys[ref] = cur[ref] + '\n' + encode(data[ref]);
    order.push(ref);
  }

  var SEL = 'a[href],button,input,select,textarea,'
    + '[role=button],[role=link],[role=tab],[role=menuitem],[role=menuitemcheckbox],'
    + '[role=menuitemradio],[role=option],[role=checkbox],[role=radio],[role=switch],'
    + '[role=textbox],[role=combobox],[role=searchbox],[role=slider],[role=spinbutton],'
    + '[role=treeitem],[onclick],[contenteditable]:not([contenteditable=false])';

  // Controls that match `find` but are not rendered — an item of a closed menu,
  // a collapsed section, an inactive tab. "No elements matching" alone sends an
  // agent into browser_execute_js to hunt for a control it cannot click anyway.
  var hiddenMatches = [];
  function scan(node) {
    var elements = node.querySelectorAll(SEL);
    for (var i = 0; i < elements.length; i++) {
      var el = elements[i];
      if (seen.has(el)) continue;
      if (!isVisible(el)) {
        if (FIND && hiddenMatches.length < 3 && hiddenMatches.indexOf(el) === -1
            && getText(el).toLowerCase().indexOf(FIND.toLowerCase()) !== -1) hiddenMatches.push(el);
        continue;
      }
      seen.add(el);
      record(el, getRole(el));
    }
    var iframes = node.querySelectorAll('iframe');
    for (var j = 0; j < iframes.length; j++) {
      var cd = null;
      try { cd = iframes[j].contentDocument; } catch(e) { cd = null; }
      // Cross-origin: contentDocument is null or throws. Count it — silently
      // skipping is how a payment form or consent dialog goes missing from the
      // map with nothing telling the caller to look elsewhere.
      if (cd) scan(cd);
      else { crossFrames++; if (crossFrameUrls.length < 3) { try { crossFrameUrls.push(iframes[j].src || '(no src)'); } catch(e) {} } }
    }
    var tagged = window.__octoweb_listeners;
    var all = node.querySelectorAll('*');
    for (var k = 0; k < all.length; k++) {
      var n = all[k];
      if (n.shadowRoot) scan(n.shadowRoot);
      if (tagged && tagged.has(n) && !seen.has(n) && isVisible(n) && !n.querySelector(SEL)) {
        seen.add(n);
        record(n, 'clickable');
      }
    }
  }

  // A scoped element root: include it if it is itself interactive, then descend.
  if (root.nodeType === 1 && root.matches && root.matches(SEL) && isVisible(root)) {
    seen.add(root);
    record(root, getRole(root));
  }
  scan(root);

  // Page state (always emitted, even in diff mode — it's the outcome signal).
  function clean(t, n) { return (t || '').trim().replace(/\s+/g, ' ').substring(0, n); }
  function visibleText(el, n) {
    var st = getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden') return '';
    return clean(el.innerText, n);
  }
  var state = [], headings = [], notices = [];
  var heads = [], hs = document.querySelectorAll('h1,h2,h3');
  for (var h = 0; h < hs.length && heads.length < 6; h++) {
    var ht = visibleText(hs[h], 80);
    if (ht) {
      headings.push(ht);
      heads.push(hs[h].tagName.toLowerCase() + ' "' + ht.replace(/"/g, '\\"') + '"');
    }
  }
  if (heads.length) state.push(heads.join(' · '));
  var live = document.querySelectorAll('[role=alert],[role=status],[aria-live=polite],[aria-live=assertive],[role=dialog],[role=alertdialog],[aria-modal=true],dialog[open]');
  var liveSeen = 0;
  for (var l = 0; l < live.length && liveSeen < 4; l++) {
    var lt = visibleText(live[l], 160);
    if (!lt) continue;
    var lrole = live[l].getAttribute('role') || (live[l].tagName === 'DIALOG' ? 'dialog' : (live[l].getAttribute('aria-modal') ? 'dialog' : 'live'));
    state.push(lrole + ': "' + lt.replace(/"/g, '\\"') + '"');
    notices.push(lrole + ': ' + lt);
    liveSeen++;
  }

  var prev = window.__octoweb_snaplines || {};
  var prevRefs = window.__octoweb_refs;

  // A `within` scan sees only one container. Replacing the registries wholesale
  // would stale every ref outside it and make the next diff report the rest of
  // the page as brand new — so a scoped snapshot merges instead of overwriting.
  var nextRefs = refs;
  var nextKeys = keys;
  if (WITHIN !== null) {
    if (prevRefs && prevRefs.forEach) {
      nextRefs = new Map();
      prevRefs.forEach(function (v, k) { nextRefs.set(k, v); });
      refs.forEach(function (v, k) { nextRefs.set(k, v); });
    }
    nextKeys = {};
    for (var bk in prev) { if (Object.prototype.hasOwnProperty.call(prev, bk)) nextKeys[bk] = prev[bk]; }
    for (var ck in keys) { if (Object.prototype.hasOwnProperty.call(keys, ck)) nextKeys[ck] = keys[ck]; }
  }
  Object.defineProperty(window, '__octoweb_refs', { value: nextRefs, configurable: true });

  // Refs of the last snapshot that this one no longer lists. Under `within`
  // the unscanned rest of the page is absent from `cur` without having gone
  // anywhere, so only a ref that was inside the scope — or has left the
  // document — counts, and leaves the registries.
  function inScope(el) {
    for (var n = el; n; n = n.parentNode || n.host) if (n === root) return true;
    return false;
  }
  var removed = [];
  for (var pk in prev) {
    if (!Object.prototype.hasOwnProperty.call(prev, pk) || pk in cur) continue;
    var pel = prevRefs && prevRefs.get ? prevRefs.get(pk) : null;
    if (WITHIN === null || !pel || !pel.isConnected || inScope(pel)) removed.push(pk);
  }
  if (WITHIN !== null) {
    removed.forEach(function (k) { if (nextRefs.delete) nextRefs.delete(k); delete nextKeys[k]; });
  }

  // Diff against the previous snapshot of this tab, then store the new baseline.
  // Refs are filtered, not lines: text and data come from the same list.
  var outRefs = DIFF ? order.filter(function (r) { return keys[r] !== prev[r]; }) : order;
  Object.defineProperty(window, '__octoweb_snaplines', { value: nextKeys, configurable: true });

  // Filter, then cap. Both are about the caller's context budget: a dense app
  // yields hundreds of lines, and an agent that spends its window on the map
  // has none left for the task.
  if (FIND) {
    var needle = FIND.toLowerCase();
    outRefs = outRefs.filter(function (r) { return cur[r].toLowerCase().indexOf(needle) !== -1; });
  }
  var matched = outRefs.length;
  var dropped = 0;
  if (LIMIT > 0 && outRefs.length > LIMIT) {
    dropped = outRefs.length - LIMIT;
    outRefs = outRefs.slice(0, LIMIT);
  }

  // The document scroller is often not the one that scrolls: app shells put the
  // real extent on an inner div, and reporting the window's 900px of 900px told
  // an agent paging a feed that it had already reached the end.
  function scroller() {
    var se = document.scrollingElement || document.documentElement;
    var best = se, bestExtra = se.scrollHeight - se.clientHeight, name = 'page';
    var all = document.querySelectorAll('*');
    for (var i = 0; i < all.length; i++) {
      var e = all[i];
      var extra = e.scrollHeight - e.clientHeight;
      if (extra <= bestExtra) continue;   // cheap test first — style lookup is not
      var ov = getComputedStyle(e).overflowY;
      if (ov !== 'auto' && ov !== 'scroll') continue;
      best = e; bestExtra = extra;
      name = e.tagName.toLowerCase()
        + (e.id ? '#' + e.id : (e.classList && e.classList[0] ? '.' + e.classList[0] : ''));
    }
    return { el: best, name: name };
  }
  var sc = scroller();
  var se = sc.el;
  var meta = 'page: ' + location.href.substring(0, __URL_SHOWN__)
    + (document.title ? ' | title: ' + clean(document.title, 80) : '')
    + (WITHIN !== null ? ' | within: ' + WITHIN : '')
    + ' | viewport ' + Math.round(se.scrollTop) + '-' + Math.round(se.scrollTop + se.clientHeight)
    + ' of ' + Math.round(se.scrollHeight) + 'px'
    + (sc.name === 'page' ? '' : ' in ' + sc.name);

  var header;
  if (DIFF) {
    header = matched === 0 && removed.length === 0
      ? '(no changes since last snapshot)'
      : matched + ' new/changed' + (removed.length ? ', ' + removed.length + ' removed (' + removed.join(' ') + ')' : '') + ' — refs stable across snapshots:';
  } else {
    header = matched === 0
      ? (FIND ? '(no elements matching find: ' + FIND + ')' : '(no interactive elements found)')
      : matched + ' elements' + (FIND ? ' matching ' + FIND : '') + ' (refs stable until navigation):';
  }
  // The opener of a hidden control is the nearest visible menu button or
  // collapsed toggle that shares an ancestor with it in the same tree: a web
  // component keeps a menu and its trigger in one shadow root, and past <body>
  // any header menu on the page would match.
  function opener(el) {
    for (var n = el.parentNode; n && n.nodeName !== 'BODY'; n = n.parentNode) {
      var cands = n.querySelectorAll('[aria-haspopup]:not([aria-haspopup=false]),[aria-expanded=false]');
      for (var c = 0; c < cands.length; c++) {
        if (!cands[c].contains(el) && isVisible(cands[c], true)) return cands[c];
      }
    }
    return null;
  }
  var hiddenLines = [];
  if (FIND && !DIFF && matched === 0 && hiddenMatches.length) {
    var found = hiddenMatches.map(function (h) {
      var line = 'not rendered: ' + getRole(h) + ' "' + getText(h).replace(/"/g, '\\"') + '"';
      var op = opener(h);
      if (!op) return { line: line + ' — present but not displayed in this state of the page; clicking it fails' };
      var oref = assignRef(op);
      nextRefs.set(oref, op);
      return { opens: true, line: line + ' — in a closed menu: browser_click ' + oref + ' ' + getRole(op) + ' "' + getText(op).replace(/"/g, '\\"') + '" to open it, then find again' };
    });
    found.sort(function (a, b) { return (b.opens ? 1 : 0) - (a.opens ? 1 : 0); });
    hiddenLines = found.map(function (f) { return f.line; });
  }
  var notes = [];
  function note(joint, sentence) {
    header += joint + sentence;
    notes.push(sentence);
  }
  if (dropped) note(' — ', 'showing first ' + LIMIT + ', +' + dropped + ' more (narrow with find:"text" or within:"<selector>", or raise limit)');
  if (hiddenControls) note(' +', hiddenControls + ' present-but-hidden controls (auto-hiding UI: browser_hover a visible element or the page centre to reveal, then re-snapshot)');
  if (crossFrames) note(' +', crossFrames + ' cross-origin frame(s) NOT scannable' + (crossFrameUrls.length ? ' (' + crossFrameUrls.join(' ') + ')' : '') + ' — browser_navigate to the frame URL to work inside it');
  notes = notes.concat(hiddenLines);

  var out = [meta];
  if (state.length) out.push(state.join('\n'));
  out.push(header);
  if (outRefs.length) out.push(outRefs.map(function (r) { return cur[r]; }).join('\n'));
  out = out.concat(hiddenLines);
  return encode({
    text: out.join('\n'),
    url: location.href,
    title: document.title,
    headings: headings,
    notices: notices,
    elements: outRefs.map(function (r) { return data[r]; }),
    total: matched,
    removed: DIFF ? removed : [],
    notes: notes
  });
})()
"#;

#[cfg(test)]
mod tests {
	use rmcp::handler::server::tool::IntoCallToolResult;
	use rmcp::model::CallToolResponse;

	use super::{answer, snapshot_script, URL_SHOWN};
	use crate::mcp::output::Snapshot;

	/// Stands in for the page; a test fills `controls`.
	const DOM: &str = r#"
		function el(tag, props) {
			var attrs = props.attrs || {};
			return Object.assign({
				tagName: tag, offsetParent: {}, labels: [], type: '', name: '', id: '', innerText: '',
				getAttribute: function (n) { return n in attrs ? attrs[n] : null; },
				getBoundingClientRect: function () { return { width: 10, height: 10 }; },
				closest: function () { return null; },
				querySelector: function () { return null; }
			}, props);
		}
		var controls = [];
		var window = {}, location = { href: 'https://example.com/' };
		var getComputedStyle = function () { return {}; };
		var document = {
			title: 'Stand-in',
			scrollingElement: { scrollTop: 0, scrollHeight: 100, clientHeight: 100 },
			querySelectorAll: function (s) { return s.indexOf('a[href],') === 0 ? controls : []; }
		};
	"#;

	/// What node writes for `source` run over [`DOM`]; none without node.
	fn run_over_dom(name: &str, source: &str) -> Option<String> {
		let out = crate::a2ui_js::run_node(name, &format!("{DOM}\n{source}"), &[])?;
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		Some(String::from_utf8(out.stdout).unwrap())
	}

	/// The answer's text block, as a client that reads text gets it.
	fn text_block(raw: &str) -> String {
		let Ok(CallToolResponse::Complete(result)) = answer(7, raw).expect("a snapshot").into_call_tool_result() else {
			panic!("a finished call");
		};
		serde_json::to_string(&result.content).unwrap()
	}

	/// The callback value: the script's JSON, encoded once more by WebKit.
	fn callback(payload: serde_json::Value) -> String {
		serde_json::to_string(&payload.to_string()).unwrap()
	}

	fn page(elements: serde_json::Value) -> serde_json::Value {
		serde_json::json!({
			"text": "page: https://example.com",
			"url": "https://example.com/?token=abc",
			"title": "Example",
			"headings": ["Sign in"],
			"notices": ["alert: Wrong code"],
			"elements": elements,
			"total": 3,
			"removed": ["@9"],
			"notes": ["showing first 1, +2 more"],
		})
	}

	fn data(raw: &str) -> Snapshot {
		answer(7, raw).expect("a snapshot").data
	}

	#[test]
	fn answer_reads_a_full_payload() {
		let snapshot = data(&callback(page(serde_json::json!([{
			"ref": "@1", "role": "combobox", "name": "Country", "value": "4111 1111 1111 1111",
			"href": "https://example.com/next?token=secret&page=2", "type": "search", "checked": false,
			"disabled": true, "required": true, "readonly": true,
			"options": [{"value": "ua", "label": "Ukraine"}],
		}]))));
		assert_eq!(snapshot.tab_id, 7);
		assert_eq!(snapshot.url, "https://example.com/?token=[REDACTED]");
		assert_eq!(snapshot.headings, ["Sign in"]);
		assert_eq!(snapshot.notices, ["alert: Wrong code"]);
		assert_eq!(snapshot.total, 3);
		assert_eq!(snapshot.removed, ["@9"]);
		assert_eq!(snapshot.notes.len(), 1);
		let element = &snapshot.elements[0];
		assert_eq!(element.href, None, "it carried a secret");
		assert!(!element.value.as_deref().unwrap().contains("4111 1111 1111 1111"));
		assert_eq!(element.checked, Some(false));
		assert!(element.disabled && element.required && element.readonly);
		assert_eq!(element.options[0].label, "Ukraine");
	}

	#[test]
	fn a_secret_in_the_address_stays_out_of_the_text_too() {
		for url in [
			"https://example.com/#access_token=secret".to_string(),
			// The first line shows the address cut, here in the middle of the secret.
			format!("https://example.com/{}?token=secretsecret", "a".repeat(URL_SHOWN - 30)),
		] {
			let shown: String = url.chars().take(URL_SHOWN).collect();
			let raw = callback(serde_json::json!({
				"url": url, "title": "", "headings": [], "notices": [], "elements": [], "total": 0, "removed": [], "notes": [],
				"text": format!("page: {shown} | viewport 0-10 of 10px"),
			}));
			let text = text_block(&raw);
			assert!(!text.contains("secre"), "{text}");
			assert!(text.contains("| viewport 0-10"), "{text}");
		}
	}

	#[test]
	fn answer_accepts_absent_keys() {
		let snapshot = data(&callback(page(
			serde_json::json!([{"ref": "@1", "role": "button", "name": ""}]),
		)));
		let element = &snapshot.elements[0];
		assert!(element.value.is_none() && element.href.is_none() && element.r#type.is_none());
		assert!(element.checked.is_none() && element.options.is_empty());
		assert!(!element.disabled && !element.required && !element.readonly);
	}

	#[test]
	fn answer_keeps_an_address_with_nothing_to_redact() {
		let href = "https://example.com/next?page=2&&q#top";
		let snapshot = data(&callback(page(
			serde_json::json!([{"ref": "@1", "role": "link", "name": "", "href": href}]),
		)));
		assert_eq!(snapshot.elements[0].href.as_deref(), Some(href));
	}

	#[test]
	fn answer_refuses_what_is_not_a_snapshot() {
		let refused = callback(serde_json::json!({"error": "within: no element matched"}));
		assert_eq!(answer(1, &refused).unwrap_err(), "within: no element matched");
		for garbage in ["", "not json", "\"not json\"", "\"{}\""] {
			assert!(
				answer(1, garbage).unwrap_err().contains("readable snapshot"),
				"{garbage}"
			);
		}
	}

	/// Runs the script over a stand-in DOM, so that its payload and `answer` cannot drift apart.
	#[test]
	fn script_payload_is_read_back() {
		let source = format!(
			r#"
			// Old libraries give every array and string a `toJSON` that returns text.
			Array.prototype.toJSON = function () {{ return '[array]'; }};
			String.prototype.toJSON = function () {{ return '"' + this + '"'; }};
			controls = [
				el('INPUT', {{ type: 'password', value: 'hunter2', attrs: {{ placeholder: 'Password' }} }}),
				el('INPUT', {{ type: 'text', value: 'x'.repeat(100), required: true, attrs: {{ 'aria-label': 'Query' }} }}),
				el('INPUT', {{ type: 'submit', value: 'Save' }})
			];
			process.stdout.write(JSON.stringify({}));"#,
			snapshot_script(None, false, None, 200)
		);
		let Some(out) = run_over_dom("snapshot_payload", &source) else {
			return;
		};
		let snapshot = data(&out);
		assert_eq!(snapshot.title, "Stand-in");
		assert_eq!(snapshot.total, 3);
		let [password, query, save] = &snapshot.elements[..] else {
			panic!("three elements, got {:?}", snapshot.elements);
		};
		assert_eq!((password.name.as_str(), password.value.as_deref()), ("Password", None));
		assert_eq!(password.r#type.as_deref(), Some("password"));
		assert_eq!(query.value.as_deref().map(str::len), Some(100));
		assert!(query.required && query.r#type.is_none());
		assert_eq!((save.name.as_str(), save.value.as_deref()), ("Save", Some("Save")));

		let text = text_block(&out);
		for element in &snapshot.elements {
			assert!(text.contains(&element.r#ref), "{} missing from {text}", element.r#ref);
		}
		assert!(!text.contains("val=Save"), "the name says it: {text}");
	}

	#[test]
	fn diff_sees_what_a_line_leaves_out() {
		let source = format!(
			r#"
			var options = Array.from({{ length: 20 }}, function (_, i) {{
				return {{ value: 'v' + i, text: 'O' + i, selected: i === 12 }};
			}});
			var toggle = {{ role: 'switch', 'aria-checked': 'false' }};
			controls = [
				el('DIV', {{ attrs: toggle }}),
				el('SELECT', {{ value: 'v12', options: options }}),
				el('TEXTAREA', {{ value: 'a'.repeat(60) }}),
				el('BUTTON', {{ innerText: 'Still' }})
			];
			{first};
			toggle['aria-checked'] = 'true';
			options[12].selected = false;
			options[15].selected = true;
			controls[1].value = 'v15';
			controls[2].value = 'a'.repeat(50) + 'b'.repeat(10);
			process.stdout.write(JSON.stringify({second}));"#,
			first = snapshot_script(None, false, None, 200),
			second = snapshot_script(None, true, None, 200)
		);
		let Some(out) = run_over_dom("snapshot_diff", &source) else {
			return;
		};
		let snapshot = data(&out);
		let refs: Vec<&str> = snapshot.elements.iter().map(|e| e.r#ref.as_str()).collect();
		assert_eq!(refs, ["@1", "@2", "@3"]);
		assert_eq!(snapshot.elements[0].checked, Some(true));
		let text = text_block(&out);
		assert!(text.contains("@1 switch checked"), "{text}");
		assert!(text.contains("|...|*O15=v15]"), "{text}");
	}

	#[test]
	fn root_expression_by_mode() {
		// No `within` → scans the whole document.
		assert!(snapshot_script(None, false, None, 200).contains("var root = document;"));
		// CSS selector → querySelector, JSON-escaped.
		let css = snapshot_script(Some(".dialog"), false, None, 200);
		assert!(css.contains("document.querySelector(\".dialog\")"));
		assert!(css.contains("var WITHIN = \".dialog\";"));
		// @ref → resolved through the live ref map.
		let refd = snapshot_script(Some("@7"), true, None, 200);
		assert!(refd.contains("window.__octoweb_refs.get(\"@7\")"));
		assert!(refd.contains("var DIFF = true;"));
	}

	#[test]
	fn is_a_bare_expression() {
		for s in [
			snapshot_script(None, false, None, 200),
			snapshot_script(Some("#form"), true, Some("save"), 0),
		] {
			assert!(!s.trim_end().ends_with(';'), "trailing semicolon");
			assert!(
				!s.contains("__ROOT__")
					&& !s.contains("__DIFF__")
					&& !s.contains("__WITHIN__")
					&& !s.contains("__FIND__")
					&& !s.contains("__LIMIT__")
			);
		}
	}
}
