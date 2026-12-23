//! Page-to-markdown walker for "copy page as markdown". Installed into the
//! tab on demand; `window.__octowebMarkdown()` returns the main content as
//! markdown with the title and URL on top. Navigation chrome, scripts, and
//! forms are skipped; links come out absolute.

pub const INSTALL: &str = r#"window.__octowebMarkdown = window.__octowebMarkdown || function() {
  var SKIP = {SCRIPT:1,STYLE:1,NOSCRIPT:1,TEMPLATE:1,SVG:1,NAV:1,HEADER:1,FOOTER:1,ASIDE:1,IFRAME:1,BUTTON:1,FORM:1,INPUT:1,SELECT:1,TEXTAREA:1,CANVAS:1};
  var root = document.querySelector('main, article, [role=main]') || document.body;
  var INLINE = {A:1,ABBR:1,B:1,BDI:1,BDO:1,BR:1,CITE:1,CODE:1,DEL:1,DFN:1,EM:1,FONT:1,I:1,IMG:1,INS:1,KBD:1,MARK:1,Q:1,S:1,SAMP:1,SMALL:1,SPAN:1,STRONG:1,SUB:1,SUP:1,TIME:1,U:1,VAR:1,WBR:1};
  // A link around a whole card holds blocks, and is read as one. So is a label
  // laid out as a box of its own, which often has no space beside it.
  function flows(el) {
    return INLINE[el.tagName] && /^(inline|contents)/.test(getComputedStyle(el).display) && !el.querySelector('address,article,blockquote,div,dl,figure,h1,h2,h3,h4,h5,h6,hr,ol,p,pre,section,table,ul');
  }
  function inline(node) {
    var out = '';
    node.childNodes.forEach(function(c) {
      if (c.nodeType === 3) { out += c.nodeValue.replace(/\s+/g, ' '); return; }
      if (c.nodeType !== 1) return;
      var t = c.tagName;
      if (SKIP[t]) return;
      if (t === 'BR') { out += '\n'; return; }
      if (t === 'IMG') { var a = c.getAttribute('alt'); out += a ? '![' + a + '](' + c.src + ')' : ''; return; }
      if (t === 'A' && c.href && !/^javascript:/i.test(c.href)) { var l = inline(c).trim(); out += l ? '[' + l + '](' + c.href + ')' : ''; return; }
      if (t === 'STRONG' || t === 'B') { var b = inline(c).trim(); out += b ? '**' + b + '**' : ''; return; }
      if (t === 'EM' || t === 'I') { var e = inline(c).trim(); out += e ? '*' + e + '*' : ''; return; }
      if (t === 'CODE') { out += '`' + c.textContent + '`'; return; }
      out += inline(c);
    });
    return out;
  }
  var lines = [];
  function list(node, ordered, depth) {
    var i = 0;
    node.childNodes.forEach(function(li) {
      if (li.nodeType !== 1 || li.tagName !== 'LI') return;
      i++;
      var text = '', nested = [];
      li.childNodes.forEach(function(x) {
        if (x.nodeType === 1 && (x.tagName === 'UL' || x.tagName === 'OL')) nested.push(x);
        else if (x.nodeType === 3) text += x.nodeValue;
        else if (x.nodeType === 1 && !SKIP[x.tagName]) text += inline({ childNodes: [x] });
      });
      lines.push('  '.repeat(depth) + (ordered ? i + '. ' : '- ') + text.replace(/\s+/g, ' ').trim());
      nested.forEach(function(n) { list(n, n.tagName === 'OL', depth + 1); });
    });
  }
  function block(node) {
    // Text and the links and emphasis in it make one paragraph.
    var flow = [];
    function flush() {
      var s = inline({ childNodes: flow }).trim();
      if (s) lines.push(s, '');
      flow = [];
    }
    node.childNodes.forEach(function(c) {
      if (c.nodeType === 3) { flow.push(c); return; }
      if (c.nodeType !== 1) return;
      var t = c.tagName;
      if (SKIP[t]) return;
      if (flows(c)) { flow.push(c); return; }
      flush();
      if (/^H[1-6]$/.test(t)) { lines.push('#'.repeat(+t[1]) + ' ' + inline(c).trim(), ''); return; }
      if (t === 'P') { var p = inline(c).trim(); if (p) lines.push(p, ''); return; }
      if (t === 'PRE') { lines.push('```', c.textContent.replace(/\n$/, ''), '```', ''); return; }
      if (t === 'BLOCKQUOTE') { var q = inline(c).trim(); if (q) lines.push(q.split('\n').map(function(l) { return '> ' + l; }).join('\n'), ''); return; }
      if (t === 'HR') { lines.push('---', ''); return; }
      if (t === 'UL' || t === 'OL') { list(c, t === 'OL', 0); lines.push(''); return; }
      if (t === 'TABLE') {
        var rows = [];
        c.querySelectorAll('tr').forEach(function(tr) {
          var cells = [];
          tr.querySelectorAll('th,td').forEach(function(td) { cells.push(inline(td).replace(/\s+/g, ' ').trim().replace(/\|/g, '\\|')); });
          if (cells.length) rows.push('| ' + cells.join(' | ') + ' |');
        });
        if (rows.length) {
          lines.push(rows[0], '|' + rows[0].split('|').slice(1, -1).map(function() { return ' --- '; }).join('|') + '|');
          rows.slice(1).forEach(function(r) { lines.push(r); });
          lines.push('');
        }
        return;
      }
      block(c);
    });
    flush();
  }
  block(root);
  var body = lines.join('\n').replace(/\n{3,}/g, '\n\n').trim();
  return '# ' + (document.title || location.href) + '\n\n<' + location.href + '>\n\n' + body + '\n';
};"#;

