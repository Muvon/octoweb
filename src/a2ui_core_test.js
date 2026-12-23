
// ── test harness ───────────────────────────────────────────────────────
const opened = [];
globalThis.window = { ipc: { postMessage: m => opened.push(JSON.parse(m).url) } };
let failures = 0;
function eq(actual, expected, name) {
  const a = JSON.stringify(actual), b = JSON.stringify(expected);
  if (a !== b) { failures++; console.log('FAIL ' + name + ': got ' + a + ' want ' + b); }
}
const model = {
  now: '2025-12-15T12:00:00Z',
  user: { name: 'Ada', email: 'ada@example.com' },
  cart: { total: 1234.5, items: ['apple', 'pear'] },
  items: [{ name: 'Apple', quantity: 10 }, { name: 'Banana', quantity: 5 }],
  'a/b': 'slashed',
};
const S = { root: model, local: null };

// JSON-Pointer
eq(a2uiPtrGet(model, '/user/name'), 'Ada', 'ptrGet nested');
eq(a2uiPtrGet(model, '/a~1b'), 'slashed', 'ptrGet escaped slash');
eq(a2uiPtrGet(model, '/nope/deep'), undefined, 'ptrGet missing');
eq(a2uiPtrGet(model, '/'), model, 'ptrGet root');
{
  const m = { a: { b: 1 } };
  a2uiPtrSet(m, '/a/c', 2); eq(m.a.c, 2, 'ptrSet creates leaf');
  a2uiPtrSet(m, '/x/y', 3); eq(m.x.y, 3, 'ptrSet creates parents');
  a2uiPtrDelete(m, '/a/b'); eq('b' in m.a, false, 'ptrDelete removes key');
  const l = { arr: [1, 2, 3] };
  a2uiPtrDelete(l, '/arr/1'); eq(l.arr, [1, null, 3], 'ptrDelete nulls an array slot and keeps the length');
  a2uiPtrDelete(l, '/arr/9'); eq(l.arr, [1, null, 3], 'ptrDelete ignores an index past the end');
  eq(a2uiPtrGet(model, '/__proto__/x'), undefined, 'ptrGet ignores __proto__');
  eq(a2uiPtrGet(model, '/constructor/name'), undefined, 'ptrGet ignores constructor');
  const p = {};
  a2uiPtrSet(p, '/__proto__/polluted', 1);
  a2uiPtrSet(p, '/a/constructor/prototype/polluted', 1);
  eq(({}).polluted, undefined, 'ptrSet leaves Object.prototype alone');
  eq(p, {}, 'ptrSet with unsafe parts leaves model unchanged');
  a2uiPtrDelete(p, '/__proto__/toString');
  eq(typeof ({}).toString, 'function', 'ptrDelete leaves Object.prototype alone');
}

// truthy / ValidationResult
eq(a2uiTruthy(true), true, 'truthy bool');
eq(a2uiTruthy({ valid: false, message: 'x' }), false, 'truthy ValidationResult false');
eq(a2uiTruthy({ valid: true }), true, 'truthy ValidationResult true');
eq(a2uiTruthy(''), false, 'truthy empty string');
// DynamicBoolean coercion table
eq(a2uiTruthy(false), false, 'truthy bool false');
eq(a2uiTruthy('true'), true, 'truthy "true"');
eq(a2uiTruthy('TrUe'), true, 'truthy "true" in any case');
eq(a2uiTruthy('FALSE'), false, 'truthy "false" in any case');
eq(a2uiTruthy('hello'), false, 'truthy other string');
eq(a2uiTruthy(0), false, 'truthy number zero');
eq(a2uiTruthy(2), true, 'truthy other number');
eq(a2uiTruthy(-1), true, 'truthy negative number');
eq(a2uiTruthy(null), false, 'truthy null');
eq(a2uiTruthy(undefined), false, 'truthy absent');
eq(a2uiTruthy({ a: 1 }), false, 'truthy other object');
eq(a2uiTruthy([1]), false, 'truthy array');
eq(a2uiTruthy({ valid: 'yes' }), false, 'truthy object whose valid is not a boolean');

// validation functions
eq(A2UI_FN.required({ value: '' }), false, 'required empty');
eq(A2UI_FN.required({ value: [] }), false, 'required empty array');
eq(A2UI_FN.required({ value: 0 }), true, 'required zero is present');
eq(A2UI_FN.email({ value: 'ada@example.com' }), true, 'email ok');
eq(A2UI_FN.email({ value: 'nope' }), false, 'email bad');
eq(A2UI_FN.email({ value: '' }), false, 'email empty is invalid');
eq(A2UI_FN.regex({ value: '12345', pattern: '^[0-9]{5}$' }), true, 'regex ok');
eq(A2UI_FN.regex({ value: '1234', pattern: '^[0-9]{5}$' }), false, 'regex bad');
eq(a2uiDrainErrors(), [], 'no errors before the invalid-pattern cases');
eq(A2UI_FN.regex({ value: 'x', pattern: '[' }), false, 'regex invalid pattern');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'regex invalid pattern is an EXPRESSION_ERROR');
eq(A2UI_FN.length({ value: 'abc', min: 2, max: 4 }), true, 'length in range');
eq(A2UI_FN.length({ value: 'a', min: 2 }), false, 'length too short');
eq(A2UI_FN.length({ value: 'hello world', max: 5 }), false, 'length string too long');
eq(A2UI_FN.length({ value: ['a', 'b', 'c'], min: 2, max: 4 }), true, 'length counts array elements');
eq(A2UI_FN.length({ value: ['a'], min: 2 }), false, 'length array too short');
eq(A2UI_FN.length({ value: ['a', 'b', 'c', 'd'], max: 3 }), false, 'length array too long');
eq(A2UI_FN.length({ value: [], min: 2, max: 3 }), false, 'length empty array');
eq(A2UI_FN.length({ value: null, max: 10 }), true, 'length null is zero long');
eq(A2UI_FN.length({ value: null, min: 1 }), false, 'length null below min');
eq(A2UI_FN.numeric({ value: 'zzz' }), false, 'numeric unparseable fails without bounds');
eq(A2UI_FN.numeric({ value: 5 }), true, 'numeric number without bounds');
eq(A2UI_FN.numeric({ value: '42.5', min: 0, max: 100 }), true, 'numeric decimal string');
eq(A2UI_FN.numeric({ value: '-1.5e1', min: -20, max: 0 }), true, 'numeric exponent string');
eq(A2UI_FN.numeric({ value: ' 3 ', min: 1, max: 10 }), true, 'numeric trims a string');
eq(A2UI_FN.numeric({ value: '15', min: 1, max: 10 }), false, 'numeric string above max');
eq(A2UI_FN.numeric({ value: -5, min: 0 }), false, 'numeric below min');
for (const bad of ['', '   ', null, undefined, 'abc', 'Infinity', '-Infinity', 'NaN', '0x10', '1_000', {}, [], NaN, Infinity]) {
  eq(A2UI_FN.numeric({ value: bad, min: 0, max: 100 }), false, 'numeric rejects ' + String(bad));
  eq(A2UI_FN.numeric({ value: bad }), false, 'numeric rejects ' + String(bad) + ' with no bounds');
}
eq(A2UI_FN.numeric({ value: 5, min: 1, max: 10 }), true, 'numeric in range');
eq(A2UI_FN.numeric({ value: 50, max: 10 }), false, 'numeric above max');
eq(A2UI_FN.and({ values: [true, { valid: true }] }), true, 'and over ValidationResults');
eq(A2UI_FN.and({ values: [true, false] }), false, 'and false');
eq(A2UI_FN.or({ values: [false, true] }), true, 'or true');
eq(A2UI_FN.and({ values: [true] }), undefined, 'and with one value');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'and with one value is an EXPRESSION_ERROR');
eq(A2UI_FN.or({ values: [false] }), undefined, 'or with one value');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'or with one value is an EXPRESSION_ERROR');
eq(A2UI_FN.and({ values: [] }), undefined, 'and with no values');
eq(a2uiDrainErrors().length, 1, 'and with no values is reported');
eq(a2uiResolveValue({ '@call': 'or', args: { values: [true] } }, S), undefined, 'or with one value through a call');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'or with one value through a call is reported');
eq(A2UI_FN.not({ value: { valid: false } }), true, 'not ValidationResult');

