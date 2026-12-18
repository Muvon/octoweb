#!/bin/bash
# No running Octoweb or mail account necessary. Pass a ref to test its template.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [ "$#" -gt 0 ]; then
    git show "$1:src/mail_html.rs" > "$tmp/mail_html.rs"
else
    cp src/mail_html.rs "$tmp/mail_html.rs"
fi
python3 - "$tmp" <<'PY'
from pathlib import Path
import re
import sys

tmp = Path(sys.argv[1])
theme = Path("src/theme.rs").resolve()
utils = Path("src/webview_utils.rs").read_text()
keys = re.search(r'pub const PANE_KEYS_JS: &str = r#".*?"#;', utils, re.S).group()
(tmp / "main.rs").write_text(f'''
#[path = "{theme}"] mod theme;
mod mail_html;
mod webview_utils {{ {keys} }}
fn main() {{ print!("{{}}", mail_html::html("null")); }}
''')
PY
rustc --edition 2021 "$tmp/main.rs" -o "$tmp/html"
xcrun swiftc tests/mail_writer.swift -o "$tmp/writer"
"$tmp/html" | "$tmp/writer"
printf 'PASS: mail writer WKWebView fixture\n'
