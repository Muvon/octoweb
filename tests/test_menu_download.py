"""Run with python3 tests/test_menu_download.py in a macOS GUI session."""
import base64
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import tempfile
from threading import Thread
from uuid import uuid4


def test_menu_download():
    root = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        image = directory / f"{uuid4()}.png"
        image.write_bytes(base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jWZkAAAAASUVORK5CYII="))
        (directory / "index.html").write_text(
            f'<img style="position:fixed;inset:0;width:100%;height:100%" src="{image.name}">')
        binary = directory / "test"
        subprocess.run(["xcrun", "clang", "-fobjc-arc", "-Wall", "-Werror", root / "tests/menu_download.m",
                        root / "src/menu_download.m", "-framework", "WebKit", "-framework", "AppKit", "-o", binary],
                       check=True)
        with ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=tmp)) as server:
            Thread(target=server.serve_forever, daemon=True).start()
            try:
                subprocess.run([binary, f"http://127.0.0.1:{server.server_port}/index.html", image,
                                "-AppleLanguages", "(en)"], timeout=20, check=True)
            finally:
                server.shutdown()


if __name__ == "__main__":
    test_menu_download()