// formatting
eq(A2UI_FN.formatDate({ value: '2025-12-15T12:00:00Z', format: 'EEEE, MMMM d' }), 'Monday, December 15', 'formatDate long');
eq(A2UI_FN.formatDate({ value: '2025-12-15T12:00:00Z', format: 'yyyy-MM-dd HH:mm' }), '2025-12-15 12:00', 'formatDate numeric');
eq(A2UI_FN.formatDate({ value: '2025-12-15T13:05:00Z', format: 'h:mm a' }), '1:05 PM', 'formatDate 12h');
eq(A2UI_FN.formatDate({ value: '', format: 'yyyy' }), '', 'formatDate empty');
eq(A2UI_FN.formatDate({ value: 'not a date', format: 'yyyy' }), '', 'formatDate unparseable');
// A written date or wall clock is kept as written, in every time zone the harness runs under.
eq(A2UI_FN.formatDate({ value: '2026-09-04', format: 'yyyy-MM-dd' }), '2026-09-04', 'formatDate date-only keeps its day');
eq(A2UI_FN.formatDate({ value: '2026-09-04', format: 'EEEE' }), 'Friday', 'formatDate date-only weekday');
// every width of the weekday and month tokens renders once, never as a repeat of a shorter one
for (const [format, want] of [
  ['E', 'Fri'], ['EE', 'Fri'], ['EEE', 'Fri'], ['EEEE', 'Friday'], ['EEE, d MMM yyyy', 'Fri, 4 Sep 2026'],
  ['M', '9'], ['MM', '09'], ['MMM', 'Sep'], ['MMMM', 'September'], ['d', '4'], ['dd', '04'], ['yy', '26'], ['yyyy', '2026'],
]) {
  eq(A2UI_FN.formatDate({ value: '2026-09-04', format }), want, 'formatDate token ' + format);
}
eq(A2UI_FN.formatDate({ value: '2026-09-04T23:30:00Z', format: 'yyyy-MM-dd HH:mm' }), '2026-09-04 23:30', 'formatDate utc wall clock');
eq(A2UI_FN.formatDate({ value: '2026-09-04T23:30:00', format: 'yyyy-MM-dd HH:mm' }), '2026-09-04 23:30', 'formatDate zoneless wall clock');
eq(A2UI_FN.formatDate({ value: '2026-09-04T23:30:00-05:00', format: 'yyyy-MM-dd HH:mm' }), '2026-09-04 23:30', 'formatDate keeps the written offset');
eq(A2UI_FN.formatDate({ value: '2026-09-04T23:30:00+09:00', format: 'EEEE h:mm a' }), 'Friday 11:30 PM', 'formatDate keeps a positive offset');
eq(A2UI_FN.formatDate({ value: '2026-08-26T12:00:00.000Z', format: 'ISO' }), '2026-08-26T12:00:00.000Z', 'formatDate ISO');
eq(A2UI_FN.formatDate({ value: '2026-09-04T23:30:00-05:00', format: 'ISO' }), '2026-09-05T04:30:00.000Z', 'formatDate ISO is the instant');
eq(A2UI_FN.formatDate({ value: '2026-02-30', format: 'yyyy-MM-dd' }), '', 'formatDate impossible day');
eq(A2UI_FN.formatDate({ value: '2026-13-01', format: 'yyyy-MM-dd' }), '', 'formatDate impossible month');
eq(A2UI_FN.formatDate({ value: '2026-04-31T10:00:00Z', format: 'yyyy-MM-dd' }), '', 'formatDate impossible day with a time');
// JavaScriptCore reads "2026-01-15Z" as an invalid date, so formatDate must not hand a string to Date.
{
  const RealDate = Date;
  globalThis.Date = class extends RealDate {
    constructor(...args) {
      if (typeof args[0] === 'string') throw new Error('Date string parsing is not portable: ' + args[0]);
      super(...args);
    }
  };
  try {
    for (const [value, format, want] of [
      ['2026-01-15', 'yyyy-MM-dd', '2026-01-15'],
      ['2026-01-15Z', 'yyyy-MM-dd', '2026-01-15'],
      ['2026-09-04T23:30:00-05:00', 'yyyy-MM-dd HH:mm', '2026-09-04 23:30'],
      ['2026-09-04T23:30:00-0500', 'yyyy-MM-dd HH:mm', '2026-09-04 23:30'],
      ['2026-09-04 23:30:15', 'HH:mm:ss', '23:30:15'],
      ['2026-09-04T23:30Z', 'HH:mm', '23:30'],
      ['2026-08-26T12:00:00.123Z', 'ISO', '2026-08-26T12:00:00.123Z'],
      ['2026-08-26T12:00:00+05:30', 'ISO', '2026-08-26T06:30:00.000Z'],
      ['2026-08-26T12:00:00', 'ISO', '2026-08-26T12:00:00.000Z'],
      ['2024-02-29', 'EEEE', 'Thursday'],
      ['2026-02-29', 'yyyy-MM-dd', ''],
      ['2026-02-30', 'yyyy-MM-dd', ''],
      ['2026-13-01', 'yyyy-MM-dd', ''],
      ['2026-00-10', 'yyyy-MM-dd', ''],
      ['2026-01-15T24:00:00Z', 'yyyy-MM-dd', ''],
      ['2026-01-15T12:60:00Z', 'yyyy-MM-dd', ''],
      ['2026-01-15T12:00:60Z', 'yyyy-MM-dd', ''],
      ['2026-01-15T12:00:00+25:00', 'yyyy-MM-dd', ''],
      ['2026-01-15T12:00:00+05:99', 'yyyy-MM-dd', ''],
      ['next tuesday', 'yyyy-MM-dd', ''],
      ['2026-1-5', 'yyyy-MM-dd', ''],
      ['2026-01-15x', 'yyyy-MM-dd', ''],
      ['01/15/2026', 'yyyy-MM-dd', ''],
    ]) {
      eq(A2UI_FN.formatDate({ value, format }), want, 'formatDate without Date string parsing: ' + value + ' ' + format);
    }
  } finally {
    globalThis.Date = RealDate;
  }
}

