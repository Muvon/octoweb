//! A2UI v1.0 evaluation core, injected into the AI sidebar's script.
//!
//! Split out of `sidebar_html` because it is the one part of the renderer
//! with no DOM in it: JSON-Pointer access, the basic-catalog function
//! registry, ValueRef resolution and the `formatString` interpolation
//! grammar. That makes it runnable — and therefore testable — under node.
//!
//! Spec: <https://a2ui.org/specification/v1.0-a2ui/>

/// Injected into `sidebar_html::HTML` at the `/* A2UI_CORE_JS */` marker.
pub const CORE: &str = r##"
  // ── A2UI v1.0 evaluation core ──────────────────────────────────────────
  // Pure logic behind the sidebar's A2UI renderer: JSON-Pointer access, the
  // basic-catalog function registry, ValueRef resolution and the
  // `formatString` interpolation grammar. Touches no DOM, so the tests at the
  // bottom of a2ui_js.rs can run it under node.

  // JSON-Pointer (RFC 6901)
  // Keys that would reach Object.prototype or a constructor: a path naming one
  // is treated as missing.
  const A2UI_UNSAFE_KEYS = ['__proto__', 'constructor', 'prototype'];
  function a2uiPtrParts(path) {
    return path.split('/').slice(1).map(p => p.replace(/~1/g, '/').replace(/~0/g, '~'));
  }
  function a2uiPtrUnsafe(parts) {
    return parts.some(p => A2UI_UNSAFE_KEYS.includes(p));
  }
  function a2uiPtrGet(model, path) {
    if (!path || path === '/') return model;
    const parts = a2uiPtrParts(path);
    if (a2uiPtrUnsafe(parts)) return undefined;
    let cur = model;
    for (const p of parts) {
      if (cur == null || typeof cur !== 'object') return undefined;
      cur = cur[p];
    }
    return cur;
  }
  function a2uiPtrSet(model, path, value) {
    if (!path || path === '/') return value;
    const parts = a2uiPtrParts(path);
    if (a2uiPtrUnsafe(parts)) return model;
    let cur = model;
    for (let i = 0; i < parts.length - 1; i++) {
      const k = parts[i];
      if (cur[k] == null || typeof cur[k] !== 'object') cur[k] = {};
      cur = cur[k];
    }
    cur[parts[parts.length - 1]] = value;
    return model;
  }
  // v1.0 `updateDataModel`: an explicit null value deletes the key at `path`.
  // An array slot becomes null instead of being removed, so the elements after
  // it keep their indexes.
  function a2uiPtrDelete(model, path) {
    if (!path || path === '/') return {};
    const parts = a2uiPtrParts(path);
    if (a2uiPtrUnsafe(parts)) return model;
    let cur = model;
    for (let i = 0; i < parts.length - 1; i++) {
      if (cur == null || typeof cur !== 'object') return model;
      cur = cur[parts[i]];
    }
    if (cur == null || typeof cur !== 'object') return model;
    const last = parts[parts.length - 1];
    if (Array.isArray(cur)) {
      const index = Number(last);
      if (Number.isInteger(index) && index >= 0 && index < cur.length) cur[index] = null;
    } else {
      delete cur[last];
    }
    return model;
  }

  // The v1.0 DynamicBoolean coercion table. A check `condition` resolves to a
  // boolean or to a ValidationResult ({valid, message, …}); both gate an action
  // the same way. Anything the table does not name (null, other objects and
  // arrays) is false.
  function a2uiTruthy(v) {
    if (typeof v === 'boolean') return v;
    if (typeof v === 'string') return v.toLowerCase() === 'true';
    if (typeof v === 'number') return v !== 0;
    if (v && typeof v === 'object' && !Array.isArray(v) && typeof v.valid === 'boolean') {
      return v.valid;
    }
    return false;
  }

  // Evaluation problems found while resolving values (unknown function, a
  // function that threw, `@index` outside a template, a rejected regex). Pushed
  // from anywhere with no DOM involved; the renderer drains the list after each
  // paint and reports each distinct problem once.
  const A2UI_MAX_PENDING_ERRORS = 50;
  const a2uiPendingErrors = [];
  // A check listens while it evaluates its condition, so it can show the first
  // error as the failure message even when that error was already pending.
  let a2uiErrorListener = null;
  function a2uiReportError(code, message) {
    if (a2uiErrorListener) a2uiErrorListener(message);
    if (a2uiPendingErrors.length >= A2UI_MAX_PENDING_ERRORS) return;
    if (a2uiPendingErrors.some(e => e.code === code && e.message === message)) return;
    a2uiPendingErrors.push({ code, message });
  }
  function a2uiDrainErrors() {
    return a2uiPendingErrors.splice(0);
  }

  // One CheckRule ({condition, message}). Null when it passes, else the
  // ValidationResult it failed with. Message precedence (protocol, "DynamicBoolean
  // and CheckRule Coercion"): a FunctionCall condition shows the rule's message
  // first, then the result's, then the function's own default message; an @path
  // condition shows the result's message first and the rule's as the fallback.
  // A plain `false` takes the rule's. A condition that throws or reports an error
  // fails with the rule's message, or the error's when the rule has none
  // (protocol, "Failure Propagation"). `severity` defaults to "error"; only
  // "error" blocks an action.
  const A2UI_SEVERITIES = ['error', 'warning', 'info'];
  const A2UI_CHECK_FALLBACK_MESSAGE = 'Validation failed';
  function a2uiCheckFailure(check, scope) {
    if (!check || typeof check !== 'object') return null;
    const condition = check.condition;
    let evaluationError;
    const outerListener = a2uiErrorListener;
    a2uiErrorListener = message => { if (evaluationError === undefined) evaluationError = message; };
    let result;
    try { result = a2uiResolveValue(condition, scope); } finally { a2uiErrorListener = outerListener; }
    if (a2uiTruthy(result)) return null;
    const ruleMessage = typeof check.message === 'string' ? check.message : undefined;
    if (evaluationError !== undefined) {
      return { message: ruleMessage !== undefined ? ruleMessage : evaluationError, severity: 'error' };
    }
    const isResult = !!result && typeof result === 'object' && !Array.isArray(result)
      && typeof result.valid === 'boolean';
    const isCall = !!condition && typeof condition === 'object' && typeof condition['@call'] === 'string';
    let ownMessage = isResult && result.message != null ? String(result.message) : undefined;
    if (ownMessage === undefined && isCall) ownMessage = a2uiDefaultMessage(condition, scope);
    const preferred = isCall ? [ruleMessage, ownMessage] : [ownMessage, ruleMessage];
    const message = preferred.find(m => m !== undefined);
    return {
      message: message !== undefined ? message : A2UI_CHECK_FALLBACK_MESSAGE,
      severity: isResult && A2UI_SEVERITIES.indexOf(result.severity) >= 0 ? result.severity : 'error',
    };
  }

  // `openUrl` is a side effect, and the v1.0 catalog requires genuine user
  // activation for it: resolving a ValueRef while painting a surface must
  // never open a tab. Only a click handler wraps itself in this.
  let a2uiActivated = false;
  function a2uiWithActivation(fn) {
    a2uiActivated = true;
    try { return fn(); } finally { a2uiActivated = false; }
  }

  const A2UI_MONTHS_LONG = ['January', 'February', 'March', 'April', 'May', 'June',
    'July', 'August', 'September', 'October', 'November', 'December'];
  const A2UI_MONTHS_SHORT = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun',
    'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  const A2UI_DAYS_LONG = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
  const A2UI_DAYS_SHORT = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
  const A2UI_DATE_TOKENS = /yyyy|yy|MMMM|MMM|MM|M|EEEE|EEE|EE|E|dd|d|HH|H|hh|h|mm|ss|a/g;

  // An ISO 8601 timestamp: year, month, day, optionally hh:mm[:ss[.fff]], and an
  // optional "Z" or ±hh[:]mm offset. It is read here rather than by `new Date(string)`
  // because that parser is not portable: JavaScriptCore reads "2026-01-15Z" as
  // an invalid date, and a date-only string would otherwise shift with the
  // viewer's time zone.
  const A2UI_TIMESTAMP = /^([+-]?\d{4,6})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?)?(Z|[+-]\d{2}:?\d{2})?$/;
  const A2UI_TIMESTAMP_OFFSET = /^([+-])(\d{2}):?(\d{2})$/;
  const A2UI_MS_PER_MINUTE = 60000;
  const A2UI_MINUTES_PER_HOUR = 60;
  const A2UI_MAX_OFFSET_HOURS = 23;
  const A2UI_MAX_OFFSET_MINUTES = 59;
  const A2UI_FRACTION_DIGITS = 3;

  // Parses a timestamp into {instant, shifted}: `shifted` carries the wall clock
  // as written in its UTC fields, `instant` is the moment it names (a value with
  // no offset is read as UTC). Null for text that is not a timestamp or whose
  // fields do not exist, such as 2026-02-30 or minute 60.
  function a2uiParseTimestamp(value) {
    const m = A2UI_TIMESTAMP.exec(value);
    if (!m) return null;
    const field = group => (m[group] === undefined ? 0 : Number(m[group]));
    const fraction = m[7] === undefined ? 0 : Number((m[7] + '00').slice(0, A2UI_FRACTION_DIGITS));
    let offsetMinutes = 0;
    if (m[8] !== undefined && m[8] !== 'Z') {
      const offset = A2UI_TIMESTAMP_OFFSET.exec(m[8]);
      if (Number(offset[2]) > A2UI_MAX_OFFSET_HOURS || Number(offset[3]) > A2UI_MAX_OFFSET_MINUTES) return null;
      offsetMinutes = (offset[1] === '-' ? -1 : 1) * (Number(offset[2]) * A2UI_MINUTES_PER_HOUR + Number(offset[3]));
    }
    const shifted = new Date(0);
    shifted.setUTCFullYear(Number(m[1]), field(2) - 1, field(3));
    shifted.setUTCHours(field(4), field(5), field(6), fraction);
    // Date rolls an impossible field over; a field that did not survive is invalid.
    const survived = shifted.getUTCFullYear() === Number(m[1]) && shifted.getUTCMonth() === field(2) - 1
      && shifted.getUTCDate() === field(3) && shifted.getUTCHours() === field(4)
      && shifted.getUTCMinutes() === field(5) && shifted.getUTCSeconds() === field(6);
    const instant = new Date(shifted.getTime() - offsetMinutes * A2UI_MS_PER_MINUTE);
    return survived && !isNaN(instant.getTime()) ? { instant, shifted } : null;
  }

  // Unicode TR35 subset used by the catalog's `formatDate`. The wall clock the
  // agent wrote is what renders, whatever the viewer's time zone; only the
  // "ISO" format reports the instant, in UTC.
  function a2uiFormatDate(value, format) {
    const raw = a2uiToStr(value);
    if (!raw) return '';
    const parsed = a2uiParseTimestamp(raw);
    if (!parsed) return '';
    const fmt = format == null || format === '' ? 'yyyy-MM-dd' : String(format);
    if (fmt === 'ISO') return parsed.instant.toISOString();
    const d = parsed.shifted;
    const year   = d.getUTCFullYear();
    const month  = d.getUTCMonth() + 1;
    const day    = d.getUTCDate();
    const dow    = d.getUTCDay();
    const hour   = d.getUTCHours();
    const minute = d.getUTCMinutes();
    const second = d.getUTCSeconds();
    const pad = n => (n < 10 ? '0' + n : String(n));
    return fmt.replace(A2UI_DATE_TOKENS, tok => {
      switch (tok) {
        case 'yyyy': return String(year);
        case 'yy':   return String(year).slice(-2);
        case 'MMMM': return A2UI_MONTHS_LONG[month - 1];
        case 'MMM':  return A2UI_MONTHS_SHORT[month - 1];
        case 'MM':   return pad(month);
        case 'M':    return String(month);
        case 'EEEE': return A2UI_DAYS_LONG[dow];
        case 'EEE': case 'EE': case 'E': return A2UI_DAYS_SHORT[dow];
        case 'dd':   return pad(day);
        case 'd':    return String(day);
        case 'HH':   return pad(hour);
        case 'H':    return String(hour);
        case 'hh':   return pad(hour % 12 || 12);
        case 'h':    return String(hour % 12 || 12);
        case 'mm':   return pad(minute);
        case 'ss':   return pad(second);
        case 'a':    return hour < 12 ? 'AM' : 'PM';
        default:     return tok;
      }
    });
  }

  // ── regex: the A2UI dialect and its static safety check ─────────────────────────────────
  // A portable subset of ECMAScript patterns in Unicode mode with no flags.
  // The pattern is parsed here, which rejects what the dialect forbids
  // (backreferences, lookbehind, nested lookahead, named groups, \p{}, \c, octal,
  // inline flags), then checked for catastrophic backtracking, and only then
  // handed to the engine. Anything rejected is an EXPRESSION_ERROR and the check
  // fails. The backtracking check follows the protocol's four rules; where the
  // protocol states a work budget (ambiguity across repeats, the cost over a
  // 4,096-code-point value) this models it as a few small estimates rather than
  // simulating the engine.
  const A2UI_REGEX_MAX_PATTERN = 256; // code points
  const A2UI_REGEX_MAX_VALUE = 4096;  // code points
  const A2UI_REGEX_CACHE_LIMIT = 200;
  const A2UI_MAX_CODE_POINT = 0x10FFFF;

  // Code-point sets are sorted, non-overlapping [lo, hi] pairs.
  function a2uiSetNormalize(ranges) {
    const sorted = ranges.slice().sort((a, b) => a[0] - b[0]);
    const out = [];
    for (const r of sorted) {
      const last = out[out.length - 1];
      if (last && r[0] <= last[1] + 1) last[1] = Math.max(last[1], r[1]);
      else out.push([r[0], r[1]]);
    }
    return out;
  }
  function a2uiSetComplement(set) {
    const out = [];
    let next = 0;
    for (const r of set) {
      if (r[0] > next) out.push([next, r[0] - 1]);
      next = r[1] + 1;
    }
    if (next <= A2UI_MAX_CODE_POINT) out.push([next, A2UI_MAX_CODE_POINT]);
    return out;
  }
  function a2uiSetsOverlap(a, b) {
    let i = 0, j = 0;
    while (i < a.length && j < b.length) {
      if (a[i][1] < b[j][0]) i++;
      else if (b[j][1] < a[i][0]) j++;
      else return true;
    }
    return false;
  }
  // \d, \w and \b are ASCII-only; \s is the ECMAScript WhiteSpace and
  // LineTerminator set; `.` is everything but the four line terminators.
  const A2UI_SET_DIGIT = [[48, 57]];
  const A2UI_SET_WORD = [[48, 57], [65, 90], [95, 95], [97, 122]];
  const A2UI_SET_SPACE = a2uiSetNormalize([[9, 13], [32, 32], [160, 160], [0x1680, 0x1680],
    [0x2000, 0x200A], [0x2028, 0x2029], [0x202F, 0x202F], [0x205F, 0x205F], [0x3000, 0x3000], [0xFEFF, 0xFEFF]]);
  const A2UI_SET_DOT = a2uiSetComplement([[10, 10], [13, 13], [0x2028, 0x2029]]);
  const A2UI_REGEX_SYNTAX_CHARS = '^$\\.*+?()[]{}|/';

  // Pattern -> tree. Alternations hold sequences, a sequence holds quantified
  // items {atom, min, max, lazy} (max is Infinity when unbounded), and an atom
  // is a char set, a group, a lookahead or a zero-width assertion (`start` is
  // set on "^"). A lookahead cannot hold another lookahead.
  function a2uiParseRegex(pattern) {
    const cps = Array.from(pattern);
    let i = 0;
    const fail = msg => { throw new Error(msg); };
    const isHex = c => c !== undefined && /^[0-9a-fA-F]$/.test(c);
    const isDigit = c => c !== undefined && /^[0-9]$/.test(c);
    const eat = c => (cps[i] === c ? (i++, true) : false);
    let insideLookahead = false;

    function hexValue(count) {
      let s = '';
      for (let k = 0; k < count; k++) {
        if (!isHex(cps[i])) fail('invalid hex escape');
        s += cps[i++];
      }
      return parseInt(s, 16);
    }
    function unicodeEscape() {
      if (eat('{')) {
        let s = '';
        while (isHex(cps[i])) s += cps[i++];
        if (!s || !eat('}')) fail('invalid \\u{...} escape');
        const v = parseInt(s, 16);
        if (v > A2UI_MAX_CODE_POINT) fail('code point out of range');
        return v;
      }
      const high = hexValue(4);
      // Two escapes that form a surrogate pair are one code point in Unicode mode.
      if (high >= 0xD800 && high <= 0xDBFF && cps[i] === '\\' && cps[i + 1] === 'u') {
        const save = i;
        i += 2;
        try {
          const low = hexValue(4);
          if (low >= 0xDC00 && low <= 0xDFFF) return (high - 0xD800) * 0x400 + (low - 0xDC00) + 0x10000;
        } catch (e) { /* not a pair: the high surrogate stands alone */ }
        i = save;
      }
      return high;
    }
    // After a backslash. Returns {cp}, {set} or {assert}.
    function escape(inClass) {
      const c = cps[i++];
      if (c === undefined) fail('the pattern ends with a backslash');
      switch (c) {
        case 'd': return { set: A2UI_SET_DIGIT };
        case 'D': return { set: a2uiSetComplement(A2UI_SET_DIGIT) };
        case 'w': return { set: A2UI_SET_WORD };
        case 'W': return { set: a2uiSetComplement(A2UI_SET_WORD) };
        case 's': return { set: A2UI_SET_SPACE };
        case 'S': return { set: a2uiSetComplement(A2UI_SET_SPACE) };
        case 't': return { cp: 9 };
        case 'n': return { cp: 10 };
        case 'v': return { cp: 11 };
        case 'f': return { cp: 12 };
        case 'r': return { cp: 13 };
        case 'b': return inClass ? { cp: 8 } : { assert: true };
        case 'B':
          if (inClass) fail('\\B is not valid in a class');
          return { assert: true };
        case '0':
          if (isDigit(cps[i])) fail('octal escapes are not allowed');
          return { cp: 0 };
        case 'x': return { cp: hexValue(2) };
        case 'u': return { cp: unicodeEscape() };
        case 'c': case 'k': case 'p': case 'P':
          fail('\\' + c + ' is not allowed');
      }
      if (isDigit(c)) fail('backreferences are not allowed');
      if (A2UI_REGEX_SYNTAX_CHARS.indexOf(c) >= 0 || (inClass && c === '-')) return { cp: c.codePointAt(0) };
      fail('unsupported escape \\' + c);
    }
    function charClass() {
      const negate = eat('^');
      const ranges = [];
      const classAtom = () => {
        const c = cps[i++];
        if (c === undefined) fail('unterminated character class');
        return c === '\\' ? escape(true) : { cp: c.codePointAt(0) };
      };
      while (cps[i] !== ']') {
        if (i >= cps.length) fail('unterminated character class');
        const low = classAtom();
        if (cps[i] === '-' && cps[i + 1] !== undefined && cps[i + 1] !== ']') {
          i++;
          const high = classAtom();
          if (low.set || high.set) fail('a class escape cannot bound a range');
          if (low.cp > high.cp) fail('class range out of order');
          ranges.push([low.cp, high.cp]);
        } else if (low.set) {
          for (const r of low.set) ranges.push(r);
        } else {
          ranges.push([low.cp, low.cp]);
        }
      }
      i++;
      const set = a2uiSetNormalize(ranges);
      return negate ? a2uiSetComplement(set) : set;
    }
    function groupBody() {
      const body = alternation();
      if (!eat(')')) fail('unclosed group');
      return body;
    }
    function atom() {
      const c = cps[i++];
      switch (c) {
        case '(':
          if (eat('?')) {
            if (eat(':')) return { t: 'group', body: groupBody() };
            if (eat('=') || eat('!')) {
              if (insideLookahead) fail('nested lookahead is not allowed');
              insideLookahead = true;
              const body = groupBody();
              insideLookahead = false;
              return { t: 'look', body };
            }
            if (cps[i] === '<') {
              fail(cps[i + 1] === '=' || cps[i + 1] === '!'
                ? 'lookbehind is not allowed' : 'named groups are not allowed');
            }
            fail('inline flags are not allowed');
          }
          return { t: 'group', body: groupBody() };
        case '[': return { t: 'char', set: charClass() };
        case '.': return { t: 'char', set: A2UI_SET_DOT };
        case '^': return { t: 'assert', start: true };
        case '$': return { t: 'assert' };
        case '\\': {
          const e = escape(false);
          if (e.assert) return { t: 'assert' };
          return { t: 'char', set: e.set || [[e.cp, e.cp]] };
        }
        case '*': case '+': case '?': fail('nothing to repeat');
        case '{': case '}': case ']': fail('unexpected ' + c);
      }
      return { t: 'char', set: [[c.codePointAt(0), c.codePointAt(0)]] };
    }
    function count() {
      let s = '';
      while (isDigit(cps[i])) s += cps[i++];
      if (!s) fail('invalid quantifier');
      return parseInt(s, 10);
    }
    function item() {
      const a = atom();
      let min = 1, max = 1, quantified = true;
      if (eat('*')) { min = 0; max = Infinity; }
      else if (eat('+')) { max = Infinity; }
      else if (eat('?')) { min = 0; }
      else if (eat('{')) {
        min = max = count();
        if (eat(',')) max = cps[i] === '}' ? Infinity : count();
        if (!eat('}')) fail('invalid quantifier');
        if (max < min) fail('quantifier bounds out of order');
      } else {
        quantified = false;
      }
      let lazy = false;
      if (quantified) {
        if (a.t === 'assert' || a.t === 'look') fail('nothing to repeat');
        lazy = eat('?');
      }
      return { atom: a, min, max, lazy };
    }
    function sequence() {
      const items = [];
      while (i < cps.length && cps[i] !== '|' && cps[i] !== ')') items.push(item());
      return { t: 'seq', items };
    }
    function alternation() {
      const branches = [sequence()];
      while (eat('|')) branches.push(sequence());
      return { t: 'alt', branches };
    }

    if (cps.length > A2UI_REGEX_MAX_PATTERN) fail('the pattern is longer than 256 code points');
    const tree = alternation();
    if (i < cps.length) fail('unmatched )');
    return tree;
  }

  function a2uiRxItemNullable(it) { return it.min === 0 || a2uiRxNullable(it.atom); }
  function a2uiRxNullable(n) {
    switch (n.t) {
      case 'assert': case 'look': return true;
      case 'group': return a2uiRxNullable(n.body);
      case 'alt': return n.branches.some(a2uiRxNullable);
      case 'seq': return n.items.every(a2uiRxItemNullable);
    }
    return false;
  }
  // The code points a non-empty match of `n` can begin with.
  function a2uiRxFirst(n) {
    switch (n.t) {
      case 'char': return n.set;
      case 'group': return a2uiRxFirst(n.body);
      case 'alt': return a2uiSetNormalize([].concat(...n.branches.map(a2uiRxFirst)));
      case 'seq': {
        let out = [];
        for (const it of n.items) {
          if (it.max > 0) out = out.concat(a2uiRxFirst(it.atom));
          if (!a2uiRxItemNullable(it)) break;
        }
        return a2uiSetNormalize(out);
      }
    }
    return [];
  }
  function a2uiRxHasUnbounded(n) {
    switch (n.t) {
      case 'group': case 'look': return a2uiRxHasUnbounded(n.body);
      case 'alt': return n.branches.some(a2uiRxHasUnbounded);
      case 'seq': return n.items.some(it => it.max === Infinity || a2uiRxHasUnbounded(it.atom));
    }
    return false;
  }
  // The one item a group holds, if it holds exactly one: the group then counts
  // as that item.
  function a2uiRxSoleItem(atom) {
    if (atom.t !== 'group') return null;
    const branches = atom.body.branches;
    return branches.length === 1 && branches[0].items.length === 1 ? branches[0].items[0] : null;
  }
  // A bounded repeat this much wider than 1 backtracks like an unbounded one
  // when it faces an unbounded repeat.
  const A2UI_REGEX_WIDE_SPAN = 64;
  const A2UI_REGEX_CHOICE_BUDGET = 4096;      // bounded backtracking choices a pattern may add up to
  const A2UI_REGEX_MAX_ZERO_WIDTH_REPEAT = 16;
  const A2UI_REGEX_MAX_WORK_DEGREE = 3;       // worst-case work above ~4 x (4,096 code points)^2
  function a2uiRxWide(item) {
    return item.max !== Infinity && item.max - item.min > A2UI_REGEX_WIDE_SPAN;
  }
  // A repeated plain character set (through any single-item groups), or null.
  function a2uiRxSetItem(item) {
    let it = item;
    let unbounded = it.max === Infinity;
    let wide = a2uiRxWide(it);
    for (let sole = a2uiRxSoleItem(it.atom); sole; sole = a2uiRxSoleItem(it.atom)) {
      it = sole;
      unbounded = unbounded || it.max === Infinity;
      wide = wide || a2uiRxWide(it);
    }
    return it.atom.t === 'char' ? { set: it.atom.set, unbounded, wide } : null;
  }
  // Every code point `n` can consume.
  function a2uiRxChars(n) {
    switch (n.t) {
      case 'char': return n.set;
      case 'group': case 'look': return a2uiRxChars(n.body);
      case 'alt': return a2uiSetNormalize([].concat(...n.branches.map(a2uiRxChars)));
      case 'seq': return a2uiSetNormalize([].concat(...n.items.map(it => a2uiRxChars(it.atom))));
    }
    return [];
  }
  // What can come right after items[index]: what the following items start
  // with, through nullable ones, plus the content of a lookahead among them.
  function a2uiRxFollow(items, index) {
    let out = [];
    for (let j = index + 1; j < items.length; j++) {
      const atom = items[j].atom;
      out = out.concat(atom.t === 'look' ? a2uiRxChars(atom.body) : a2uiRxFirst(atom));
      if (!a2uiRxItemNullable(items[j])) break;
    }
    return a2uiSetNormalize(out);
  }
  function a2uiRxBranchesOverlap(branches) {
    const firsts = branches.map(a2uiRxFirst);
    for (let a = 0; a < firsts.length; a++) {
      for (let b = a + 1; b < firsts.length; b++) {
        if (a2uiSetsOverlap(firsts[a], firsts[b])) return true;
      }
    }
    return false;
  }

  function a2uiSatMul(a, b) { return Math.min(a * b, A2UI_REGEX_CHOICE_BUDGET + 1); }
  function a2uiSatPow(base, exp) {
    if (base <= 1) return base;
    let out = 1;
    for (let k = 0; k < exp && out <= A2UI_REGEX_CHOICE_BUDGET; k++) out = a2uiSatMul(out, base);
    return out;
  }
  // How many ways a repeated alternation can split the same text: the branch
  // count of every alternation whose branches can start alike, multiplied by
  // the bounds of the repeats around it. Capped just above the choice budget.
  function a2uiRxBranchFactor(n) {
    switch (n.t) {
      case 'group': return a2uiRxBranchFactor(n.body);
      case 'alt': {
        const factors = n.branches.map(a2uiRxBranchFactor);
        return a2uiRxBranchesOverlap(n.branches)
          ? Math.min(factors.reduce((sum, f) => sum + f, 0), A2UI_REGEX_CHOICE_BUDGET + 1)
          : Math.max(...factors);
      }
      case 'seq': return n.items.reduce((acc, it) => a2uiSatMul(acc, a2uiSatPow(a2uiRxBranchFactor(it.atom), it.max)), 1);
    }
    return 1;
  }
  // How many ways one pass of a repeated body can end earlier or later inside
  // a run of characters that `again` (the next pass) can also start with: each
  // variable-count repeat over such characters offers its span of lengths.
  function a2uiRxSplitFactor(n, again) {
    switch (n.t) {
      case 'group': return a2uiRxSplitFactor(n.body, again);
      case 'alt': return Math.max(...n.branches.map(b => a2uiRxSplitFactor(b, again)));
      case 'seq': return n.items.reduce((acc, it) => {
        let ways = a2uiSatPow(a2uiRxSplitFactor(it.atom, again), it.max);
        if (it.min < it.max && a2uiSetsOverlap(a2uiRxChars(it.atom), again)) {
          ways = a2uiSatMul(ways, it.max - it.min + 1);
        }
        return a2uiSatMul(acc, ways);
      }, 1);
    }
    return 1;
  }

  // Rules 2 and 3 for one quantified item of a sequence; the first one broken,
  // as text, or null.
  function a2uiRxRepeatUnsafe(it, items, index) {
    if (it.max > 1 && a2uiRxHasUnbounded(it.atom)) {
      return 'a repeat above 1 contains an unbounded repeat';
    }
    const repeatedGroup = it.max > 1 && it.atom.t === 'group';
    if (repeatedGroup) {
      const body = it.atom.body;
      const start = a2uiRxFirst(body);
      if (start.length > 0 && a2uiRxNullable(body)) {
        return 'a repeat above 1 contains an item that can match nothing and also consume';
      }
      if (start.length === 0 && it.max > A2UI_REGEX_MAX_ZERO_WIDTH_REPEAT) {
        return 'a zero-width item is repeated more than ' + A2UI_REGEX_MAX_ZERO_WIDTH_REPEAT + ' times';
      }
      if (a2uiSatPow(a2uiRxSplitFactor(body, start), it.max) > A2UI_REGEX_CHOICE_BUDGET) {
        return 'a repeat above 1 can split the same text in too many ways';
      }
    }
    if (it.max === Infinity) {
      let target = it.atom;
      for (let sole = a2uiRxSoleItem(target); sole && sole.min === 1 && sole.max === 1; sole = a2uiRxSoleItem(target)) {
        target = sole.atom;
      }
      if (target.t === 'group' && target.body.branches.length > 1 && a2uiRxBranchesOverlap(target.body.branches)) {
        return 'an unbounded repeat of an alternation whose branches start alike';
      }
    } else if (repeatedGroup) {
      const factor = a2uiRxBranchFactor(it.atom);
      if (factor > 1) {
        let choices = a2uiSatPow(factor, it.max);
        if (it.min < it.max && a2uiSetsOverlap(a2uiRxChars(it.atom), a2uiRxFollow(items, index))) {
          choices = a2uiSatMul(choices, it.max - it.min + 1);
        }
        if (choices > A2UI_REGEX_CHOICE_BUDGET) {
          return 'a bounded repeat of an alternation whose branches start alike tries too many ways';
        }
      }
    }
    return null;
  }

  // The first safety rule the tree breaks, as text, or null when it is safe.
  // (The length rule is applied by the parser; a2uiRxUnsafePattern adds the
  // whole-pattern work estimate.)
  function a2uiRxUnsafe(n) {
    switch (n.t) {
      case 'group': case 'look': return a2uiRxUnsafe(n.body);
      case 'alt':
        for (const branch of n.branches) {
          const reason = a2uiRxUnsafe(branch);
          if (reason) return reason;
        }
        return null;
      case 'seq': {
        for (let index = 0; index < n.items.length; index++) {
          const it = n.items[index];
          const reason = a2uiRxRepeatUnsafe(it, n.items, index) || a2uiRxUnsafe(it.atom);
          if (reason) return reason;
        }
        // Rule 4: an unbounded repeat facing an unbounded one, or a wide bounded
        // one, over shared characters, with only items that can match nothing
        // between them.
        const sets = n.items.map(a2uiRxSetItem);
        for (let a = 0; a < sets.length; a++) {
          if (!sets[a] || !(sets[a].unbounded || sets[a].wide)) continue;
          for (let b = a + 1; b < sets.length; b++) {
            const faces = sets[b] && (sets[a].unbounded ? sets[b].unbounded || sets[b].wide : sets[b].unbounded);
            if (faces && a2uiSetsOverlap(sets[a].set, sets[b].set)) {
              return 'two adjacent repeats, one unbounded, match the same characters';
            }
            if (!a2uiRxItemNullable(n.items[b])) break;
          }
        }
        return null;
      }
    }
    return null;
  }

  // Items of a sequence with each plain single-branch group spliced in.
  function a2uiRxFlatten(seq) {
    return seq.items.flatMap(it => {
      const branches = it.atom.t === 'group' ? it.atom.body.branches : null;
      return it.min === 1 && it.max === 1 && branches && branches.length === 1 ? a2uiRxFlatten(branches[0]) : [it];
    });
  }
  // Worst-case backtracking as a power of the value length, for one position
  // of the match: each unbounded repeat that can hand characters back to what
  // follows it multiplies the work by the length; repeats that cannot cost one
  // pass. Lookaheads are atomic, so they add no more than the largest.
  function a2uiRxWorkDegree(n) {
    switch (n.t) {
      case 'group': case 'look': return a2uiRxWorkDegree(n.body);
      case 'alt': return Math.max(...n.branches.map(a2uiRxWorkDegree));
      case 'seq': {
        const items = a2uiRxFlatten(n);
        let handBack = 0;
        let loops = 0;
        let inner = 0;
        items.forEach((it, index) => {
          if (it.max === Infinity) {
            loops = 1;
            if (a2uiSetsOverlap(a2uiRxChars(it.atom), a2uiRxFollow(items, index))) handBack++;
          }
          inner = Math.max(inner, a2uiRxWorkDegree(it.atom));
        });
        return Math.max(handBack, loops, inner);
      }
    }
    return 0;
  }
  // Rule 4's work estimate: one more power of the value length when the match
  // can start at any position. Only a pattern whose every branch begins with
  // "^" is anchored.
  function a2uiRxUnsafePattern(tree) {
    const reason = a2uiRxUnsafe(tree);
    if (reason) return reason;
    const anchored = tree.branches.every(b => b.items.length > 0 && b.items[0].atom.start === true);
    const degree = (anchored ? 0 : 1) + a2uiRxWorkDegree(tree);
    return degree >= A2UI_REGEX_MAX_WORK_DEGREE ? 'backtracking can take too long on a long value' : null;
  }

  // Parse + check + compile once per pattern; the verdict is cached because a
  // bound regex is re-evaluated on every keystroke.
  const a2uiRegexCache = new Map();
  function a2uiCompileRegex(pattern) {
    let entry = a2uiRegexCache.get(pattern);
    if (entry) return entry;
    try {
      const reason = a2uiRxUnsafePattern(a2uiParseRegex(pattern));
      if (reason) throw new Error('unsafe pattern (' + reason + ')');
      entry = { re: new RegExp(pattern, 'u') };
    } catch (e) {
      entry = { error: String(e && e.message ? e.message : e) };
    }
    if (a2uiRegexCache.size >= A2UI_REGEX_CACHE_LIMIT) a2uiRegexCache.clear();
    a2uiRegexCache.set(pattern, entry);
    return entry;
  }

  // A value longer than 4,096 code points never matches and is not an error.
  function a2uiRegexValueTooLong(text) {
    return text.length > A2UI_REGEX_MAX_VALUE && Array.from(text).length > A2UI_REGEX_MAX_VALUE;
  }

  // What `length` measures: the characters of a string (as the reference counts
  // them, in UTF-16 units) or the elements of an array. Anything else has none.
  function a2uiLengthOf(value) {
    return typeof value === 'string' || Array.isArray(value) ? value.length : 0;
  }

  // Source of a decimal number literal, shared by numeric strings and the
  // `formatString` grammar: optional sign, digits with an optional point or a
  // leading point, optional exponent. No hex, no underscores, no Infinity or NaN.
  const A2UI_DECIMAL_SOURCE = '[+-]?(?:[0-9]+\\.?[0-9]*|\\.[0-9]+)(?:[eE][+-]?[0-9]+)?';
  const A2UI_DECIMAL_STRING = new RegExp('^' + A2UI_DECIMAL_SOURCE + '$');

  // `decimals` is a number: a string or boolean is a type error, not a value to
  // coerce. Reports and returns false for one.
  function a2uiDecimalsValid(name, decimals) {
    if (decimals == null || typeof decimals === 'number') return true;
    a2uiReportError('EXPRESSION_ERROR', name + ' needs a number for decimals.');
    return false;
  }

  // The reference parseNumericValue: a number as is, a boolean as 1 or 0, a
  // decimal string (surrounding whitespace allowed) as its value, and anything
  // else, including a blank string or null, as NaN rather than 0.
  function a2uiParseNumeric(value) {
    if (typeof value === 'number') return value;
    if (typeof value === 'boolean') return value ? 1 : 0;
    if (typeof value === 'string') {
      const trimmed = value.trim();
      return A2UI_DECIMAL_STRING.test(trimmed) ? Number(trimmed) : NaN;
    }
    return NaN;
  }

  // `and` / `or` take at least two values (catalog `minItems`). Reports and
  // returns null when they do not.
  const A2UI_MIN_LOGICAL_VALUES = 2;
  function a2uiLogicalValues(name, values) {
    if (Array.isArray(values) && values.length >= A2UI_MIN_LOGICAL_VALUES) return values;
    a2uiReportError('EXPRESSION_ERROR', name + ' requires at least ' + A2UI_MIN_LOGICAL_VALUES + ' values.');
    return null;
  }

  // Arguments catalog.json marks `required`, per function. A call that leaves
  // one out is an EXPRESSION_ERROR; one that passes null or an unset binding
  // still supplied it.
  const A2UI_FN_REQUIRED_ARGS = {
    required: ['value'], regex: ['value', 'pattern'], length: ['value'], numeric: ['value'], email: ['value'],
    formatString: ['value'], formatNumber: ['value'], formatCurrency: ['value', 'currency'],
    formatDate: ['value', 'format'], pluralize: ['value', 'other'], openUrl: ['url'],
    and: ['values'], or: ['values'], not: ['value'],
  };

  // The message the reference gives a failed validation function, for a check
  // whose rule has none. Each receives the resolved arguments of the call.
  const A2UI_DEFAULT_MESSAGES = {
    required: () => 'This field is required.',
    email: () => 'Please enter a valid email address (e.g. user@example.com).',
    regex: ({ value }) => (a2uiRegexValueTooLong(a2uiToStr(value))
      ? 'Value exceeds the maximum length for pattern matching.'
      : 'Value does not match required pattern.'),
    length: ({ value, min, max }) => (min != null && a2uiLengthOf(value) < Number(min)
      ? 'Minimum length is ' + min + '.'
      : 'Maximum length is ' + max + '.'),
    numeric: ({ value, min, max }) => {
      const n = a2uiParseNumeric(value);
      if (!isFinite(n)) return 'Value must be a valid number.';
      return min != null && n < Number(min) ? 'Minimum value is ' + min + '.' : 'Maximum value is ' + max + '.';
    },
  };
  // The default message of a FunctionCall condition, or undefined when its
  // function has none (the logic and formatting functions).
  function a2uiDefaultMessage(call, scope) {
    const name = call['@call'];
    if (!Object.prototype.hasOwnProperty.call(A2UI_DEFAULT_MESSAGES, name)) return undefined;
    const args = {};
    const rawArgs = call.args || {};
    for (const k in rawArgs) args[k] = a2uiResolveValue(rawArgs[k], scope);
    return A2UI_DEFAULT_MESSAGES[name](args);
  }

  // Every function the A2UI v1.0 basic catalog defines. Each takes the
  // resolved `args` object plus the surrounding data scope.
  const A2UI_FN = {
    // ── Validation. The catalog types these `validationResult`; the
    // reference renderer returns a plain boolean and a2uiTruthy takes either.
    required: ({ value }) =>
      value != null && value !== '' && !(Array.isArray(value) && value.length === 0),
    email: ({ value }) => /^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$/.test(a2uiToStr(value)),
    regex: ({ value, pattern }) => {
      const compiled = a2uiCompileRegex(a2uiToStr(pattern));
      if (compiled.error) {
        a2uiReportError('EXPRESSION_ERROR', 'regex pattern rejected: ' + compiled.error);
        return false;
      }
      const text = a2uiToStr(value);
      if (a2uiRegexValueTooLong(text)) return false;
      return compiled.re.test(text);
    },
    length: ({ value, min, max }) => {
      const len = a2uiLengthOf(value);
      return (min == null || len >= Number(min)) && (max == null || len <= Number(max));
    },
    // The value must parse as a decimal number (see a2uiParseNumeric) even when
    // no bound is given: blank, null and unparseable values are invalid.
    numeric: ({ value, min, max }) => {
      const n = a2uiParseNumeric(value);
      if (!isFinite(n)) return false;
      return (min == null || n >= Number(min)) && (max == null || n <= Number(max));
    },

    // ── Logic
    and: ({ values }) => {
      const operands = a2uiLogicalValues('and', values);
      return operands ? operands.every(a2uiTruthy) : undefined;
    },
    or: ({ values }) => {
      const operands = a2uiLogicalValues('or', values);
      return operands ? operands.some(a2uiTruthy) : undefined;
    },
    not: ({ value }) => !a2uiTruthy(value),

    // ── Formatting
    formatString: ({ value }, scope) => a2uiInterpolate(a2uiToStr(value), scope),
    formatDate: ({ value, format }) => a2uiFormatDate(value, format),
    formatNumber: ({ value, decimals, grouping }) => {
      if (!a2uiDecimalsValid('formatNumber', decimals)) return undefined;
      const n = a2uiParseNumeric(value);
      if (!isFinite(n)) return '';
      const opts = { useGrouping: grouping == null ? true : a2uiTruthy(grouping) };
      if (decimals != null) {
        opts.minimumFractionDigits = Number(decimals);
        opts.maximumFractionDigits = Number(decimals);
      }
      try { return new Intl.NumberFormat(undefined, opts).format(n); }
      catch (e) { return decimals != null ? n.toFixed(Number(decimals)) : String(n); }
    },
    formatCurrency: ({ value, currency, decimals, grouping }) => {
      if (!a2uiDecimalsValid('formatCurrency', decimals)) return undefined;
      const n = a2uiParseNumeric(value);
      if (!isFinite(n)) return '';
      const code = currency == null || currency === '' ? 'USD' : String(currency).toUpperCase();
      const digits = decimals == null ? 2 : Number(decimals);
      try {
        return new Intl.NumberFormat(undefined, {
          style: 'currency',
          currency: code,
          useGrouping: grouping == null ? true : a2uiTruthy(grouping),
          minimumFractionDigits: digits,
          maximumFractionDigits: digits,
        }).format(n);
      } catch (e) { return code + ' ' + n.toFixed(digits); }
    },
    pluralize: (args) => {
      const n = a2uiParseNumeric(args.value);
      if (!isFinite(n)) return a2uiToStr(args.other);
      // Exact 0/1/2 win over the CLDR category so "no items"/"a pair" read
      // naturally in locales that lump them into `other`.
      let cat = null;
      if (n === 0 && args.zero != null) cat = 'zero';
      else if (n === 1 && args.one != null) cat = 'one';
      else if (n === 2 && args.two != null) cat = 'two';
      if (cat == null) {
        try { cat = new Intl.PluralRules(undefined).select(n); }
        catch (e) { cat = 'other'; }
      }
      const picked = args[cat] != null ? args[cat] : args.other;
      return a2uiToStr(picked);
    },

    // ── Side effects. openUrl routes through Rust so the URL opens as a real
    // browser tab instead of a popup from the sidebar webview.
    openUrl: ({ url }) => {
      if (!a2uiActivated) {
        a2uiReportError('EXPRESSION_ERROR', 'openUrl needs a user click and cannot run from a property or a check.');
        return undefined;
      }
      const u = a2uiToStr(url);
      // Navigation context of the URL security policy: nothing is opened unless
      // the URL passes as written, and the report carries only the redacted URL.
      if (!a2uiNavigationUrlAllowed(u)) {
        a2uiReportError('URL_BLOCKED', 'URL_BLOCKED: ' + a2uiRedactUrl(u));
        return undefined;
      }
      window.ipc.postMessage(JSON.stringify({ type: 'a2ui_open_url', url: u }));
      return undefined;
    },

    // ── System function (available in every catalog).
    '@index': ({ offset }, scope) => {
      if (!scope || scope.index == null) {
        a2uiReportError('EXPRESSION_ERROR', '@index() was used outside a list template.');
        return undefined;
      }
      return Number(scope.index) + (offset == null ? 0 : Number(offset));
    },
  };

  // ── formatString interpolation ─────────────────────────────────────────
  // Grammar: literal text with `${expression}` holes, where an expression is
  // a data path (`/absolute` or `relative`), a function call
  // (`fn(name: value, …)`) or a literal. `\${` is an escaped marker. Parsing
  // yields ordinary ValueRef nodes, so resolution reuses a2uiResolveValue.
  const A2UI_MAX_EXPR_DEPTH = 10;

  // Tokens are matched with sticky regexes in Unicode mode, so a non-ASCII
  // letter or an astral code point is one character, not two halves.
  // Names (functions and arguments) are XID_Start or "_" then XID_Continue; a
  // path segment adds "/", "." and "-" and, for `@index`, "@".
  const A2UI_NUMBER_START = /[+-]?(?:[0-9]|\.[0-9])/y;
  const A2UI_NUMBER_LITERAL = new RegExp(A2UI_DECIMAL_SOURCE, 'y');
  const A2UI_PATH_TOKEN = /[\p{XID_Continue}\/.@-]*/uy;
  const A2UI_NAME = /[\p{XID_Start}_]\p{XID_Continue}*/uy;
  const A2UI_NAME_CHAR = /\p{XID_Continue}/uy;
  const A2UI_FUNCTION_NAME = /^@?[\p{XID_Start}_]\p{XID_Continue}*$/u;

  // Index of the `}` closing a `${` that opened at `from`. Quoted spans are
  // skipped so a brace inside a string literal doesn't unbalance the scan.
  function a2uiCloseBrace(input, from) {
    let depth = 1;
    let i = from;
    while (i < input.length && depth > 0) {
      const c = input.charAt(i++);
      if (c === '{') depth++;
      else if (c === '}') depth--;
      else if (c === "'" || c === '"') {
        while (i < input.length) {
          const d = input.charAt(i++);
          if (d === '\\') i++;
          else if (d === c) break;
        }
      }
    }
    if (depth > 0) throw new Error('unclosed interpolation');
    return i - 1;
  }

  function a2uiParseTemplate(input, depth) {
    if (!input || input.indexOf('${') < 0) return input ? [input] : [];
    if (depth > A2UI_MAX_EXPR_DEPTH) throw new Error('expression too deep');
    const parts = [];
    let i = 0;
    while (i < input.length) {
      if (input.charAt(i) === '\\' && input.substr(i + 1, 2) === '${') {
        parts.push('${');
        i += 3;
        continue;
      }
      if (input.substr(i, 2) === '${') {
        const end = a2uiCloseBrace(input, i + 2);
        parts.push(a2uiParseExpr(input.slice(i + 2, end), depth + 1));
        i = end + 1;
        continue;
      }
      let j = i;
      while (j < input.length
        && input.substr(j, 2) !== '${'
        && !(input.charAt(j) === '\\' && input.substr(j + 1, 2) === '${')) j++;
      parts.push(input.slice(i, j));
      i = j;
    }
    return parts.filter(p => p !== '' && p != null);
  }

  function a2uiSkipWs(st) {
    while (st.i < st.s.length && /\s/.test(st.s.charAt(st.i))) st.i++;
  }
  function a2uiParseExpr(expr, depth) {
    const s = String(expr == null ? '' : expr).trim();
    if (s === '') return '';
    if (depth > A2UI_MAX_EXPR_DEPTH) throw new Error('expression too deep');
    const st = { s, i: 0 };
    const node = a2uiParseExprAt(st, depth);
    a2uiSkipWs(st);
    if (st.i < st.s.length) throw new Error('Unexpected characters in expression');
    return node;
  }
  function a2uiParseExprAt(st, depth) {
    a2uiSkipWs(st);
    if (st.i >= st.s.length) return '';
    if (st.s.substr(st.i, 2) === '${') {
      const end = a2uiCloseBrace(st.s, st.i + 2);
      const inner = st.s.slice(st.i + 2, end);
      st.i = end + 1;
      return a2uiParseExpr(inner, depth + 1);
    }
    const c = st.s.charAt(st.i);
    if (c === "'" || c === '"') return a2uiParseStrLit(st);
    if (a2uiMatchAt(st, A2UI_NUMBER_START) !== null) return a2uiParseNumLit(st);
    if (a2uiKeyword(st, 'true')) return true;
    if (a2uiKeyword(st, 'false')) return false;
    if (a2uiKeyword(st, 'null')) return '';
    const token = a2uiMatchAt(st, A2UI_PATH_TOKEN);
    st.i += token.length;
    a2uiSkipWs(st);
    if (st.s.charAt(st.i) === '(') {
      if (!A2UI_FUNCTION_NAME.test(token)) throw new Error('Invalid function name "' + token + '"');
      return a2uiParseCall(st, token, depth);
    }
    return token ? { '@path': token } : '';
  }
  // The text a sticky `re` matches at the cursor, or null; does not advance.
  function a2uiMatchAt(st, re) {
    re.lastIndex = st.i;
    const match = re.exec(st.s);
    return match ? match[0] : null;
  }
  // A keyword is not one when more name characters follow: `trueish` is a path.
  function a2uiKeyword(st, kw) {
    if (st.s.substr(st.i, kw.length) !== kw) return false;
    if (a2uiMatchAt({ s: st.s, i: st.i + kw.length }, A2UI_NAME_CHAR) !== null) return false;
    st.i += kw.length;
    return true;
  }
  function a2uiParseStrLit(st) {
    const q = st.s.charAt(st.i++);
    let out = '';
    while (st.i < st.s.length) {
      const c = st.s.charAt(st.i++);
      if (c === '\\') {
        const n = st.s.charAt(st.i++);
        out += n === 'n' ? '\n' : n === 't' ? '\t' : n === 'r' ? '\r' : n;
      } else if (c === q) {
        break;
      } else {
        out += c;
      }
    }
    return out;
  }
  function a2uiParseNumLit(st) {
    const text = a2uiMatchAt(st, A2UI_NUMBER_LITERAL);
    st.i += text.length;
    // A second point or an exponent with no digits belongs to a malformed
    // literal, not to a token that follows it.
    if (/[.eE]/.test(st.s.charAt(st.i))) throw new Error('Invalid number literal');
    const n = Number(text);
    if (!isFinite(n)) throw new Error('Number literal out of range');
    return n;
  }
  function a2uiParseCall(st, name, depth) {
    st.i++; // consume "("
    const args = {};
    a2uiSkipWs(st);
    while (st.i < st.s.length && st.s.charAt(st.i) !== ')') {
      const argName = a2uiMatchAt(st, A2UI_NAME) || '';
      st.i += argName.length;
      a2uiSkipWs(st);
      if (st.s.charAt(st.i) !== ':') throw new Error('Expected ":" after argument name');
      if (argName === '') throw new Error('Expected an argument name before ":"');
      st.i++;
      args[argName] = a2uiParseExprAt(st, depth + 1);
      a2uiSkipWs(st);
      if (st.s.charAt(st.i) === ',') { st.i++; a2uiSkipWs(st); }
    }
    if (st.s.charAt(st.i) !== ')') throw new Error('unclosed call to "' + name + '"');
    st.i++;
    return { '@call': name, args };
  }
  // A template the parser rejects renders as its own literal text — a broken
  // expression should look wrong, not blank out the surrounding sentence — and
  // is reported as an EXPRESSION_ERROR.
  function a2uiInterpolate(src, scope) {
    const raw = String(src == null ? '' : src);
    let parts;
    try {
      parts = a2uiParseTemplate(raw, 0);
    } catch (e) {
      a2uiReportError('EXPRESSION_ERROR', 'formatString: ' + String(e && e.message ? e.message : e));
      return raw;
    }
    return parts.map(p => {
      const v = (p && typeof p === 'object') ? a2uiResolveValue(p, scope) : p;
      return v == null ? '' : a2uiToStr(v);
    }).join('');
  }

  // A leading "@" in an object key is reserved; "@@x" is the literal key "@x".
  const A2UI_RESERVED_KEY = /^@([^@]|$)/;
  function a2uiUnescapeKeys(v) {
    if (Array.isArray(v)) return v.map(a2uiUnescapeKeys);
    if (v == null || typeof v !== 'object') return v;
    const out = {};
    for (const k in v) out[k.indexOf('@@') === 0 ? k.slice(1) : k] = a2uiUnescapeKeys(v[k]);
    return out;
  }
  function a2uiResolveValue(v, scope) {
    if (v == null) return v;
    if (typeof v !== 'object') return v;
    if (Array.isArray(v)) return v.map(x => a2uiResolveValue(x, scope));
    if (typeof v['@path'] === 'string') {
      const p = v['@path'];
      // List scopes carry an absolute path as well as the initially resolved
      // item. Re-read through that path so replacing a scalar item does not
      // leave derived outputs observing the stale pre-edit value.
      const hasModelPath = scope && typeof scope.modelPath === 'string';
      const local = hasModelPath ? a2uiPtrGet(scope.root, scope.modelPath)
        : scope && scope.local;
      const hasLocal = hasModelPath || (scope && scope.local != null);
      // A path starting with "/" is absolute and `/` is always the data-model
      // root, in every scope. The spec has no way to bind a scalar list item
      // (a string in a string[]), so the empty relative path stays as that one
      // octoweb extension: it names the current item.
      if (p.charAt(0) === '/') return a2uiPtrGet(scope.root, p);
      if (!hasLocal) return undefined;
      if (p === '') return local;
      return a2uiPtrGet(local, '/' + p);
    }
    if (typeof v['@call'] === 'string') {
      const name = v['@call'];
      if (!Object.prototype.hasOwnProperty.call(A2UI_FN, name)) {
        a2uiReportError('EXPRESSION_ERROR', 'Unknown function "' + name + '".');
        return undefined;
      }
      const rawArgs = v.args || {};
      const missing = (A2UI_FN_REQUIRED_ARGS[name] || [])
        .find(k => !Object.prototype.hasOwnProperty.call(rawArgs, k));
      if (missing !== undefined) {
        a2uiReportError('EXPRESSION_ERROR', 'Function "' + name + '" is missing its required argument "' + missing + '".');
        return undefined;
      }
      const args = {};
      for (const k in rawArgs) args[k] = a2uiResolveValue(rawArgs[k], scope);
      try {
        return A2UI_FN[name](args, scope || {});
      } catch (e) {
        // A function that ran from an action failed to execute; one that was
        // resolving a property or a check failed to evaluate.
        a2uiReportError(a2uiActivated ? 'EXECUTION_ERROR' : 'EXPRESSION_ERROR',
          'Function "' + name + '" failed: ' + String(e && e.message ? e.message : e));
        return undefined;
      }
    }
    for (const k in v) if (A2UI_RESERVED_KEY.test(k)) return undefined;
    return a2uiUnescapeKeys(v);
  }

  function a2uiPathOf(v, scope) {
    if (!v || typeof v !== 'object' || typeof v['@path'] !== 'string') return null;
    const path = v['@path'];
    // A list row carries the absolute JSON-Pointer path of its local model.
    // Mirror a2uiResolveValue's empty-path item binding, then join ordinary
    // relative bindings onto that path so edits can write back.
    if (scope && typeof scope.modelPath === 'string') {
      if (path === '') return scope.modelPath;
      if (path.charAt(0) !== '/') {
        const base = scope.modelPath === '/' ? '' : scope.modelPath.replace(/\/$/, '');
        return base + '/' + path;
      }
    }
    return path.charAt(0) === '/' ? path : null;
  }

  // Stringify a resolved value for display and for function arguments, by the
  // v1.0 type conversion rule (protocol, "Type conversion"): null and undefined
  // are empty, scalars use their standard form, and arrays and objects become
  // compact JSON. Avoids the `String({...})` → "[object Object]" trap.
  function a2uiToStr(v) {
    if (v == null) return '';
    // JSON.parse has already decoded JSON escapes. Any backslash sequences
    // still present are literal user/model data (often code or a regex) and
    // must survive rendering byte-for-byte.
    if (typeof v === 'object') {
      try { return JSON.stringify(v); } catch (e) { return ''; }
    }
    return String(v);
  }

  // Material Design Icons filled 24px paths, one entry per catalog Icon name
  // (https://www.npmjs.com/package/@material-design-icons/svg 0.14.15, Apache-2.0).
  const A2UI_ICON_PATHS = {
    accountCircle: 'M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 4c1.93 0 3.5 1.57 3.5 3.5S13.93 13 12 13s-3.5-1.57-3.5-3.5S10.07 6 12 6zm0 14c-2.03 0-4.43-.82-6.14-2.88a9.947 9.947 0 0 1 12.28 0C16.43 19.18 14.03 20 12 20z',
    add: 'M19 13h-6v6h-2v-6H5v-2h6V5h2v6h6v2z',
    arrowBack: 'M20 11H7.83l5.59-5.59L12 4l-8 8 8 8 1.41-1.41L7.83 13H20v-2z',
    arrowForward: 'm12 4-1.41 1.41L16.17 11H4v2h12.17l-5.58 5.59L12 20l8-8z',
    attachFile: 'M16.5 6v11.5c0 2.21-1.79 4-4 4s-4-1.79-4-4V5a2.5 2.5 0 0 1 5 0v10.5c0 .55-.45 1-1 1s-1-.45-1-1V6H10v9.5a2.5 2.5 0 0 0 5 0V5c0-2.21-1.79-4-4-4S7 2.79 7 5v12.5c0 3.04 2.46 5.5 5.5 5.5s5.5-2.46 5.5-5.5V6h-1.5z',
    calendarToday: 'M20 3h-1V1h-2v2H7V1H5v2H4c-1.1 0-2 .9-2 2v16c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2zm0 18H4V8h16v13z',
    call: 'M20.01 15.38c-1.23 0-2.42-.2-3.53-.56a.977.977 0 0 0-1.01.24l-1.57 1.97c-2.83-1.35-5.48-3.9-6.89-6.83l1.95-1.66c.27-.28.35-.67.24-1.02-.37-1.11-.56-2.3-.56-3.53 0-.54-.45-.99-.99-.99H4.19C3.65 3 3 3.24 3 3.99 3 13.28 10.73 21 20.01 21c.71 0 .99-.63.99-1.18v-3.45c0-.54-.45-.99-.99-.99z',
    camera: 'm9.4 10.5 4.77-8.26a9.984 9.984 0 0 0-8.49 2.01l3.66 6.35.06-.1zM21.54 9c-.92-2.92-3.15-5.26-6-6.34L11.88 9h9.66zm.26 1h-7.49l.29.5 4.76 8.25A9.91 9.91 0 0 0 22 12c0-.69-.07-1.35-.2-2zM8.54 12l-3.9-6.75A9.958 9.958 0 0 0 2.2 14h7.49l-1.15-2zm-6.08 3c.92 2.92 3.15 5.26 6 6.34L12.12 15H2.46zm11.27 0-3.9 6.76a9.984 9.984 0 0 0 8.49-2.01l-3.66-6.35-.93 1.6z',
    check: 'M9 16.17 4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z',
    close: 'M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z',
    delete: 'M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z',
    download: 'M5 20h14v-2H5v2zM19 9h-4V3H9v6H5l7 7 7-7z',
    edit: 'M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zM20.71 7.04a.996.996 0 0 0 0-1.41l-2.34-2.34a.996.996 0 0 0-1.41 0l-1.83 1.83 3.75 3.75 1.83-1.83z',
    event: 'M17 12h-5v5h5v-5zM16 1v2H8V1H6v2H5c-1.11 0-1.99.9-1.99 2L3 19a2 2 0 0 0 2 2h14c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2h-1V1h-2zm3 18H5V8h14v11z',
    error: 'M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-2h2v2zm0-4h-2V7h2v6z',
    fastForward: 'm4 18 8.5-6L4 6v12zm9-12v12l8.5-6L13 6z',
    favorite: 'm12 21.35-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z',
    favoriteOff: 'M16.5 3c-1.74 0-3.41.81-4.5 2.09C10.91 3.81 9.24 3 7.5 3 4.42 3 2 5.42 2 8.5c0 3.78 3.4 6.86 8.55 11.54L12 21.35l1.45-1.32C18.6 15.36 22 12.28 22 8.5 22 5.42 19.58 3 16.5 3zm-4.4 15.55-.1.1-.1-.1C7.14 14.24 4 11.39 4 8.5 4 6.5 5.5 5 7.5 5c1.54 0 3.04.99 3.57 2.36h1.87C13.46 5.99 14.96 5 16.5 5c2 0 3.5 1.5 3.5 3.5 0 2.89-3.14 5.74-7.9 10.05z',
    folder: 'M10 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z',
    help: 'M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 17h-2v-2h2v2zm2.07-7.75-.9.92C13.45 12.9 13 13.5 13 15h-2v-.5c0-1.1.45-2.1 1.17-2.83l1.24-1.26c.37-.36.59-.86.59-1.41 0-1.1-.9-2-2-2s-2 .9-2 2H8c0-2.21 1.79-4 4-4s4 1.79 4 4c0 .88-.36 1.68-.93 2.25z',
    home: 'M10 20v-6h4v6h5v-8h3L12 3 2 12h3v8z',
    info: 'M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-6h2v6zm0-8h-2V7h2v2z',
    locationOn: 'M12 2C8.13 2 5 5.13 5 9c0 5.25 7 13 7 13s7-7.75 7-13c0-3.87-3.13-7-7-7zm0 9.5a2.5 2.5 0 0 1 0-5 2.5 2.5 0 0 1 0 5z',
    lock: 'M18 8h-1V6c0-2.76-2.24-5-5-5S7 3.24 7 6v2H6c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V10c0-1.1-.9-2-2-2zm-6 9c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zm3.1-9H8.9V6c0-1.71 1.39-3.1 3.1-3.1 1.71 0 3.1 1.39 3.1 3.1v2z',
    lockOpen: 'M12 17c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm6-9h-1V6c0-2.76-2.24-5-5-5S7 3.24 7 6h1.9c0-1.71 1.39-3.1 3.1-3.1 1.71 0 3.1 1.39 3.1 3.1v2H6c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V10c0-1.1-.9-2-2-2zm0 12H6V10h12v10z',
    mail: 'M20 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm0 4-8 5-8-5V6l8 5 8-5v2z',
    menu: 'M3 18h18v-2H3v2zm0-5h18v-2H3v2zm0-7v2h18V6H3z',
    moreVert: 'M12 8c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm0 2c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm0 6c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z',
    moreHoriz: 'M6 10c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm12 0c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm-6 0c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z',
    notificationsOff: 'M20 18.69 7.84 6.14 5.27 3.49 4 4.76l2.8 2.8v.01c-.52.99-.8 2.16-.8 3.42v5l-2 2v1h13.73l2 2L21 19.72l-1-1.03zM12 22c1.11 0 2-.89 2-2h-4c0 1.11.89 2 2 2zm6-7.32V11c0-3.08-1.64-5.64-4.5-6.32V4c0-.83-.67-1.5-1.5-1.5s-1.5.67-1.5 1.5v.68c-.15.03-.29.08-.42.12-.1.03-.2.07-.3.11h-.01c-.01 0-.01 0-.02.01-.23.09-.46.2-.68.31 0 0-.01 0-.01.01L18 14.68z',
    notifications: 'M12 22c1.1 0 2-.9 2-2h-4a2 2 0 0 0 2 2zm6-6v-5c0-3.07-1.64-5.64-4.5-6.32V4c0-.83-.67-1.5-1.5-1.5s-1.5.67-1.5 1.5v.68C7.63 5.36 6 7.92 6 11v5l-2 2v1h16v-1l-2-2z',
    pause: 'M6 19h4V5H6v14zm8-14v14h4V5h-4z',
    payment: 'M20 4H4c-1.11 0-1.99.89-1.99 2L2 18c0 1.11.89 2 2 2h16c1.11 0 2-.89 2-2V6c0-1.11-.89-2-2-2zm0 14H4v-6h16v6zm0-10H4V6h16v2z',
    person: 'M12 12c2.21 0 4-1.79 4-4s-1.79-4-4-4-4 1.79-4 4 1.79 4 4 4zm0 2c-2.67 0-8 1.34-8 4v2h16v-2c0-2.66-5.33-4-8-4z',
    phone: 'M6.62 10.79c1.44 2.83 3.76 5.14 6.59 6.59l2.2-2.2c.27-.27.67-.36 1.02-.24 1.12.37 2.33.57 3.57.57.55 0 1 .45 1 1V20c0 .55-.45 1-1 1-9.39 0-17-7.61-17-17 0-.55.45-1 1-1h3.5c.55 0 1 .45 1 1 0 1.25.2 2.45.57 3.57.11.35.03.74-.25 1.02l-2.2 2.2z',
    photo: 'M21 19V5c0-1.1-.9-2-2-2H5c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2zM8.5 13.5l2.5 3.01L14.5 12l4.5 6H5l3.5-4.5z',
    play: 'M8 5v14l11-7z',
    print: 'M19 8H5c-1.66 0-3 1.34-3 3v6h4v4h12v-4h4v-6c0-1.66-1.34-3-3-3zm-3 11H8v-5h8v5zm3-7c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1zm-1-9H6v4h12V3z',
    refresh: 'M17.65 6.35A7.958 7.958 0 0 0 12 4c-4.42 0-7.99 3.58-7.99 8s3.57 8 7.99 8c3.73 0 6.84-2.55 7.73-6h-2.08A5.99 5.99 0 0 1 12 18c-3.31 0-6-2.69-6-6s2.69-6 6-6c1.66 0 3.14.69 4.22 1.78L13 11h7V4l-2.35 2.35z',
    rewind: 'M11 18V6l-8.5 6 8.5 6zm.5-6 8.5 6V6l-8.5 6z',
    search: 'M15.5 14h-.79l-.28-.27A6.471 6.471 0 0 0 16 9.5 6.5 6.5 0 1 0 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z',
    send: 'M2.01 21 23 12 2.01 3 2 10l15 2-15 2z',
    settings: 'M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58a.49.49 0 0 0 .12-.61l-1.92-3.32a.488.488 0 0 0-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54a.484.484 0 0 0-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.57-1.62.94l-2.39-.96c-.22-.08-.47 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.09.63-.09.94s.02.64.07.94l-2.03 1.58a.49.49 0 0 0-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z',
    share: 'M18 16.08c-.76 0-1.44.3-1.96.77L8.91 12.7c.05-.23.09-.46.09-.7s-.04-.47-.09-.7l7.05-4.11c.54.5 1.25.81 2.04.81 1.66 0 3-1.34 3-3s-1.34-3-3-3-3 1.34-3 3c0 .24.04.47.09.7L8.04 9.81C7.5 9.31 6.79 9 6 9c-1.66 0-3 1.34-3 3s1.34 3 3 3c.79 0 1.5-.31 2.04-.81l7.12 4.16c-.05.21-.08.43-.08.65 0 1.61 1.31 2.92 2.92 2.92 1.61 0 2.92-1.31 2.92-2.92s-1.31-2.92-2.92-2.92z',
    shoppingCart: 'M7 18c-1.1 0-1.99.9-1.99 2S5.9 22 7 22s2-.9 2-2-.9-2-2-2zM1 2v2h2l3.6 7.59-1.35 2.45c-.16.28-.25.61-.25.96 0 1.1.9 2 2 2h12v-2H7.42c-.14 0-.25-.11-.25-.25l.03-.12.9-1.63h7.45c.75 0 1.41-.41 1.75-1.03l3.58-6.49A1.003 1.003 0 0 0 20 4H5.21l-.94-2H1zm16 16c-1.1 0-1.99.9-1.99 2s.89 2 1.99 2 2-.9 2-2-.9-2-2-2z',
    skipNext: 'm6 18 8.5-6L6 6v12zM16 6v12h2V6h-2z',
    skipPrevious: 'M6 6h2v12H6zm3.5 6 8.5 6V6z',
    star: 'M12 17.27 18.18 21l-1.64-7.03L22 9.24l-7.19-.61L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21z',
    starHalf: 'm22 9.24-7.19-.62L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21 12 17.27 18.18 21l-1.63-7.03L22 9.24zM12 15.4V6.1l1.71 4.04 4.38.38-3.32 2.88 1 4.28L12 15.4z',
    starOff: 'm22 9.24-7.19-.62L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21 12 17.27 18.18 21l-1.63-7.03L22 9.24zM12 15.4l-3.76 2.27 1-4.28-3.32-2.88 4.38-.38L12 6.1l1.71 4.04 4.38.38-3.32 2.88 1 4.28L12 15.4z',
    stop: 'M6 6h12v12H6z',
    upload: 'M5 20h14v-2H5v2zm0-10h4v6h6v-6h4l-7-7-7 7z',
    visibility: 'M12 4.5C7 4.5 2.73 7.61 1 12c1.73 4.39 6 7.5 11 7.5s9.27-3.11 11-7.5c-1.73-4.39-6-7.5-11-7.5zM12 17c-2.76 0-5-2.24-5-5s2.24-5 5-5 5 2.24 5 5-2.24 5-5 5zm0-8c-1.66 0-3 1.34-3 3s1.34 3 3 3 3-1.34 3-3-1.34-3-3-3z',
    visibilityOff: 'M12 7c2.76 0 5 2.24 5 5 0 .65-.13 1.26-.36 1.83l2.92 2.92c1.51-1.26 2.7-2.89 3.43-4.75-1.73-4.39-6-7.5-11-7.5-1.4 0-2.74.25-3.98.7l2.16 2.16C10.74 7.13 11.35 7 12 7zM2 4.27l2.28 2.28.46.46A11.804 11.804 0 0 0 1 12c1.73 4.39 6 7.5 11 7.5 1.55 0 3.03-.3 4.38-.84l.42.42L19.73 22 21 20.73 3.27 3 2 4.27zM7.53 9.8l1.55 1.55c-.05.21-.08.43-.08.65 0 1.66 1.34 3 3 3 .22 0 .44-.03.65-.08l1.55 1.55c-.67.33-1.41.53-2.2.53-2.76 0-5-2.24-5-5 0-.79.2-1.53.53-2.2zm4.31-.78 3.15 3.15.02-.16c0-1.66-1.34-3-3-3l-.17.01z',
    volumeDown: 'M18.5 12A4.5 4.5 0 0 0 16 7.97v8.05c1.48-.73 2.5-2.25 2.5-4.02zM5 9v6h4l5 5V4L9 9H5z',
    volumeMute: 'M7 9v6h4l5 5V4l-5 5H7z',
    volumeOff: 'M16.5 12A4.5 4.5 0 0 0 14 7.97v2.21l2.45 2.45c.03-.2.05-.41.05-.63zm2.5 0c0 .94-.2 1.82-.54 2.64l1.51 1.51A8.796 8.796 0 0 0 21 12c0-4.28-2.99-7.86-7-8.77v2.06c2.89.86 5 3.54 5 6.71zM4.27 3 3 4.27 7.73 9H3v6h4l5 5v-6.73l4.25 4.25c-.67.52-1.42.93-2.25 1.18v2.06a8.99 8.99 0 0 0 3.69-1.81L19.73 21 21 19.73l-9-9L4.27 3zM12 4 9.91 6.09 12 8.18V4z',
    volumeUp: 'M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 7.97v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z',
    warning: 'M1 21h22L12 2 1 21zm12-3h-2v-2h2v2zm0-4h-2v-4h2v4z',
  };

  // Keys a component instance for view state (selected tab, open modal, filter
  // text). A template row reuses one component id, so the row's model path
  // tells its instances apart.
  function a2uiInstanceKey(def, scope) {
    const id = def && typeof def.id === 'string' ? def.id : '';
    return id + (scope && scope.rowKey != null ? '#' + scope.rowKey : '');
  }

  // A catalog enum value, or the fallback. Agent strings never reach CSS or
  // class names unless the catalog names them.
  function a2uiPick(value, allowed, fallback) {
    return allowed.indexOf(value) >= 0 ? value : fallback;
  }

  const A2UI_FLEX = {
    start: 'flex-start', center: 'center', end: 'flex-end', stretch: 'stretch',
    spaceAround: 'space-around', spaceBetween: 'space-between', spaceEvenly: 'space-evenly',
  };
  // CSS keyword for a catalog align/justify value; the catalog default when the
  // value is absent or not one of the catalog's.
  function a2uiFlex(value, fallback) {
    return Object.prototype.hasOwnProperty.call(A2UI_FLEX, value) ? A2UI_FLEX[value] : A2UI_FLEX[fallback];
  }

  function a2uiIconPath(name) {
    return Object.prototype.hasOwnProperty.call(A2UI_ICON_PATHS, name) ? A2UI_ICON_PATHS[name] : null;
  }

  // URL security policy (guide, "Media URLs" and `openUrl`; baseline of the URL
  // security policy proposal). A URL is checked as written and never cleaned up:
  // URL parsers drop or trim whitespace and control characters and read a
  // backslash as a slash, so a URL that contains any of them could reach another
  // scheme or host than the one it shows.
  const A2UI_URL_UNSAFE = /[\s\\\p{Cc}\p{Cf}]/u;
  const A2UI_HTTP_URL = /^(https?):\/\/([^\/?#]*)/i;
  const A2UI_NAVIGATION_SCHEME = /^(?:mailto|tel):/i;
  const A2UI_URL_SCHEME = /^([A-Za-z][A-Za-z0-9+.-]*):/;
  const A2UI_KNOWN_URL_SCHEMES = ['javascript', 'vbscript', 'file', 'blob', 'ftp', 'mailto', 'tel'];
  const A2UI_DEFAULT_PORTS = { http: '80', https: '443' };
  // A port is digits without a leading zero (but "0" itself is fine) up to 65535.
  const A2UI_PORT = /^(?:0|[1-9][0-9]{0,4})$/;
  const A2UI_MAX_PORT = 65535;
  // The WHATWG forbidden host code points plus controls and space; applied after
  // percent-decoding, so an encoded "/" or "@" is as forbidden as a literal one.
  const A2UI_HOST_FORBIDDEN = /[\x00-\x20\x7f#%\/:<>?@\[\\\]^|]/;
  const A2UI_NON_ASCII = /[^\x00-\x7f]/;
  const A2UI_MALFORMED_ESCAPE = /%(?![0-9a-fA-F]{2})/;
  const A2UI_ESCAPE = /%([0-9a-fA-F]{2})/g;
  // A last label of digits or "0x..." makes a host numeric: browsers read 127.1
  // and 0x7f.1 as IPv4 addresses, so only a plain dotted quad may have one.
  const A2UI_NUMERIC_LABEL = /^(?:[0-9]+|0[xX][0-9a-fA-F]*)$/;
  const A2UI_IPV4_PART = /^(?:0|[1-9][0-9]{0,2})$/;
  const A2UI_IPV4_PARTS = 4;
  const A2UI_MAX_IPV4_PART = 255;
  const A2UI_BYTE_VALUES = 256;
  const A2UI_IPV6_HEXTETS = 8;
  const A2UI_IPV6_TEXT = /^[0-9a-fA-F:.]+$/;
  const A2UI_IPV6_HEXTET = /^[0-9a-fA-F]{1,4}$/;
  const A2UI_IPV4_TAIL = /(?:^|:)(\d+\.\d+\.\d+\.\d+)$/;
  // RFC 9110 token characters except "#", for the media type a data: URL shows.
  const A2UI_DATA_MEDIA_TYPE = /^data:([!$%&'*+.^_\x60|~0-9A-Za-z-]+\/[!$%&'*+.^_\x60|~0-9A-Za-z-]+)[;,]/i;

  // The four numbers of a dotted-decimal IPv4 address written as labels, or null.
  function a2uiDottedQuad(labels) {
    if (labels.length !== A2UI_IPV4_PARTS || !labels.every(l => A2UI_IPV4_PART.test(l))) return null;
    const parts = labels.map(Number);
    return parts.every(p => p <= A2UI_MAX_IPV4_PART) ? parts : null;
  }
  // The eight 16-bit groups of an RFC 4291 IPv6 address (no zone), or null.
  function a2uiParseIpv6(text) {
    if (!A2UI_IPV6_TEXT.test(text)) return null;
    let body = text;
    const tail = A2UI_IPV4_TAIL.exec(text);
    if (tail) {
      const quad = a2uiDottedQuad(tail[1].split('.'));
      if (!quad) return null;
      const groups = [quad[0] * A2UI_BYTE_VALUES + quad[1], quad[2] * A2UI_BYTE_VALUES + quad[3]];
      body = text.slice(0, text.length - tail[1].length) + groups.map(g => g.toString(16)).join(':');
    }
    const halves = body.split('::');
    if (halves.length > 2) return null;
    const groupsOf = s => (s === '' ? [] : s.split(':'));
    const head = groupsOf(halves[0]);
    const rest = halves.length === 2 ? groupsOf(halves[1]) : [];
    if (!head.concat(rest).every(g => A2UI_IPV6_HEXTET.test(g))) return null;
    const missing = A2UI_IPV6_HEXTETS - head.length - rest.length;
    if (halves.length === 1 ? missing !== 0 : missing < 1) return null;
    const zeros = halves.length === 2 ? new Array(missing).fill(0) : [];
    return head.map(g => parseInt(g, 16)).concat(zeros, rest.map(g => parseInt(g, 16)));
  }
  // The compressed text of an IPv6 address: its first longest run of two or
  // more zero groups becomes "::", as WHATWG writes it (so ::ffff:127.0.0.1
  // is ::ffff:7f00:1).
  function a2uiCompressIpv6(groups) {
    let best = { start: -1, length: 1 };
    for (let i = 0; i < groups.length; i++) {
      let end = i;
      while (end < groups.length && groups[end] === 0) end++;
      if (end - i > best.length) best = { start: i, length: end - i };
      if (end > i) i = end - 1;
    }
    const text = groups.map(g => g.toString(16));
    if (best.start < 0) return text.join(':');
    return text.slice(0, best.start).join(':') + '::' + text.slice(best.start + best.length).join(':');
  }
  // The lowercase, percent-decoded host of a hostname, or null when it breaks a
  // baseline host rule: a malformed escape, a forbidden or non-ASCII character,
  // an empty label (one trailing dot is dropped first) or a numeric last label
  // on anything but a dotted-decimal IPv4 address.
  function a2uiNormalizeHostname(raw) {
    if (A2UI_MALFORMED_ESCAPE.test(raw)) return null;
    const decoded = raw.replace(A2UI_ESCAPE, (_, hex) => String.fromCharCode(parseInt(hex, 16)));
    if (A2UI_HOST_FORBIDDEN.test(decoded) || A2UI_NON_ASCII.test(decoded)) return null;
    const host = decoded.toLowerCase().replace(/\.$/, '');
    const labels = host.split('.');
    if (labels.some(label => label === '')) return null;
    if (A2UI_NUMERIC_LABEL.test(labels[labels.length - 1]) && !a2uiDottedQuad(labels)) return null;
    return host;
  }
  // {scheme, host, port} of an http(s) URL written with //, a valid host, an
  // optional valid port and no userinfo; null for anything else.
  function a2uiParseHttpUrl(url) {
    if (url === '' || A2UI_URL_UNSAFE.test(url)) return null;
    const match = A2UI_HTTP_URL.exec(url);
    if (!match || match[2].indexOf('@') >= 0) return null;
    const authority = match[2];
    let hostText = authority;
    let port = null;
    if (authority.charAt(0) === '[') {
      const close = authority.indexOf(']');
      if (close < 0) return null;
      hostText = authority.slice(0, close + 1);
      const after = authority.slice(close + 1);
      if (after !== '') {
        if (after.charAt(0) !== ':') return null;
        port = after.slice(1);
      }
    } else if (authority.indexOf(':') >= 0) {
      hostText = authority.slice(0, authority.indexOf(':'));
      port = authority.slice(authority.indexOf(':') + 1);
    }
    if (port !== null && !(A2UI_PORT.test(port) && Number(port) <= A2UI_MAX_PORT)) return null;
    let host;
    if (hostText.charAt(0) === '[') {
      const groups = a2uiParseIpv6(hostText.slice(1, -1));
      host = groups && '[' + a2uiCompressIpv6(groups) + ']';
    } else {
      host = a2uiNormalizeHostname(hostText);
    }
    return host ? { scheme: match[1].toLowerCase(), host, port } : null;
  }
  // The navigation context: http(s) as above, plus mailto: and tel:. Relative
  // URLs and every other scheme are blocked.
  function a2uiNavigationUrlAllowed(url) {
    if (a2uiParseHttpUrl(url)) return true;
    return url !== '' && !A2UI_URL_UNSAFE.test(url) && A2UI_NAVIGATION_SCHEME.test(url);
  }
  // What a blocked URL may show in a report or log: scheme://host[:port] for an
  // http(s) URL that passes the baseline (host normalized, default port left
  // out), `data:type/subtype` for a data: URL with a media type, else the scheme
  // alone, "other:" for an unknown scheme and "relative" for no scheme. Never
  // userinfo, path, query, fragment or payload.
  function a2uiRedactUrl(url) {
    const scheme = A2UI_URL_SCHEME.exec(url);
    if (!scheme) return 'relative';
    const name = scheme[1].toLowerCase();
    if (name === 'http' || name === 'https') {
      const parsed = a2uiParseHttpUrl(url);
      if (!parsed) return name + ':';
      const port = parsed.port !== null && parsed.port !== A2UI_DEFAULT_PORTS[name] ? ':' + parsed.port : '';
      return name + '://' + parsed.host + port;
    }
    if (name === 'data') {
      const comma = url.indexOf(',');
      const hash = url.indexOf('#');
      const type = A2UI_DATA_MEDIA_TYPE.exec(url);
      const clean = !A2UI_URL_UNSAFE.test(url) && comma >= 0 && (hash < 0 || comma < hash);
      return clean && type ? 'data:' + type[1].toLowerCase() : 'data:';
    }
    return A2UI_KNOWN_URL_SCHEMES.indexOf(name) >= 0 ? name + ':' : 'other:';
  }

  // Media URL gate: the media context of the policy above, narrowed to http(s).
  // The guide also allows data: images and relative paths; the sidebar has no
  // page base and takes no inline media, so both stay blocked on purpose.
  // Returns '' for a blocked URL, which renders as the empty state; it is logged
  // locally as URL_BLOCKED with the redacted URL and is not reported to the agent.
  function a2uiMediaUrl(raw) {
    const url = String(raw == null ? '' : raw);
    if (a2uiParseHttpUrl(url)) return url;
    if (url !== '') console.warn('URL_BLOCKED media ' + a2uiRedactUrl(url));
    return '';
  }

  // DateTimeInput: the model holds ISO 8601, native inputs hold local wall
  // time. date -> yyyy-MM-dd, time -> HH:mm, both -> yyyy-MM-ddTHH:mm.
  const A2UI_ISO_ZONE = /(?:Z|[+-]\d{2}:?\d{2})$/i;
  function a2uiIsoToInput(iso, enableDate, enableTime) {
    const s = String(iso == null ? '' : iso).trim();
    if (!s) return '';
    if (enableDate && !enableTime) {
      const m = /^(\d{4}-\d{2}-\d{2})/.exec(s);
      return m ? m[1] : '';
    }
    if (enableTime && !enableDate) {
      const m = /^(?:\d{4}-\d{2}-\d{2}T)?(\d{2}:\d{2})/.exec(s);
      return m ? m[1] : '';
    }
    if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s + 'T00:00';
    if (s.indexOf('T') > 0 && A2UI_ISO_ZONE.test(s)) {
      const d = new Date(s);
      if (isNaN(d.getTime())) return '';
      const p = n => (n < 10 ? '0' : '') + n;
      return d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate())
        + 'T' + p(d.getHours()) + ':' + p(d.getMinutes());
    }
    const m = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2})/.exec(s);
    return m ? m[1] + 'T' + m[2] : '';
  }
  function a2uiInputToIso(value, enableDate, enableTime) {
    if (!value) return '';
    if (enableDate && !enableTime) return value;
    if (enableTime && !enableDate) return value.length === 5 ? value + ':00' : value;
    const d = new Date(value);
    return isNaN(d.getTime()) ? '' : d.toISOString().replace(/\.\d{3}Z$/, 'Z');
  }

  // Minimal safe Markdown — escape-then-allow-list. Sufficient for Markdown
  // component content; we don't want to expose unrestricted innerHTML here.
  function a2uiEscapeHtml(s) {
    return String(s == null ? '' : s).replace(/[&<>"']/g, c =>
      c === '&' ? '&amp;' :
      c === '<' ? '&lt;' :
      c === '>' ? '&gt;' :
      c === '"' ? '&quot;' : '&#39;');
  }
  function a2uiRenderMarkdown(src) {
    // Preserve the decoded string exactly. Literal backslash-n/backslash-t
    // sequences may be meaningful source code or regular-expression input.
    let s = a2uiEscapeHtml(src);
    // Use a placeholder that can't collide with prose ("CB0" did, as you
    // saw at end-of-input where the space-bounded marker matcher failed).
    //   are control chars escapeHtml leaves alone and that
    // never appear in normal text.
    const blocks = [];
    s = s.replace(/```([a-zA-Z0-9_-]*)\n([\s\S]*?)```/g, (_, lang, code) => {
      const idx = blocks.push('<pre class="a2ui-md-pre" data-lang="' + lang + '"><code>' + code + '</code></pre>') - 1;
      return 'CB' + idx + '';
    });
    // Held back like the blocks: __init__ in code is not bold.
    s = s.replace(/`([^`\n]+?)`/g, (_, code) => {
      const idx = blocks.push('<code class="a2ui-md-code">' + code + '</code>') - 1;
      return 'CB' + idx + '';
    });
    s = s.replace(/^####\s+(.+)$/gm, '<h4>$1</h4>');
    s = s.replace(/^###\s+(.+)$/gm, '<h3>$1</h3>');
    s = s.replace(/^##\s+(.+)$/gm, '<h2>$1</h2>');
    s = s.replace(/^#\s+(.+)$/gm, '<h1>$1</h1>');
    // Blockquote — leading ">", optionally multiple lines.
    s = s.replace(/(?:^&gt;\s?.*(?:\n|$))+/gm, m => {
      const inner = m.split('\n').map(l => l.replace(/^&gt;\s?/, '')).join('<br>').replace(/(<br>)+$/, '');
      return '<blockquote class="a2ui-md-quote">' + inner + '</blockquote>';
    });
    // Bold: ** ** and __ __
    s = s.replace(/\*\*([^*\n]+?)\*\*/g, '<strong>$1</strong>');
    s = s.replace(/__([^_\n]+?)__/g, '<strong>$1</strong>');
    // Italic: * * (not **) and _ _ (not __)
    s = s.replace(/(^|[^*\w])\*([^*\n]+?)\*(?!\*)/g, '$1<em>$2</em>');
    s = s.replace(/(^|[^_\w])_([^_\n]+?)_(?!_)/g, '$1<em>$2</em>');
    s = s.replace(/\[([^\]]+)\]\((https?:\/\/[A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=%-]+|mailto:[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,})\)/g,
      // No target="_blank": the sidebar has no window opener, so a blank
      // target is a dead click. A same-frame navigation is caught by Rust's
      // navigation handler and opened as a real browser tab instead.
      '<a href="$2" rel="noopener noreferrer">$1</a>');
    s = s.replace(/(?:^- .+(?:\n|$))+/gm, m => {
      const items = m.trim().split('\n').map(l => l.replace(/^-\s+/, ''));
      return '<ul>' + items.map(i => '<li>' + i + '</li>').join('') + '</ul>';
    });
    s = s.replace(/(?:^\d+\.\s.+(?:\n|$))+/gm, m => {
      const items = m.trim().split('\n').map(l => l.replace(/^\d+\.\s+/, ''));
      // Keep the author's numbering: a list split by a blank line, or across
      // two Text components, would otherwise restart at 1 each time.
      const start = parseInt(m, 10);
      return '<ol' + (start > 1 ? ' start="' + start + '"' : '') + '>' + items.map(i => '<li>' + i + '</li>').join('') + '</ol>';
    });
    s = s.split(/\n{2,}/).map(p => {
      const t = p.trim();
      if (!t) return '';
      if (/^<(h\d|ul|ol|pre|p|blockquote)\b/.test(t)) return t;
      return '<p>' + t.replace(/\n/g, '<br>') + '</p>';
    }).join('');
    // Restore code-fence blocks (uses unambiguous control-char markers).
    s = s.replace(/CB(\d+)/g, (_, idx) => blocks[Number(idx)] || '');
    return s;
  }
"##;

/// Feed `source` to node and hand back what it said. Node is not a build
/// dependency of octoweb, so `None` means "not installed" and the caller
/// skips; CI runners have it.
#[cfg(test)]
pub(crate) fn run_node(name: &str, source: &str, flags: &[&str]) -> Option<std::process::Output> {
	// Two tests can check the same surface concurrently (e.g. the sidebar is
	// covered here and by sidebar_html's own gate); a per-invocation suffix
	// keeps one run's cleanup from deleting another run's script mid-flight.
	static CALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
	let call = CALL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	let dir = std::env::temp_dir().join(format!("octoweb-js-{}-{name}-{call}", std::process::id()));
	std::fs::create_dir_all(&dir).expect("temp dir");
	let path = dir.join(format!("{name}.js"));
	std::fs::write(&path, source).expect("write script");
	let out = match std::process::Command::new("node").args(flags).arg(&path).output() {
		Ok(out) => Some(out),
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
			// Skipping keeps `cargo test` usable on a machine without node, but
			// a skip in CI is a gate that passes without checking anything.
			assert!(
				std::env::var_os("OCTOWEB_REQUIRE_NODE").is_none(),
				"OCTOWEB_REQUIRE_NODE is set but node is not installed — \
                 the JS syntax gate would pass vacuously"
			);
			eprintln!("skipping {name}: node is not installed");
			None
		}
		Err(e) => panic!("failed to run node: {e}"),
	};
	let _ = std::fs::remove_dir_all(&dir);
	out
}

#[cfg(test)]
mod tests {
	/// Runs `CORE` under node with an assertion harness covering every catalog
	/// function, the interpolation grammar and the binding rules.
	#[test]
	fn core_js_behaves_per_spec() {
		let harness = include_str!("a2ui_core_test.js");
		let source = format!("{}\n{harness}", super::CORE);
		let Some(out) = super::run_node("a2ui_core", &source, &[]) else {
			return;
		};
		assert!(
			out.status.success(),
			"a2ui core assertions failed:\n{}{}",
			String::from_utf8_lossy(&out.stdout),
			String::from_utf8_lossy(&out.stderr),
		);
	}
}
