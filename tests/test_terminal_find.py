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
fn main() {{ print!("{{}}", terminal_html::html("{{}}", "null", false, false)); }}''',
                          encoding="utf-8")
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

          // An idle full-screen program need not repaint when we switch back.
          // Resizing a display:none workspace shrinks its alternate buffer to
          // one row; restoring its geometry cannot restore the discarded cells.
          await write(right, '\x1b[2J\x1b[Hheader row\x1b[5;1Hbody row\x1b[9;1Hfooter row');
          const geometry = terms.map(t => [t.cols, t.rows]);
          window.__termSpace('other', null, 3);
          window.__termShow(false);
          const settleResize = () => new Promise(done => setTimeout(done, 100));
          await settleResize(); // Drain notifications from setup before checking the resize.
          const mark = messages.length;
          document.getElementById('panel').style.right = '80px';
          // Headless virtual time advances timers but does not guarantee a paint.
          const requestFrame = window.requestAnimationFrame;
          window.requestAnimationFrame = callback => setTimeout(callback, 0);
          try {
            window.dispatchEvent(new Event('resize'));
          } finally {
            window.requestAnimationFrame = requestFrame;
          }
          await settleResize();
          const resizes = messages.slice(mark).filter(m => m.type === 'resize');
          assert(resizes.some(m => m.id === 3), 'visible shell did not resize');
          assert(!resizes.some(m => [1, 2].includes(m.id)), 'resized a hidden shell');
          window.__termSpace('test', null, 4);
          window.__termShow(false);
          for (const [row, text] of [[0, 'header row'], [4, 'body row'], [8, 'footer row']]) {
            assert(right.buffer.active.getLine(row)?.translateToString(true) === text,
                   'lost alternate-screen content on hidden resize: ' + text);
          }
          assert([left, right].every((t, i) => t.cols > 2 && t.cols < geometry[i][0] && t.rows === geometry[i][1]),
                 'wrong split geometry after return');

          const pane = id => ({pane: id});
          const split = (dir, ...children) => ({split: dir, children});
          function showLayout(ws, focused, root) {
            window.__termSpace(ws, {active: 0, tabs: [{focused, root}]}, 20);
            window.__termShow(false);
          }
          const textarea = id => document.querySelector(`[data-pane="${id}"] textarea`);
          function focused(id) {
            assert(document.activeElement === textarea(id) &&
                   textarea(id).closest('.pane').classList.contains('focused'), `expected focus on pane ${id}`);
          }
          const keyCodes = {BracketLeft: 219, BracketRight: 221, ArrowLeft: 37,
                            ArrowUp: 38, ArrowRight: 39, ArrowDown: 40,
                            KeyH: 72, KeyJ: 74, KeyK: 75, KeyL: 76};
          function terminalKey(code, key, modifiers) {
            const event = new KeyboardEvent('keydown', {code, key, keyCode: keyCodes[code],
                                                       bubbles: true, cancelable: true, ...modifiers});
            const target = document.activeElement;
            assert(target.matches('textarea.xterm-helper-textarea'), 'terminal textarea did not have focus');
            target.dispatchEvent(event);
            return event.defaultPrevented;
          }
          const ctrl = {ctrlKey: true};
          const alt = {altKey: true};
          function bracket(step) {
            return step > 0 ? terminalKey('BracketRight', ']', ctrl) : terminalKey('BracketLeft', '[', ctrl);
          }
          function move(direction, id) {
            const key = {Left: 'h', Down: 'j', Up: 'k', Right: 'l'}[direction];
            assert(terminalKey('Key' + key.toUpperCase(), key, alt), `Option+${key} not consumed in split`);
            focused(id);
          }
          function cycle(step, order) {
            for (const id of order) {
              assert(bracket(step), 'Ctrl+bracket not consumed in split');
              focused(id);
            }
          }
          const splitKeys = (left, down, up, right) => window.__setShortcuts({actions: [
            {id: 'split_left', chord: left, keys: []}, {id: 'split_down', chord: down, keys: []},
            {id: 'split_up', chord: up, keys: []}, {id: 'split_right', chord: right, keys: []}]});
          splitKeys('opt+h', 'opt+j', 'opt+k', 'opt+l');
          showLayout('grid', 4, split('column', split('row', pane(4), pane(5)),
                                              split('row', pane(6), pane(7))));
          const navigationStart = messages.length;
          focused(4);
          cycle(1, [5, 7, 6, 4]);
          cycle(-1, [6, 7, 5, 4]);
          move('Left', 4);
          move('Up', 4);
          move('Right', 5);
          move('Right', 5);
          move('Down', 7);
          move('Down', 7);
          move('Left', 6);
          move('Up', 4);
          window.__termPane(1);
          focused(5);
          window.__termPane(1);
          focused(6); // Cmd+] still follows DOM order, not clockwise order.

          showLayout('column', 10, split('column', pane(8), pane(9), pane(10)));
          cycle(-1, [9, 8, 10]);
          cycle(1, [8, 9, 10]);
          move('Up', 9);
          move('Right', 9); // Diagonal panes do not count as neighbors.
          showLayout('row', 11, split('row', pane(11), pane(12), pane(13)));
          cycle(1, [12, 13, 11]);
          cycle(-1, [13, 12, 11]);
          showLayout('asymmetric', 15, split('row', pane(15), split('column', pane(16), pane(17))));
          move('Right', 16); // Both panes on the right are equally close; DOM order breaks the tie.
          move('Down', 17);
          move('Left', 15);
          assert(!messages.slice(navigationStart).some(m => m.type === 'input'), 'navigation reached a shell');
          terminalKey('BracketRight', '}', {ctrlKey: true, shiftKey: true});
          terminalKey('ArrowRight', 'ArrowRight', {altKey: true, shiftKey: true});
          focused(15);

          // Option+arrows belong to the shell in a split too.
          const wordStart = messages.length;
          terminalKey('ArrowLeft', 'ArrowLeft', alt);
          terminalKey('ArrowRight', 'ArrowRight', alt);
          focused(15);
          assert(messages.slice(wordStart).filter(m => m.type === 'input' && m.id === 15)
                   .map(m => m.data).join('') === '\x1bb\x1bf', 'word jumps in a split');

          splitKeys('ctrl+opt+left', 'opt+j', 'opt+k', 'cmd+shift+l');
          terminalKey('KeyL', 'l', alt);
          focused(15); // The old chord is the shell's again.
          assert(terminalKey('KeyL', 'l', {metaKey: true, shiftKey: true}), 'remapped chord not consumed');
          focused(16);
          assert(terminalKey('ArrowLeft', 'ArrowLeft', {altKey: true, ctrlKey: true}), 'remapped arrow not consumed');
          focused(15);
          splitKeys('opt+h', 'opt+j', 'opt+k', 'opt+l');

          showLayout('single', 14, pane(14));
          const singleStart = messages.length;
          bracket(-1);
          bracket(1);
          terminalKey('ArrowLeft', 'ArrowLeft', alt);
          terminalKey('ArrowRight', 'ArrowRight', alt);
          terminalKey('ArrowUp', 'ArrowUp', alt);
          assert(!terminalKey('KeyH', 'h', alt), 'single pane must leave Option+H to the shell');
          focused(14);
          const input = messages.slice(singleStart).filter(m => m.type === 'input');
          assert(input.length === 5 && input.every(m => m.id === 14), 'single-pane keys did not reach xterm');
          assert(input.slice(0, 4).map(m => m.data).join('') === '\x1b\x1d\x1bb\x1bf',
                 'single-pane control keys or word jumps changed');
        })().then(() => document.body.textContent = 'PASS',
                  e => document.body.textContent = 'FAIL: ' + e.message);
        """
        page = directory / "find.html"
        page.write_text(html.replace("</body>", f"<script>{script}</script></body>"), encoding="utf-8")
        dom = subprocess.check_output([chrome or "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                                      "--headless", "--disable-gpu", f"--user-data-dir={tmp}/profile",
                                      "--virtual-time-budget=10000", "--dump-dom", page.as_uri()],
                                     text=True, timeout=30)
        assert "<body>PASS</body>" in dom, dom[-650:]


if __name__ == "__main__":
    test_terminal_find()