eq(A2UI_FN.formatNumber({ value: 1234.5, decimals: 2 }), '1,234.50', 'formatNumber decimals');
eq(A2UI_FN.formatNumber({ value: 1234.5, grouping: false }), '1234.5', 'formatNumber no grouping');
// grouping is a DynamicBoolean: a ValidationResult or the string "false" turns it off
eq(A2UI_FN.formatNumber({ value: 1234, decimals: 0, grouping: { valid: false } }), '1234', 'formatNumber grouping failing ValidationResult');
eq(A2UI_FN.formatNumber({ value: 1234, decimals: 0, grouping: { valid: true } }), '1,234', 'formatNumber grouping passing ValidationResult');
eq(A2UI_FN.formatNumber({ value: 1234, decimals: 0, grouping: 'false' }), '1234', 'formatNumber grouping "false"');
eq(A2UI_FN.formatNumber({ value: 1234, decimals: 0, grouping: 'true' }), '1,234', 'formatNumber grouping "true"');
eq(A2UI_FN.formatNumber({ value: 1234, decimals: 0, grouping: 0 }), '1234', 'formatNumber grouping 0');
eq(A2UI_FN.formatCurrency({ value: 1234, currency: 'USD', decimals: 0, grouping: { valid: false } }), '$1234', 'formatCurrency grouping failing ValidationResult');
eq(A2UI_FN.formatCurrency({ value: 1234, currency: 'USD', decimals: 0, grouping: 'false' }), '$1234', 'formatCurrency grouping "false"');
eq(A2UI_FN.formatCurrency({ value: 1234, currency: 'USD', decimals: 0, grouping: { valid: true } }), '$1,234', 'formatCurrency grouping passing ValidationResult');
// the value is parsed as parseNumericValue does: blank, null and non-decimal strings are not numbers
eq(A2UI_FN.formatNumber({ value: '1234.5', decimals: 2, grouping: true }), '1,234.50', 'formatNumber numeric string');
// decimals is a number, not a value to coerce
eq(A2UI_FN.formatNumber({ value: 1234.5, decimals: '2' }), undefined, 'formatNumber string decimals');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'formatNumber string decimals is an EXPRESSION_ERROR');
eq(A2UI_FN.formatCurrency({ value: 1234.5, currency: 'USD', decimals: '2' }), undefined, 'formatCurrency string decimals');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'formatCurrency string decimals is an EXPRESSION_ERROR');
eq(A2UI_FN.formatNumber({ value: 1234.5, decimals: true }), undefined, 'formatNumber boolean decimals');
eq(a2uiDrainErrors().length, 1, 'formatNumber boolean decimals is reported');
eq(A2UI_FN.formatNumber({ value: 1234.5, decimals: null }), '1,234.5', 'formatNumber null decimals is absent');
eq(A2UI_FN.formatCurrency({ value: 1234.5, currency: 'USD', decimals: null }), '$1,234.50', 'formatCurrency null decimals is absent');
eq(a2uiDrainErrors().length, 0, 'absent decimals report no error');
eq(A2UI_FN.formatCurrency({ value: '1234.5', currency: 'USD', decimals: 2 }), '$1,234.50', 'formatCurrency numeric string');
for (const bad of ['', '   ', null, undefined, 'abc', 'Infinity', '-Infinity', 'NaN', '0x10', '1_000', {}, []]) {
  eq(A2UI_FN.formatNumber({ value: bad, decimals: 2 }), '', 'formatNumber rejects ' + JSON.stringify(bad));
  eq(A2UI_FN.formatCurrency({ value: bad, currency: 'USD', decimals: 2 }), '', 'formatCurrency rejects ' + JSON.stringify(bad));
  eq(A2UI_FN.pluralize({ value: bad, zero: 'no travelers', one: 'traveler', other: 'travelers' }), 'travelers', 'pluralize takes other for ' + JSON.stringify(bad));
}
eq(A2UI_FN.pluralize({ value: '1', one: 'traveler', other: 'travelers' }), 'traveler', 'pluralize numeric string one');
eq(A2UI_FN.pluralize({ value: '3', one: 'traveler', other: 'travelers' }), 'travelers', 'pluralize numeric string other');
eq(A2UI_FN.pluralize({ value: '0', zero: 'none', one: 'traveler', other: 'travelers' }), 'none', 'pluralize numeric string zero');
eq(A2UI_FN.formatCurrency({ value: 1234.5, currency: 'USD' }), '$1,234.50', 'formatCurrency');
eq(A2UI_FN.pluralize({ value: 1, one: 'item', other: 'items' }), 'item', 'pluralize one');
eq(A2UI_FN.pluralize({ value: 3, one: 'item', other: 'items' }), 'items', 'pluralize other');
eq(A2UI_FN.pluralize({ value: 0, zero: 'nothing', other: 'items' }), 'nothing', 'pluralize zero');

// formatString interpolation
eq(a2uiInterpolate('Hello ${/user/name}!', S), 'Hello Ada!', 'interpolate path');
eq(a2uiInterpolate('no holes', S), 'no holes', 'interpolate literal');
eq(a2uiInterpolate('\\${/user/name}', S), '${/user/name}', 'interpolate escaped marker');
eq(a2uiInterpolate('Today is ${formatDate(value: ${/now}, format: \'EEEE, MMMM d\')}.', S),
   'Today is Monday, December 15.', 'interpolate nested function');
eq(a2uiInterpolate('${formatCurrency(value: /cart/total, currency: \'USD\')}', S), '$1,234.50', 'interpolate call with path arg');
eq(a2uiInterpolate('${/missing/key}', S), '', 'interpolate missing path');
eq(a2uiInterpolate('${unclosed', S), '${unclosed', 'interpolate unclosed renders literally');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'interpolate unclosed is an EXPRESSION_ERROR');
eq(a2uiInterpolate('${formatNumber(value: 5, decimals: 1)}', S), '5.0', 'interpolate numeric literal arg');
eq(a2uiInterpolate('a${\'lit\'}b', S), 'alitb', 'interpolate string literal');
// number literals: exponent, leading point, leading plus, trailing point
for (const [expr, want] of [
  ['1e5', '100000'], ['1.5e-3', '0.0015'], ['2.5E+4', '25000'], ['.5', '0.5'], ['-.5', '-0.5'], ['+.5', '0.5'],
  ['+1', '1'], ['.5e2', '50'], ['-.5E-1', '-0.05'], ['1.', '1'], ['-42.', '-42'], ['007', '7'], ['-0', '0'],
  ['9007199254740991', '9007199254740991'], ['1e308', '1e+308'], ['1e-999', '0'],
]) {
  eq(a2uiInterpolate('${' + expr + '}', S), want, 'interpolate number literal ' + expr);
}
eq(a2uiInterpolate('${formatNumber(value: -1.5e2, decimals: 1)} ${formatNumber(value: .25, decimals: 2)}', S), '-150.0 0.25', 'interpolate number literal arguments');
eq(a2uiParseExpr('1e5', 0), 100000, 'parseExpr exponent literal');
// a dot, sign or keyword that does not start a number stays a path
eq(a2uiParseExpr('.foo', 0), { '@path': '.foo' }, 'parseExpr leading-dot path');
eq(a2uiParseExpr('-.', 0), { '@path': '-.' }, 'parseExpr sign and dot is a path');
eq(a2uiParseExpr('-a', 0), { '@path': '-a' }, 'parseExpr hyphen before a letter is a path');
eq(a2uiParseExpr('a-1', 0), { '@path': 'a-1' }, 'parseExpr hyphen inside a path');
eq(a2uiParseExpr('.e5', 0), { '@path': '.e5' }, 'parseExpr dot before an exponent letter is a path');
eq(a2uiParseExpr('/items/.5', 0), { '@path': '/items/.5' }, 'parseExpr dot-digit inside a path');
eq(a2uiParseExpr('trueish', 0), { '@path': 'trueish' }, 'parseExpr keyword prefix is a path');
eq(a2uiParseExpr('nullß', 0), { '@path': 'nullß' }, 'parseExpr keyword followed by a non-ASCII letter is a path');
// non-ASCII path segments and names
eq(a2uiParseExpr('/użytkownik/größe', 0), { '@path': '/użytkownik/größe' }, 'parseExpr non-ASCII path');
eq(a2uiParseExpr('/a/\u{301}b/gru\u{308}ße/𠮷.\u{301}c', 0), { '@path': '/a/\u{301}b/gru\u{308}ße/𠮷.\u{301}c' }, 'parseExpr combining marks and supplementary plane in a path');
eq(a2uiParseExpr('größe(wartość: 1, 値: 2)', 0), { '@call': 'größe', args: { wartość: 1, 値: 2 } }, 'parseExpr non-ASCII function and argument names');
eq(a2uiParseExpr('𠮷(𠮷: 1)', 0), { '@call': '𠮷', args: { '𠮷': 1 } }, 'parseExpr supplementary-plane names');
eq(a2uiParseExpr('_fn(_arg: 1, a\u{301}: 2)', 0), { '@call': '_fn', args: { _arg: 1, 'a\u{301}': 2 } }, 'parseExpr underscore and combining names');
eq(a2uiParseExpr('add(a: 1, b: 2,)', 0), { '@call': 'add', args: { a: 1, b: 2 } }, 'parseExpr trailing comma');
eq(a2uiParseExpr('format(value: /amount, suffix: \' USD\')', 0),
  { '@call': 'format', args: { value: { '@path': '/amount' }, suffix: ' USD' } }, 'parseExpr bare path argument');
{
  const wide = { root: { 'użytkownik': { 'größe': 'big' } }, local: null };
  eq(a2uiInterpolate('${/użytkownik/größe}', wide), 'big', 'interpolate non-ASCII path');
  A2UI_FN['größe'] = ({ wartość }) => 'w' + wartość;
  eq(a2uiInterpolate('${größe(wartość: 7)}', S), 'w7', 'interpolate non-ASCII function and argument');
  delete A2UI_FN['größe'];
  eq(a2uiDrainErrors().length, 0, 'grammar cases report no errors');
}
// a template the parser rejects renders as its own text and reports an EXPRESSION_ERROR
for (const template of [
  '${1.2.3}', '${1e}', '${1e+}', '${1E-}', '${.5.5}', '${-.5e}', '${.5e+}', '${2e308}', '${-1e999}', '${-1x}',
  '${a½}', '${a🚀}', '${true½}', '${true false}', '${a b}',
  '${add(½: 1)}', '${add(: 1)}', '${add(a 1)}', '${add(1: 2)}', '${add(0a: 1)}', '${f(1)}', '${add(a: 1, b: 2}',
  '${/foo()}', '${foo-bar()}', '${foo.bar()}', '${\u{660}foo()}',
  'hello ${world',
]) {
  eq(a2uiInterpolate(template, S), template, 'interpolate renders a rejected template as written: ' + template);
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'interpolate reports a rejected template: ' + template);
}

