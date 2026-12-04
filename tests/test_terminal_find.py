"""Run with python3 tests/test_terminal_find.py (CHROME may name a Chromium binary)."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def test_terminal_find():
    root = Path(__file__).resolve().parents[1]
    chrome = os.environ.get("CHROME") or shutil.which("chromium-browser") or shutil.which("chromium")
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        source = directory / "render.rs"
        source.write_text(f'''#[path = "{root}/src/theme.rs"] mod theme;
#[path = "{root}/src/terminal_html.rs"] mod terminal_html;
fn main() {{ print!("{{}}", terminal_html::html("{{}}", "null", false, false)); }}''')
        subprocess.run(["rustc", source, "-o", directory / "render"], check=True)
        html = subprocess.check_output([directory / "render"], text=True)
        # Only the native IPC endpoint is absent. Use the shipped renderer, pane
        # layout, search add-on and terminal buffers, including real scrollback.
        html = html.replace("<body>", """<body><script>
          const messages = [];
          window.ipc = {postMessage: msg => messages.push(JSON.parse(msg))};
        </script>""")
        script = r"""
        (async () => {
          const terms = [];
          const open = Terminal.prototype.open;
          Terminal.prototype.open = function(host) { terms.push(this); open.call(this, host); };
          const assert = (condition, label) => { if (!condition) throw Error(label); };
          window.__termSpace('test', {active: 0, tabs: [{focused: 1,
            root: {split: 'row', children: [{pane: 1}, {pane: 2}]}}]}, 3);
          window.__termShow(false);
          const [left, right] = terms;
          const write = (term, data) => new Promise(done => term.write(data, done));
          await write(left, 'needle old\r\n' + 'padding\r\n'.repeat(left.rows + 5) + 'needle new');
          await write(right, 'other pane');
          const copies = () => messages.filter(m => m.type === 'copy_selection').map(m => m.text);
          left.select(0, 0, 6);
          assert(!copies().length, 'copied with preference off');
          window.__termCopyOnSelection(true);
          right.select(0, 0, 5);
          left.select(0, 0, 10);
          left.clearSelection();
          window.__termCopyOnSelection(false);
          right.select(0, 0, 10);
          right.clearSelection();
          assert(JSON.stringify(copies()) === JSON.stringify(['other', 'needle old']),
                 'copy must follow nonempty selections across splits only while enabled');
          const query = document.getElementById('find-query');
          const status = document.getElementById('find-status');
          function type(value) { query.value = value; query.dispatchEvent(new Event('input')); }
          function key(key, shiftKey = false) {
            query.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey, bubbles:true, cancelable:true}));
          }
          window.__termFind();
          assert(document.activeElement === query, 'Find did not take focus');
          type('needle');
          assert(left.getSelection() === 'needle' && status.textContent === '1 of 2', 'first match');
          assert(left.buffer.active.viewportY === 0, 'did not scroll to old output');
          key('Enter');
          assert(status.textContent === '2 of 2' && left.buffer.active.viewportY > 0, 'forward');
          key('Enter', true);
          assert(status.textContent === '1 of 2' && left.buffer.active.viewportY === 0, 'backward');
          window.__termFind();
          assert(query.selectionEnd - query.selectionStart === 6, 'repeat Find did not select query');
          key('Escape');
          assert(query.parentNode.hidden && document.activeElement === left.textarea, 'Escape focus');
          assert(!left.hasSelection(), 'stale selection');
          window.__termFind();
          window.__termPane(1);
          assert(query.parentNode.hidden && document.activeElement === right.textarea, 'split focus');
          window.__termFind();
          type('needle');
          assert(status.textContent === 'No matches', 'searched another pane');
          type('other');
          assert(right.getSelection() === 'other' && !left.hasSelection(), 'wrong pane selected');
          key('Escape');
          assert(document.activeElement === right.textarea, 'focus returned to wrong shell');
          await write(right, '\x1b[?1049hfull screen');
          window.__termFind();
          type('full screen');
          assert(right.getSelection() === 'full screen' && status.textContent === '1 of 1', 'active alternate screen');
          assert(!messages.some(m => m.type === 'input'), 'find keystrokes reached a shell');
        })().then(() => document.body.textContent = 'PASS',
                  e => document.body.textContent = 'FAIL: ' + e.message);
        """
        page = directory / "find.html"
        page.write_text(html.replace("</body>", f"<script>{script}</script></body>"))
        dom = subprocess.check_output([chrome or "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                                      "--headless", "--disable-gpu", f"--user-data-dir={tmp}/profile",
                                      "--virtual-time-budget=10000", "--dump-dom", page.as_uri()],
                                     text=True, timeout=30)
        assert "<body>PASS</body>" in dom, dom[-650:]


if __name__ == "__main__":
    test_terminal_find()