#[cfg(test)]
mod tests {
	/// Just enough of a document to walk.
	const DOM: &str = r##"
const el = (tag, props, ...kids) => {
  const node = Object.assign({ nodeType: 1, tagName: tag, getAttribute: k => (props || {})[k] || null }, props);
  node.childNodes = kids.map(k => typeof k === 'string' ? { nodeType: 3, nodeValue: k } : k);
  const all = n => n.childNodes.flatMap(k => k.nodeType === 1 ? [k, ...all(k)] : []);
  node.querySelectorAll = sel => all(node).filter(n => sel.split(',').includes(n.tagName.toLowerCase()));
  node.querySelector = sel => node.querySelectorAll(sel)[0] || null;
  Object.defineProperty(node, 'textContent', { get: () => node.childNodes.map(k => k.nodeValue ?? k.textContent).join('') });
  return node;
};
let root;
const getComputedStyle = node => ({ display: node.display || 'inline' });
const window = {}, location = { href: 'https://a.test/' };
const document = { title: 'T', querySelector: () => root };
const check = (name, want, ...kids) => {
  root = el('MAIN', {}, ...kids);
  const got = window.__octowebMarkdown().split('\n\n').slice(2).join('\n\n').trimEnd();
  if (got !== want) { console.error(name + ': ' + JSON.stringify(got)); process.exitCode = 1; }
};
"##;

	const CHECKS: &str = r##"
const link = (text, ...more) => el('A', { href: 'https://b.test/' }, text, ...more);
check('link in a list', '- [Docs](https://b.test/)', el('UL', {}, el('LI', {}, link('Docs'))));
check('bold in a list', '1. **One** two', el('OL', {}, el('LI', {}, el('B', {}, 'One'), ' two')));
check('sentence with a link', 'Hello [world](https://b.test/), bye', el('DIV', {}, 'Hello ', link('world'), ', bye'));
check('paragraphs stay apart', 'Before\n\nInside\n\nAfter', el('DIV', {}, 'Before', el('P', {}, 'Inside'), 'After'));
check('a link around a card', '## Title\n\nText', link('', el('H2', {}, 'Title'), el('P', {}, 'Text')));
check('code in a sentence', 'Run `ls` now', el('DIV', {}, 'Run ', el('CODE', {}, 'ls'), ' now'));
check('nothing between blocks', 'A\n\nB', ' ', el('P', {}, 'A'), '\n ', el('P', {}, 'B'), ' ');
check('boxes side by side', 'Price\n\n5 EUR', el('DIV', {}, el('SPAN', { display: 'block' }, 'Price'), el('SPAN', { display: 'block' }, '5 EUR')));
check('an empty page', '');
"##;

	#[test]
	fn links_and_sentences_survive_copying_as_markdown() {
		let source = format!("{DOM}\n{}\n{CHECKS}", super::INSTALL);
		let Some(out) = crate::a2ui_js::run_node("markdown", &source, &[]) else {
			return;
		};
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
	}
}