// ValueRef resolution
eq(a2uiResolveValue({ '@path': '/user/name' }, S), 'Ada', 'resolve path');
eq(a2uiResolveValue({ '@call': 'required', args: { value: { '@path': '/user/name' } } }, S), true, 'resolve nested call');
eq(a2uiResolveValue({ '@call': 'nosuchfn', args: {} }, S), undefined, 'resolve unknown fn');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'unknown fn is an EXPRESSION_ERROR');
eq(a2uiResolveValue({ '@call': 'constructor', args: {} }, S), undefined, 'inherited object keys are not functions');
eq(a2uiDrainErrors().length, 1, 'inherited key reported as unknown');
// a catalog function called without one of its required arguments
for (const [name, args] of [
  ['required', {}], ['regex', { value: 'x' }], ['regex', { pattern: 'x' }], ['length', { min: 1 }], ['numeric', {}], ['email', {}],
  ['formatString', {}], ['formatNumber', { decimals: 1 }], ['formatCurrency', { value: 1 }], ['formatCurrency', { currency: 'USD' }],
  ['formatDate', { value: '2026-01-01' }], ['formatDate', { format: 'yyyy' }], ['pluralize', { value: 1, one: 'a' }],
  ['pluralize', { other: 'b' }], ['openUrl', {}], ['and', {}], ['or', {}], ['not', {}],
]) {
  eq(a2uiResolveValue({ '@call': name, args }, S), undefined, name + ' without a required argument resolves to undefined');
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], name + ' without a required argument is an EXPRESSION_ERROR');
}
eq(a2uiResolveValue({ '@call': 'required' }, S), undefined, 'a call with no args object is missing its arguments');
eq(a2uiDrainErrors().length, 1, 'a call with no args object is reported');
eq(a2uiResolveValue({ '@call': 'required', args: { value: { '@path': '/unset' } } }, S), false, 'an unset binding is present, not missing');
eq(a2uiResolveValue({ '@call': 'required', args: { value: null } }, S), false, 'an explicit null is present, not missing');
eq(a2uiDrainErrors().length, 0, 'present arguments report no error');
eq(a2uiResolveValue('plain', S), 'plain', 'resolve literal');
eq(a2uiPathOf({ '@path': '/a' }), '/a', 'pathOf absolute');
eq(a2uiPathOf({ '@path': 'rel' }), null, 'pathOf relative is not writable');
eq(a2uiPathOf({ path: '/a' }), null, 'pathOf plain path is not a binding');
eq(a2uiResolveValue({ path: '/user/name' }, S), { path: '/user/name' }, 'plain {path} stays literal');
eq(a2uiResolveValue({ call: 'required', args: {} }, S), { call: 'required', args: {} }, 'plain {call} stays literal');
eq(a2uiResolveValue({ '@@type': 'x', n: { '@@a': 1 } }, S), { '@type': 'x', n: { '@a': 1 } }, '@@ key unescapes recursively');
eq(a2uiResolveValue({ '@bogus': 1 }, S), undefined, 'unknown @ key resolves to undefined');
eq(a2uiResolveValue({ '@': 1 }, S), undefined, 'bare @ key resolves to undefined');

// collection scope
{
  const rowScope = { root: model, local: model.items[1], index: 1 };
  eq(a2uiResolveValue({ '@path': 'name' }, rowScope), 'Banana', 'relative path in row scope');
  eq(a2uiResolveValue({ '@path': '/user/name' }, rowScope), 'Ada', 'absolute path still global in row scope');
  eq(a2uiResolveValue({ '@call': '@index', args: { offset: 1 } }, rowScope), 2, '@index with offset');
  eq(a2uiResolveValue({ '@call': '@index', args: {} }, rowScope), 1, '@index bare');
  eq(a2uiInterpolate('${@index(offset: 1)}. ${name}', rowScope), '2. Banana', 'interpolate in row scope');
  const scalarScope = { root: model, local: 'apple', index: 0 };
  eq(a2uiResolveValue({ '@path': '' }, scalarScope), 'apple', 'scalar row binds via the empty relative path');
  eq(a2uiResolveValue({ '@path': '/' }, scalarScope), model, '"/" is the data-model root inside a row');
  eq(a2uiResolveValue({ '@path': '.' }, scalarScope), undefined, '"." has no meaning');
  eq(a2uiResolveValue({ '@path': './name' }, rowScope), undefined, '"./x" has no meaning');
  eq(a2uiPathOf({ '@path': '' }, { root: model, local: 'apple', modelPath: '/cart/items/0' }), '/cart/items/0', 'pathOf empty path is the item');
  eq(a2uiPathOf({ '@path': '/' }, { root: model, local: 'apple', modelPath: '/cart/items/0' }), '/', 'pathOf "/" is the root');
  eq(a2uiPathOf({ '@path': 'name' }, { root: model, local: {}, modelPath: '/items/1' }), '/items/1/name', 'pathOf relative joins the item path');
  eq(a2uiDrainErrors().length, 0, 'path cases report no errors');

  // @index outside a template is an error, not 0.
  eq(a2uiResolveValue({ '@call': '@index', args: {} }, S), undefined, '@index outside a template');
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], '@index outside a template is an EXPRESSION_ERROR');
}

