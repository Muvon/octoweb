"""Run with python3 tests/test_a2ui_click.py (CHROME may name a Chromium binary)."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def test_a2ui_click():
    root = Path(__file__).resolve().parents[1]
    chrome = os.environ.get("CHROME") or shutil.which("chromium-browser") or shutil.which("chromium")
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        source = directory / "render.rs"
        modules = ["theme", "icons", "a2ui_js", "prompt_history_js", "sidebar_html"]
        source.write_text("".join(f'#[path = "{root}/src/{m}.rs"] mod {m};\n' for m in modules) + '''
const MAX_SESSIONS: usize = 8;
mod keybindings {
    pub struct Keymap;
    impl Keymap {
        pub fn load() -> Self { Self }
        pub fn ui_json(&self) -> &str { "[]" }
    }
}
fn main() {
    let mut html = sidebar_html::html(50, false);
    for (sid, caller, active) in [(1, Some(1), true), (2, Some(2), true), (3, None, false)] {
        let ack = sidebar_html::after_a2ui_answer(sid, caller, active).unwrap_or_default();
        html = html.replace("</head>", &format!("<script>window.ack{sid} = () => {{ {ack} }}</script></head>"));
    }
    print!("{html}");
}''')
        subprocess.run(["rustc", "--edition=2021", "-Awarnings", source, "-o", directory / "render"], check=True)
        html = subprocess.check_output([directory / "render"], text=True)
        html = html.replace("octoweb-lib://localhost/", (root / "assets/lib").as_uri() + "/")
        html = html.replace("<body>", """<body><script>
          window.onerror = msg => { window.sidebarError = msg; };
          const ipcMessages = [];
          window.ipc = {postMessage: msg => ipcMessages.push(JSON.parse(msg))};
        </script>""", 1)
        script = """
        (async () => {
          const assert = (ok, msg) => { if (!ok) throw Error(msg); };
          const tick = () => new Promise(done => setTimeout(done, 160));
          for (const sid of [1, 2, 3]) {
            const queued = sid === 2, external = sid === 3, file = 'call-' + sid;
            window.__addSession(sid, 'chat', 'octoweb', 'ready');
            window.__switchSession(sid);
            if (!external) window.__setThinking(sid, true, 0); // Injected, not a user prompt
            const payload = {status: 'pending', await_events: ['approve'], messages: [
              {version:'1.0', createSurface:{surfaceId:'form'}},
              {version:'1.0', updateComponents:{surfaceId:'form', components:[
                {id:'root', component:'Button', child:'label', action:{event:{name:'approve'}}},
                {id:'label', component:'Text', text:'Approve'}]}}]};
            window.__a2uiUpdate(sid, file, payload, true);
            ipcMessages.length = 0;
            if (queued) window.__injectPrompt('next');
            const button = () => document.querySelector('.msg.ui .a2ui-btn');
            button().click();
            const answers = () => ipcMessages.filter(m => m.type === 'a2ui_resolve');
            const prompts = () => ipcMessages.filter(m => m.type === 'acp_prompt');
            assert(answers().length === 1 && answers()[0].file_id === file &&
              answers()[0].action.name === 'approve', 'first click did not answer the waiting call');
            window.__a2uiUpdate(sid, file, {...payload, status:'resolved'}, true);
            window['ack' + sid](); // successful return to render_ui, not a turn boundary
            await tick();
            if (!external) {
              assert(prompts().length === 0, 'queue ran before the answer turn finished');
              assert(button().closest('.msg').classList.contains('resolved'), 'form unlocked before turn end');
              button().click();
              assert(answers().length === 1, 'second click submitted a duplicate answer');
              window.__setThinking(sid, false); // BackgroundDone
              await tick();
            }
            assert(!button().closest('.msg').classList.contains('resolved'), 'form stayed locked');
            assert(prompts().length === Number(queued) && (!queued || prompts()[0].text === 'next'),
              'queued prompt not delivered exactly once after turn end');
          }
        })().then(() => document.body.textContent = 'PASS',
                  e => document.body.textContent = 'FAIL: ' + (window.sidebarError || e.message));
        """
        page = directory / "sidebar.html"
        page.write_text(html.replace("</body>", f"<script>{script}</script></body>"))
        dom = subprocess.check_output([chrome or "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                                      "--headless", "--disable-gpu", f"--user-data-dir={tmp}/profile",
                                      "--virtual-time-budget=5000", "--dump-dom", page.as_uri()],
                                     text=True, timeout=30)
        assert "<body>PASS</body>" in dom, dom[-650:]


if __name__ == "__main__":
    test_a2ui_click()
