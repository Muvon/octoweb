import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def check_sidebar(script, *chrome_flags):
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
        page = directory / "sidebar.html"
        page.write_text(html.replace("</body>", f"<script>{script}</script></body>"))
        dom = subprocess.check_output([chrome or "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                                      *chrome_flags, "--headless", "--disable-gpu", f"--user-data-dir={tmp}/profile",
                                      "--virtual-time-budget=5000", "--dump-dom", page.as_uri()],
                                     text=True, timeout=30)
        assert "<body>PASS</body>" in dom, dom[-650:]