const hostBlocked = [
  'https://cdn.example.com:0443/a.png', 'https://cdn.example.com:/a.png', 'https://cdn.example.com:65536/a.png', 'https://cdn.example.com:SECRET/a.png',
  'https://cdn.example.com:\u{661}/a.png', 'https://[::1]:/a.png', 'https://[::1]:0443/a.png',
  'https://ex<ample.com/a.png', 'https://ex|ample.com/a.png', 'https://ex>ample.com/a.png', 'https://ex^ample.com/a.png',
  'https://ex%ZZample.com/a.png', 'https://ex%2.com/a.png', 'https://example%00.com/a.png', 'https://example%20.com/a.png',
  'https://cdn.example.com%2F.evil.example/a.png', 'https://cdn.example.com%40evil.example/a.png', 'https://evil.example%23.cdn.example.com/a.png',
  'https://evil.example%3F.cdn.example.com/a.png', 'https://a%3Ab.example.com/a.png', 'https://a%25b.example.com/a.png', 'https://a%5Cb.example.com/a.png',
  'https://[:::1]/a.png', 'https://[fe80::1%25eth0]/a.png', 'https://%5B::1%5D/a.png', 'https://[::1/a.png', 'https://[1:2:3:4:5:6:7:8:9]/a.png',
  'https://[g::1]/a.png', 'https://[1::2::3]/a.png', 'https://[]/a.png',
  'https://.example.com/a.png', 'https://a..b.example.com/a.png', 'https://example.com../a.png', 'https://./a.png', 'https://../a.png',
  'https://127.1/a.png', 'https://0x7f.0.0.1/a.png', 'https://0177.0.0.1/a.png', 'https://08.0.0.1/a.png', 'https://2130706433/a.png',
  'https://256.0.0.1/a.png', 'https://1.2.3.4.5/a.png', 'https://foo.0x10/a.png', 'https://foo.0X10/a.png', 'https://example.123/page',
  'https://127.1./a.png', 'https://127%2E1/a.png', 'https://%31%32%37.1/a.png', 'https://0x/a.png', 'https://1.2.3.04/a.png',
  'https://good.example@127.1:443/a.png', 'https://u@x:p@127.1/a.png', 'https://u@x:p@fa%C3%9F.de/a.png',
  'https://fa\u{df}.de/a.png', 'https://b%C3%BCcher.example/page', 'https://\u{ff11}\u{ff12}\u{ff17}.\u{ff11}/a.png',
  'https://127\u{ff0e}1/a.png', 'https://127\u{3002}1/a.png', 'https://127.1\u{ad}/a.png',
];
const hostAllowed = [
  'https://cdn.example.com:0/a.png', 'https://cdn.example.com:443/a.png', 'https://cdn.example.com:65535/a.png', 'https://127.0.0.1/a.png',
  'https://10.0.0.255:8080/page', 'https://127.0.0.1./a.png', 'https://a.1b/a.png', 'https://[::1]:8080/a.png', 'https://[::ffff:127.0.0.1]/a.png',
  'https://[0:0::1]/a.png', 'https://fass%2Ede/a.png', 'https://xn--fa-hia.de/a.png', 'https://my-host_1.example.com/a.png',
  'https://example.com./a.png', 'https://1abc.example.com/a.png',
];

// openUrl: activation-gated + scheme allowlist
eq(A2UI_FN.openUrl({ url: 'https://example.com' }), undefined, 'openUrl without activation returns void');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'openUrl from a passive binding is an EXPRESSION_ERROR');
eq(opened.length, 0, 'openUrl blocked without user activation');
a2uiWithActivation(() => A2UI_FN.openUrl({ url: 'https://example.com' }));
eq(opened, ['https://example.com'], 'openUrl opens under activation');
a2uiWithActivation(() => A2UI_FN.openUrl({ url: 'javascript:alert(1)' }));
eq(opened.length, 1, 'openUrl rejects javascript: scheme');
a2uiWithActivation(() => A2UI_FN.openUrl({ url: 'data:text/html,x' }));
eq(opened.length, 1, 'openUrl rejects data: scheme');
eq(a2uiDrainErrors().map(e => e.code), ['URL_BLOCKED', 'URL_BLOCKED'], 'openUrl reports each blocked URL as URL_BLOCKED');
{
  opened.length = 0;
  const open = url => a2uiWithActivation(() => A2UI_FN.openUrl({ url }));
  for (const url of [
    ...hostAllowed,
    'https://example.com', 'http://example.com/a?b=c#d', 'HTTPS://EXAMPLE.COM/x', 'https://example.com:8443/p', 'https://[::1]:8080/p',
    'mailto:help@example.com', 'MAILTO:help@example.com', 'tel:+1-555-0100',
  ]) {
    open(url);
    eq(opened[opened.length - 1], url, 'openUrl opens ' + url);
  }
  eq(a2uiDrainErrors().length, 0, 'allowed URLs report no error');
  // the redacted forms of url_security_policy.yaml (url_redact)
  for (const [url, shown] of [
  ["https://cdn.example.com/a.png?token=SECRET#frag", "https://cdn.example.com"],
  ["https://user:SECRET@cdn.example.com:8443/x", "https:"],
  ["https://cdn.example.com:443/x", "https://cdn.example.com"],
  ["https://cdn.example.com:80/x", "https://cdn.example.com:80"],
  ["https://example.com:0/a", "https://example.com:0"],
  ["http://cdn.example.com:80/x", "http://cdn.example.com"],
  ["http://cdn.example.com:443/x", "http://cdn.example.com:443"],
  ["https://[::ffff:127.0.0.1]/a.png?secret=1", "https://[::ffff:7f00:1]"],
  ["https://CDN.Example.COM/x", "https://cdn.example.com"],
  ["https://example.com./x", "https://example.com"],
  ["HTTPS://CDN.Example.COM/x", "https://cdn.example.com"],
  ["https://cdn.example.com:SECRET/x", "https:"],
  ["https://fass%2Ede/x", "https://fass.de"],
  ["http://[0:0::1]:8080/x", "http://[::1]:8080"],
  ["http://127.1/x", "http:"],
  ['https://fa\u{df}.de/x', "https:"],
  ['https://exa\tmple.com/x', "https:"],
  ['https://cdn.example.com/a\tb', "https:"],
  ["https://cdn.example.com:/x", "https:"],
  ["https://cdn.example.com:0443/x", "https:"],
  ["https://cdn.example.com:65536/x", "https:"],
  ["https:evil.example/SECRET", "https:"],
  ["data:image/png;base64,SECRET", "data:image/png"],
  ["DATA:IMAGE/PNG;base64,SECRET", "data:image/png"],
  ["data:image/png;charset=SECRET,x", "data:image/png"],
  ["data:image/svg+xml#SECRET,x", "data:"],
  ['data:image/png;base64,a\nb', "data:"],
  ["data:,SECRET", "data:"],
  ["data:SECRET", "data:"],
  ["javascript:alert('SECRET')", "javascript:"],
  ["JaVaScRiPt:alert(1)", "javascript:"],
  ["mailto:SECRET@example.com", "mailto:"],
  ["tel:+1555SECRET", "tel:"],
  ["FILE:///etc/SECRET", "file:"],
  ["blob:https://cdn.example.com/SECRET", "blob:"],
  ["ftp://files.example.com/SECRET", "ftp:"],
  ["vbscript:msgbox(SECRET)", "vbscript:"],
  ["intent://SECRET/#Intent;scheme=zxing;end", "other:"],
  ["sk-live-SECRET:rest", "other:"],
  ["/path?x=SECRET", "relative"],
  ["//evil.example/SECRET", "relative"],
  [" https://evil.example/SECRET", "relative"],
  ["", "relative"],
  ]) {
    eq(a2uiRedactUrl(url), shown, 'redacts ' + JSON.stringify(url));
  }
  opened.length = 0;
  for (const url of [
    ...hostBlocked,
    'javascript:alert(1)', 'JaVaScRiPt:alert(1)', 'vbscript:msgbox(1)', 'data:text/html,x', 'file:///etc/passwd', 'blob:https://example.com/0b6e',
    'ftp://files.example.com/a', 'intent://scan/#Intent;scheme=zxing;end', 'a:b', '/help', 'help', './a:b', '//evil.example/page',
    'https:evil.example', 'https:/evil.example', 'http:evil.example', 'https:///evil.example/a', 'https://:8080/a', 'https://',
    'https://user@example.com', 'https://user:pw@example.com/', 'https://good.example@evil.example/a',
    ' https://example.com', 'https://example.com ', 'https://example.com/a b', 'https://example.com/a\nb', 'ht\ttps://evil.example/',
    'java\tscript:alert(1)', 'https://example.com\\@evil.example', 'https:\\\\evil.example', '/\\evil.example',
    'https://example.com/a\u{200b}b', 'https://example.com/\u{202e}a', '\u{feff}https://example.com', '\u{a0}https://example.com',
    '\u{85}https://example.com', 'https://example.com/a\u{7f}', '\x01https://example.com', 'mailto:a@b.c\n', 'tel:+1 555', '',
  ]) {
    open(url);
    const errors = a2uiDrainErrors();
    eq(errors.map(e => e.code), ['URL_BLOCKED'], 'openUrl blocks ' + JSON.stringify(url));
    eq(errors.length === 1 && errors[0].message.indexOf('URL_BLOCKED') === 0, true, 'openUrl block message starts with URL_BLOCKED: ' + JSON.stringify(url));
  }
  eq(opened.length, 0, 'openUrl opened nothing for the blocked URLs');
  // The report carries the redacted URL: no userinfo, path, query or fragment.
  for (const [url, shown] of [
    ['https://user:SECRET@cdn.example.com/a?token=SECRET#SECRET', 'https:'],
    ['https://cdn.example.com/a b?token=SECRET', 'https:'],
    ['https:cdn.example.com/SECRET', 'https:'],
    ['javascript:alert(SECRET)', 'javascript:'],
    ['file:///etc/SECRET', 'file:'],
    ['intent://SECRET/#Intent', 'other:'],
    ['/path?x=SECRET', 'relative'],
    ['//evil.example/SECRET', 'relative'],
  ]) {
    open(url);
    const [error] = a2uiDrainErrors();
    eq(error.message, 'URL_BLOCKED: ' + shown, 'openUrl redacts ' + url);
  }
}

// a function that throws: EXECUTION_ERROR from an action, EXPRESSION_ERROR from a binding
A2UI_FN.boom = () => { throw new Error('boom'); };
eq(a2uiResolveValue({ '@call': 'boom', args: {} }, S), undefined, 'throwing fn resolves to undefined');
eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'throwing fn in a binding');
a2uiWithActivation(() => a2uiResolveValue({ '@call': 'boom', args: {} }, S));
eq(a2uiDrainErrors().map(e => e.code), ['EXECUTION_ERROR'], 'throwing fn in an action');
delete A2UI_FN.boom;

// the error list: distinct entries only, drained empty
a2uiReportError('EXPRESSION_ERROR', 'same');
a2uiReportError('EXPRESSION_ERROR', 'same');
a2uiReportError('EXECUTION_ERROR', 'same');
eq(a2uiDrainErrors().length, 2, 'error list keeps distinct entries');
eq(a2uiDrainErrors().length, 0, 'draining empties the list');

// regex dialect: accepted
const rx = (pattern, value) => A2UI_FN.regex({ pattern, value });
eq(rx('^[a-z]+@[a-z]+\\.com$', 'ada@example.com'), true, 'regex spec example 1');
eq(rx('^(?=.*\\d).{8,}$', 'abcdefg1'), true, 'regex spec example 2 (lookahead)');
eq(rx('^(?=.*\\d).{8,}$', 'abcdefgh'), false, 'regex lookahead fails');
eq(rx('\\w+\\s+\\w+', 'hello world'), true, 'regex spec example 3');
eq(rx('^(a|b)*c$', 'ababc'), true, 'regex bounded alternation repeat');
eq(rx('colou?r', 'my color'), true, 'regex search semantics');
eq(rx('^\\u{1F600}$', '\u{1F600}'), true, 'regex \\u{...} escape');
eq(rx('^\\x41\\u0042$', 'AB'), true, 'regex \\x and \\u escapes');
eq(rx('^a.c$', 'a\nc'), false, '"." excludes line terminators');
eq(rx('^abc$', 'abc\n'), false, '"$" does not match before a trailing newline');
eq(rx('^\\d+$', '٣'), false, '\\d is ASCII-only');
eq(rx('^[^\\d]+$', 'abc'), true, 'regex negated class');
eq(rx('^(?:ab){2,3}$', 'ababab'), true, 'regex counted group repeat');
eq(rx('^a{2}b*?$', 'aab'), true, 'regex lazy quantifier');
eq(rx('^a$', 'A'), false, 'regex is case-sensitive');
eq(rx('^a$', 'x'.repeat(5000)), false, 'regex value over 4096 code points does not match');
eq(a2uiDrainErrors().length, 0, 'accepted patterns report no errors');

// regex dialect: not allowed
for (const [pattern, why] of [
  ['(\\w)\\1', 'backreference'],
  ['\\k<n>', 'named backreference'],
  ['(?<=a)b', 'lookbehind'],
  ['(?<!a)b', 'negative lookbehind'],
  ['(?<name>a)', 'named group'],
  ['\\p{L}', 'property escape'],
  ['\\P{L}', 'negated property escape'],
  ['\\cA', 'control escape'],
  ['\\01', 'octal escape'],
  ['(?i)a', 'inline flag'],
  ['a**', 'doubled quantifier'],
  ['*a', 'nothing to repeat'],
  ['(a', 'unclosed group'],
  ['a)', 'unmatched paren'],
  ['[a', 'unclosed class'],
  ['[z-a]', 'reversed range'],
  ['\\q', 'unknown identity escape'],
  ['a{', 'dangling brace'],
  ['(?=a)*', 'quantified lookahead'],
  ['(?=a(?=b))', 'nested lookahead'],
  ['(?!a(?=b))', 'lookahead nested in a negative lookahead'],
  ['x'.repeat(257), 'longer than 256 code points'],
]) {
  eq(rx(pattern, 'x'), false, 'regex rejects ' + why);
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'regex ' + why + ' is an EXPRESSION_ERROR');
}
eq(rx('x'.repeat(256), 'x'.repeat(256)), true, 'regex of exactly 256 code points is fine');
eq(a2uiDrainErrors().length, 0, '256-code-point pattern reports no error');

// regex safety check
for (const [pattern, why] of [
  ['(a+)+$', 'rule 2: repeat above 1 over an unbounded repeat'],
  ['(a*){2}', 'rule 2: counted repeat over an unbounded repeat'],
  ['(a|ab)*c', 'rule 3: alternation branches start alike'],
  ['(?:x|\\w)+', 'rule 3: class overlaps a literal branch'],
  ['\\d+\\s*\\d+', 'rule 4: overlapping repeats around an empty-capable item'],
  ['a*a*', 'rule 4: adjacent overlapping repeats'],
  ['(a+)b*(a+)', 'rule 4: groups of one repeated atom count as that atom'],
]) {
  eq(rx(pattern, 'aaaa'), false, 'regex unsafe: ' + why);
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'regex unsafe is an EXPRESSION_ERROR: ' + why);
}
for (const [pattern, why] of [
  ['(a+)?', 'upper bound 1'],
  ['(a|b)*', 'disjoint branches'],
  ['a+b+', 'disjoint adjacent repeats'],
  ['\\d+\\.\\d+', 'a separator between repeats'],
  ['(\\d{1,3}){1,3}', 'counted bounds are bounded'],
]) {
  rx(pattern, 'aaaa');
  eq(a2uiDrainErrors().length, 0, 'regex safe: ' + why);
}

// the examples a2ui_protocol.md ("The regex function") lists as accepted and as rejected
for (const [pattern, value] of [
  ['^[a-z]+@[a-z]+\\.com$', 'ada@example.com'],
  ['^(?=.*\\d).{8,}$', 'abcdefg1'],
  ['\\w+\\s+\\w+', 'hello world'],
  ['^(?:foo|bar|baz){1,5}$', 'foobar'],
  ['(?:foo|bar|baz){1,5}', 'xfoo'],
  ['^(?:a|ab){11,12}c$', 'aaaaaaaaaaac'],
  ['^(?:a|ab){12}c$', 'aaaaaaaaaaaac'],
  ['^a+a{1,65}b$', 'aaab'],
  ['^.*foo.*bar$', 'xfooybar'],
  ['^(?=.*[A-Z])(?=.*\\d).{8,}$', 'Abcdefg1'],
  ['^\\S+@\\S+\\.\\S+$', 'ada@example.com'],
  ['^(\\d{1,3}\\.){3}\\d{1,3}$', '10.0.0.255'],
]) {
  eq(rx(pattern, value), true, 'regex accepts ' + pattern);
  eq(a2uiDrainErrors().length, 0, 'regex accepts without an error: ' + pattern);
}
for (const pattern of [
  '(a+)+$', '(a?){1000}a{1000}', '(a{1,2})+', '(a|ab)*c', '(a|ab){13}', '\\d+\\s*\\d+', '.*a.*b', '(?=a(?=b))', '(\\w)\\1',
  '(a?)+', '(?:)+', '(?:){65535}', '(a{1,2}){30}', '^(?:a|ab|c){8}$', '^(?:a|ab){11,12}a$', '^a+a{0,65}b$', '^.*a.*a.*a.*b$',
]) {
  eq(rx(pattern, 'aaaa'), false, 'regex rejects ' + pattern);
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'regex rejects with an EXPRESSION_ERROR: ' + pattern);
}

// check results: ValidationResult message wins, severity defaults to error
eq(a2uiCheckFailure({ condition: true, message: 'm' }, S), null, 'check passes on true');
eq(a2uiCheckFailure({ condition: false, message: 'rule' }, S), { message: 'rule', severity: 'error' }, 'false takes the rule message');
eq(a2uiCheckFailure({ condition: { '@path': '/vr' }, message: 'rule' }, { root: { vr: { valid: false, message: 'own', severity: 'warning' } }, local: null }),
  { message: 'own', severity: 'warning' }, 'ValidationResult message and severity win');
eq(a2uiCheckFailure({ condition: { '@path': '/vr' }, message: 'rule' }, { root: { vr: { valid: false } }, local: null }),
  { message: 'rule', severity: 'error' }, 'missing message falls back to the rule, severity to error');
eq(a2uiCheckFailure({ condition: { '@path': '/vr' } }, { root: { vr: { valid: true, severity: 'error' } }, local: null }), null, 'valid result passes');
eq(a2uiCheckFailure({ condition: { '@path': '/vr' }, message: 'r' }, { root: { vr: { valid: false, severity: 'info' } }, local: null }).severity,
  'info', 'info severity is kept');
eq(a2uiCheckFailure({ condition: { '@path': '/vr' }, message: 'r' }, { root: { vr: { valid: false, severity: 'bogus' } }, local: null }).severity,
  'error', 'unknown severity is an error');
eq(a2uiCheckFailure({ '@call': 'required', args: { value: 'x' }, message: 'old form' }, S), { message: 'old form', severity: 'error' }, 'a top-level call is not a condition');
eq(a2uiDrainErrors().length, 0, 'check cases report no errors');
// message precedence (protocol, "DynamicBoolean and CheckRule Coercion")
{
  const call = (name, args) => ({ '@call': name, args });
  const failing = (condition, message) => a2uiCheckFailure(message === undefined ? { condition } : { condition, message }, S);
  eq(failing(call('required', { value: '' }), 'Name needed'), { message: 'Name needed', severity: 'error' }, 'a function condition takes the rule message');
  eq(failing(call('required', { value: '' })), { message: 'This field is required.', severity: 'error' }, 'required default message');
  eq(failing(call('email', { value: 'nope' })).message, 'Please enter a valid email address (e.g. user@example.com).', 'email default message');
  eq(failing(call('regex', { value: 'abc', pattern: '^[0-9]+$' })).message, 'Value does not match required pattern.', 'regex default message');
  eq(failing(call('regex', { value: 'x'.repeat(5000), pattern: '^x+$' })).message, 'Value exceeds the maximum length for pattern matching.', 'regex value cap default message');
  eq(failing(call('length', { value: 'ab', min: 3 })).message, 'Minimum length is 3.', 'length minimum default message');
  eq(failing(call('length', { value: ['a', 'b'], max: 1 })).message, 'Maximum length is 1.', 'length maximum default message');
  eq(failing(call('numeric', { value: 'x' })).message, 'Value must be a valid number.', 'numeric parse default message');
  eq(failing(call('numeric', { value: 5, min: 10 })).message, 'Minimum value is 10.', 'numeric minimum default message');
  eq(failing(call('numeric', { value: 50, max: 10 })).message, 'Maximum value is 10.', 'numeric maximum default message');
  eq(failing(call('required', { value: { '@path': '/user/name' } }, 'x')), null, 'a passing function condition has no failure');
  eq(failing(call('and', { values: [true, false] })), { message: 'Validation failed', severity: 'error' }, 'a function without its own message falls back');
  eq(failing(call('and', { values: [true, false] }), 'Both needed'), { message: 'Both needed', severity: 'error' }, 'rule message beats the fallback');
  const flag = { root: { flag: false, vr: { valid: false } }, local: null };
  eq(a2uiCheckFailure({ condition: { '@path': '/flag' }, message: 'rule' }, flag), { message: 'rule', severity: 'error' }, 'a path to false takes the rule message');
  eq(a2uiCheckFailure({ condition: { '@path': '/vr' } }, flag), { message: 'Validation failed', severity: 'error' }, 'a path with no message anywhere falls back');
  eq(a2uiDrainErrors().length, 0, 'check message cases report no errors');
  // a condition that throws or reports an error shows that error when the rule has no message
  const unsafe = call('regex', { value: 'x', pattern: '(a+)+$' });
  const unsafeFailure = failing(unsafe);
  eq(unsafeFailure.message.indexOf('regex pattern rejected: unsafe pattern') === 0 && unsafeFailure.severity, 'error', 'an unsafe regex shows its error as the check message');
  eq(a2uiDrainErrors().map(e => e.code), ['EXPRESSION_ERROR'], 'the unsafe regex is still reported');
  eq(failing(unsafe, 'Bad format'), { message: 'Bad format', severity: 'error' }, 'the rule message beats the error message');
  a2uiDrainErrors();
  eq(failing(call('and', { values: [true] })).message, 'and requires at least 2 values.', 'a logic error shows its message');
  a2uiDrainErrors();
  A2UI_FN.boom = () => { throw new Error('boom'); };
  eq(failing(call('boom', {})).message, 'Function "boom" failed: boom', 'a throwing function shows its message');
  eq(failing(call('boom', {}), 'Rule says').message, 'Rule says', 'a throwing function with a rule message');
  delete A2UI_FN.boom;
  a2uiDrainErrors();
  eq(failing(call('required', { value: '' })).message, 'This field is required.', 'a failing check without an error keeps the default message');
  eq(a2uiDrainErrors().length, 0, 'error message cases leave nothing pending');
}

// catalog enum mapping: only catalog values reach CSS
eq(a2uiFlex('spaceBetween', 'start'), 'space-between', 'flex maps a catalog value');
eq(a2uiFlex(undefined, 'start'), 'flex-start', 'flex absent takes the catalog default');
eq(a2uiFlex('red; x: y', 'stretch'), 'stretch', 'flex rejects a raw value');
eq(a2uiFlex('constructor', 'stretch'), 'stretch', 'flex rejects an inherited key');
eq(a2uiPick('header', ['icon', 'header'], 'icon'), 'header', 'pick keeps a catalog value');
eq(a2uiPick('x" onerror="', ['icon', 'header'], 'icon'), 'icon', 'pick drops a raw value');
eq(a2uiInstanceKey({ id: 't' }, null), 't', 'instance key outside a template');
eq(a2uiInstanceKey({ id: 't' }, { rowKey: '/rows/1' }), 't#/rows/1', 'instance key per template row');

// media URLs
const warned = [];
const realWarn = console.warn;
console.warn = message => warned.push(message);
eq(a2uiMediaUrl('https://x.test/a.png?v=1#f'), 'https://x.test/a.png?v=1#f', 'media url keeps an http(s) URL as written');
eq(a2uiMediaUrl('HTTP://X.TEST:8080/a.png'), 'HTTP://X.TEST:8080/a.png', 'media url scheme and host are case-insensitive');
eq(warned.length, 0, 'an allowed media url logs nothing');
for (const url of [
  '  https://x.test/a.png\n', 'https://x.test/a.png ', ' https://x.test/a.png', 'ht\ttps://x.test/a', 'https://x.test/a b.png',
  'https://x.test/a\nb.png', 'https://x.test/a\u{200b}.png', 'https://x.test/\u{202e}a.png', '\u{feff}https://x.test/a.png',
  '\u{a0}https://x.test/a.png', '\u{85}https://x.test/a.png', 'https://x.test/a.png\u{9f}', 'https://x.test/a.png\x7f',
  'https://x.test\\@evil.example/a.png', 'https:\\\\evil.example/a.png', '/\\evil.example/a.png',
  'https://user@x.test/a.png', 'https://user:pw@x.test/a.png', 'https://good.example@evil.example/a.png',
  'https:x.test', 'https:/x.test', 'https:///x.test/a.png', 'https://:8080/a.png', 'http://',
  'data:image/png;base64,iVBORw0KGgo=', 'images/a.png', '/images/a.png', '../a.png', '//x.test/a.png',
  'javascript:alert(1)', 'file:///etc/passwd', 'blob:https://x.test/1', 'ftp://x.test/a.png',
]) {
  warned.length = 0;
  eq(a2uiMediaUrl(url), '', 'media url blocks ' + JSON.stringify(url));
  eq(warned.length === 1 && warned[0].indexOf('URL_BLOCKED') === 0, true, 'media url logs a URL_BLOCKED warning for ' + JSON.stringify(url));
}
eq(a2uiDrainErrors().length, 0, 'a blocked media url reports nothing to the agent');
warned.length = 0;
a2uiMediaUrl('https://user:SECRET@x.test/a.png?token=SECRET#SECRET');
a2uiMediaUrl('https://x.test/a b.png?token=SECRET');
a2uiMediaUrl('/images/SECRET.png?token=SECRET');
eq(warned, ['URL_BLOCKED media https:', 'URL_BLOCKED media https:', 'URL_BLOCKED media relative'], 'media url warning carries only the redacted URL');
warned.length = 0;
for (const url of hostAllowed) {
  warned.length = 0;
  eq(a2uiMediaUrl(url), url, 'media url allows ' + url);
  eq(warned.length, 0, 'media url logs nothing for ' + url);
}
for (const url of hostBlocked) {
  warned.length = 0;
  eq(a2uiMediaUrl(url), '', 'media url blocks ' + JSON.stringify(url));
  eq(warned.length === 1 && warned[0].indexOf('URL_BLOCKED') === 0, true, 'media url logs a URL_BLOCKED warning for ' + JSON.stringify(url));
}
warned.length = 0;
eq(a2uiMediaUrl(undefined), '', 'media url absent is empty');
eq(a2uiMediaUrl(''), '', 'media url empty is empty');
eq(warned.length, 0, 'an absent or empty media url logs nothing');
eq(a2uiMediaUrl('https:///path'), '', 'media url needs a host');
eq(a2uiMediaUrl('javascript:alert(1)'), '', 'media url rejects javascript:');
eq(a2uiMediaUrl('//x.test/a'), '', 'media url rejects a protocol-relative url');
eq(a2uiMediaUrl('   '), '', 'media url rejects an empty result');
console.warn = realWarn;

// icons: every catalog name has a path
eq(Object.keys(A2UI_ICON_PATHS).length, 59, 'icon path per catalog name');
eq(Object.values(A2UI_ICON_PATHS).every(d => /^[Mm]/.test(d)), true, 'icon paths are path data');
eq(a2uiIconPath('accountCircle') !== null, true, 'icon lookup finds a catalog name');
eq(a2uiIconPath('constructor'), null, 'icon lookup ignores inherited keys');

// DateTimeInput: ISO 8601 both ways
eq(a2uiIsoToInput('2025-12-15', true, false), '2025-12-15', 'iso date to input');
eq(a2uiIsoToInput('2025-12-15T09:30:00Z', true, false), '2025-12-15', 'iso datetime read as date');
eq(a2uiIsoToInput('09:30:00', false, true), '09:30', 'iso time to input');
eq(a2uiIsoToInput('2025-12-15T09:30:00', true, true), '2025-12-15T09:30', 'zoneless iso datetime to input');
eq(a2uiIsoToInput('2025-12-15', true, true), '2025-12-15T00:00', 'date-only iso in a datetime input');
eq(a2uiIsoToInput('nope', true, true), '', 'unparseable iso is empty');
eq(a2uiInputToIso('2025-12-15', true, false), '2025-12-15', 'input date to iso');
eq(a2uiInputToIso('09:30', false, true), '09:30:00', 'input time to iso');
eq(a2uiInputToIso('', true, true), '', 'empty input to iso');
{
  const local = a2uiIsoToInput('2025-12-15T14:30:00Z', true, true);
  eq(a2uiInputToIso(local, true, true), '2025-12-15T14:30:00Z', 'datetime round-trips through local time');
}

// toStr
eq(a2uiToStr(null), '', 'toStr null');
eq(a2uiToStr(['a', 'b']), '["a","b"]', 'toStr array is compact JSON');
eq(a2uiToStr([1, [2, null]]), '[1,[2,null]]', 'toStr nested array');
eq(a2uiToStr({ text: 'hi' }), '{"text":"hi"}', 'toStr object is compact JSON, not its text');
eq(a2uiToStr({ label: 'L', title: 'T', name: 'N', value: 'V', content: 'C' }), '{"label":"L","title":"T","name":"N","value":"V","content":"C"}', 'toStr object does not drill into fields');
eq(a2uiToStr(0), '0', 'toStr zero');
eq(a2uiToStr(false), 'false', 'toStr false');
eq(a2uiInterpolate('${/cart/items} ${/user}', S), '["apple","pear"] {"name":"Ada","email":"ada@example.com"}', 'interpolate arrays and objects as JSON');
eq(a2uiToStr('line\\nbreak'), 'line\\nbreak', 'toStr preserves literal backslash sequences');

// markdown
eq(a2uiRenderMarkdown('### Head').indexOf('<h3>Head</h3>') >= 0, true, 'markdown heading');
eq(a2uiRenderMarkdown('<img src=x onerror=1>').indexOf('<img') < 0, true, 'markdown escapes html');
eq(a2uiRenderMarkdown('see `__init__ *a* [x](https://a.test)` **b**'), '<p>see <code class="a2ui-md-code">__init__ *a* [x](https://a.test)</code> <strong>b</strong></p>', 'markdown leaves inline code alone');
eq(a2uiRenderMarkdown('**bold**').indexOf('<strong>bold</strong>') >= 0, true, 'markdown bold');
eq(a2uiRenderMarkdown('1. a\n\n2. b').indexOf('<ol start="2"><li>b</li></ol>') >= 0, true, 'markdown loose list keeps numbering');

if (failures) { console.log(failures + ' FAILURES'); process.exit(1); }
console.log('a2ui core: all assertions passed');
