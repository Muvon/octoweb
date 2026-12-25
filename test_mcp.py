#!/usr/bin/env python3
"""
End-to-end test suite for the octoweb MCP browser-control server.

Prerequisites:
    The octoweb browser must be running with the MCP server enabled on
    http://127.0.0.1:3434/mcp (stateless streamable-http, plain JSON).

The suite starts its own fixture HTTP server on http://127.0.0.1:8765
serving tests/fixtures/ plus dynamic endpoints:
    /api/data   -> JSON payload (network-capture tests)
    /api/slow   -> same payload after ?ms= milliseconds (SPA data loads)
    /submitted  -> echoes query params in the body (form-submit tests)
    /api/204    -> a response without a page
    /api/tone.wav -> a sound file
    /api/big    -> a JSON payload over the response-body cap
    /api/page   -> a small page
Every dynamic endpoint takes ?ms= to delay its first byte. Some tests start a
second server of the same kind, to stop it and start it again.

Each test opens a fresh background tab pointed at a fixture page, drives
tools against that tab_id, asserts via browser_execute_js, and closes the
tab afterwards.

Usage:
    python3 test_mcp.py                    # run everything
    python3 test_mcp.py --filter nav       # run tests whose name contains "nav"
    python3 test_mcp.py --foreground       # include keyboard tests (Octoweb frontmost; macOS System Events permission)
    python3 test_mcp.py --list             # list test names
    python3 test_mcp.py --mcp-url URL      # non-default MCP endpoint

Python 3 stdlib only. Exit code 1 if any test fails.
"""

import argparse
import base64
import html
import http.client
import json
import os
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from functools import lru_cache, partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qsl, urlparse

MCP_URL = "http://127.0.0.1:3434/mcp"
FIXTURE_HOST = "127.0.0.1"
FIXTURE_PORT = 8765
FIXTURE_BASE = f"http://{FIXTURE_HOST}:{FIXTURE_PORT}"
FIXTURES_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "tests", "fixtures")

DEFAULT_TIMEOUT = 10.0   # seconds, per HTTP call
NAVIGATE_TIMEOUT = 30.0  # navigation blocks until page load

BIG_BODY_CHARS = 30_000   # over the 20,000 characters a response body is cut at

PROTOCOL_VERSION = "2026-07-28"
LEGACY_PROTOCOL_VERSION = "2025-11-25"
META_PREFIX = "io.modelcontextprotocol/"
CLIENT_INFO = {"name": "octoweb-e2e", "version": "1.0.0"}


class MCPError(Exception):
    """Transport / protocol level failure (aborts the run)."""


class TestFailure(Exception):
    """A single test's assertion failure."""


class TestSkipped(Exception):
    """The profile under test cannot run this test."""


# ──────────────────────────────────────────────────────────────────────
# Fixture HTTP server
# ──────────────────────────────────────────────────────────────────────

class FixtureHandler(SimpleHTTPRequestHandler):
    def do_GET(self):
        parsed = urlparse(self.path)
        delay = dict(parse_qsl(parsed.query)).get("ms", "1000" if parsed.path == "/api/slow" else "0")
        time.sleep(int(delay) / 1000)
        if parsed.path in ("/api/data", "/api/slow"):
            self.reply("application/json", json.dumps({"ok": True, "value": 42}).encode())
            return
        if parsed.path == "/api/big":
            self.reply("application/json", json.dumps({"text": "x" * BIG_BODY_CHARS}).encode())
            return
        if parsed.path == "/api/204":
            self.send_response(204)
            self.end_headers()
            return
        if parsed.path == "/api/tone.wav":
            # 0.25 s of silence: 8 kHz, one channel, 8 bits.
            samples = bytes([128]) * 2000
            header = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + len(samples), b"WAVE", b"fmt ", 16,
                                 1, 1, 8000, 8000, 1, 8, b"data", len(samples))
            self.reply("audio/wav", header + samples)
            return
        if parsed.path == "/api/page":
            self.reply("text/html; charset=utf-8", b"<!DOCTYPE html><title>OW Fixture: Slow Page</title><p>slow</p>")
            return
        if parsed.path == "/api/attachment":
            # Showable MIME type served as an attachment — the Google Drive
            # download shape. Must be saved, never rendered inline.
            name = dict(parse_qsl(parsed.query)).get("name", "file.txt")
            body = b"octoweb attachment fixture\n"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Disposition", f'attachment; filename="{name}"')
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if parsed.path == "/submitted":
            params = parse_qsl(parsed.query)
            echoed = " ".join(f"{k}={v}" for k, v in params) or "(no params)"
            body = (
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\">"
                "<title>OW Fixture: Submitted</title></head>"
                "<body><h1>Form Submitted</h1>"
                f"<p id=\"echo\">submitted: {html.escape(echoed)}</p>"
                "</body></html>"
            ).encode()
            self.reply("text/html; charset=utf-8", body)
            return
        super().do_GET()

    def reply(self, content_type, body):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def end_headers(self):
        # Never let the browser cache fixtures between runs / re-navigations.
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def log_message(self, *args):
        pass  # keep test output clean


class FixtureServer(ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        # A tab closed or navigated away while a delayed answer was on its way.
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


def serve_fixtures(port):
    handler = partial(FixtureHandler, directory=FIXTURES_DIR)
    httpd = FixtureServer((FIXTURE_HOST, port), handler)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return httpd


class SecondServer:
    """A fixture server of a test's own, to take down and bring back on the same port."""

    def __init__(self):
        self.httpd = serve_fixtures(0)
        self.port = self.httpd.server_address[1]

    def url(self, page):
        return f"http://{FIXTURE_HOST}:{self.port}/{page}"

    def start(self):
        self.httpd = serve_fixtures(self.port)

    def stop(self):
        if self.httpd:
            self.httpd.shutdown()
            self.httpd.server_close()
            self.httpd = None


@contextmanager
def second_server():
    server = SecondServer()
    try:
        yield server
    finally:
        server.stop()


def dead_url():
    """An address nothing listens on."""
    with socket.socket() as probe:
        probe.bind((FIXTURE_HOST, 0))
        return f"http://{FIXTURE_HOST}:{probe.getsockname()[1]}/"


def start_fixture_server():
    httpd = serve_fixtures(FIXTURE_PORT)
    # Sanity check it actually serves a fixture.
    with urllib.request.urlopen(f"{FIXTURE_BASE}/basic.html", timeout=5) as resp:
        if resp.status != 200:
            raise MCPError(f"fixture server self-check failed: HTTP {resp.status}")
    return httpd


def fixture_url(page):
    return f"{FIXTURE_BASE}/{page}"


# ──────────────────────────────────────────────────────────────────────
# MCP client (JSON-RPC 2.0 over HTTP POST, plain JSON responses)
# ──────────────────────────────────────────────────────────────────────

_next_id = 1


def _http_post_json(payload, timeout, extra_headers=None):
    data = json.dumps(payload).encode()
    req = urllib.request.Request(
        MCP_URL,
        data=data,
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            **(extra_headers or {}),
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = resp.read().decode("utf-8", "replace")
            ctype = resp.headers.get("Content-Type", "")
    except urllib.error.HTTPError as exc:
        raise MCPError(f"HTTP {exc.code} from MCP server: {exc.read()[:200]!r}")
    except (urllib.error.URLError, OSError) as exc:
        raise MCPError(f"cannot reach MCP server at {MCP_URL}: {exc}")
    if not body.strip():
        return None  # e.g. accepted notification
    if "text/event-stream" in ctype:
        # Defensive: server normally replies plain JSON, but tolerate SSE framing.
        for line in body.splitlines():
            if line.startswith("data:"):
                chunk = line[5:].strip()
                if chunk:
                    return json.loads(chunk)
        raise MCPError(f"SSE response without data payload: {body[:200]!r}")
    return json.loads(body)


def rpc_request(method, params=None, notify=False, legacy=False):
    """The body and headers of one JSON-RPC call. Default is the 2026-07-28 flow: no
    handshake, the protocol version / client info / capabilities ride in every
    request's `_meta`, mirrored by the Mcp-Method / Mcp-Name headers (SEP-2243).
    legacy=True sends the params as given, for the pre-2026 `initialize` path."""
    global _next_id
    payload = {"jsonrpc": "2.0", "method": method}
    headers = {}
    if not legacy:
        params = dict(params or {})
        params["_meta"] = {
            f"{META_PREFIX}protocolVersion": PROTOCOL_VERSION,
            f"{META_PREFIX}clientInfo": CLIENT_INFO,
            f"{META_PREFIX}clientCapabilities": {},
        }
        headers = {"MCP-Protocol-Version": PROTOCOL_VERSION, "Mcp-Method": method}
        if method == "tools/call":
            headers["Mcp-Name"] = params["name"]
    if params is not None:
        payload["params"] = params
    if not notify:
        payload["id"] = _next_id
        _next_id += 1
    return payload, headers


def rpc(method, params=None, notify=False, timeout=DEFAULT_TIMEOUT, legacy=False):
    """One JSON-RPC call."""
    payload, headers = rpc_request(method, params, notify, legacy)
    resp = _http_post_json(payload, timeout, headers)
    if notify:
        return None
    if resp is None:
        raise MCPError(f"empty response for request {method}")
    if "error" in resp:
        raise MCPError(f"{method} JSON-RPC error: {resp['error']}")
    return resp.get("result", {})


def mcp_discover():
    return rpc("server/discover")


def mcp_initialize_legacy():
    # Pre-2026 clients still open with `initialize`; rmcp serves them statelessly
    # and negotiates to the version they ask for.
    result = rpc("initialize", {
        "protocolVersion": LEGACY_PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": CLIENT_INFO,
    }, legacy=True)
    rpc("notifications/initialized", notify=True, legacy=True)
    return result


# Calls-to-success benchmark: total MCP tool calls per test. Fewer calls to
# reach the same verified outcome = a more efficient (less "stupid") agent.
CALL_COUNTER = {"n": 0}


@lru_cache(maxsize=None)
def tools_by_name():
    """tools/list, asked once: every tool result is checked against it."""
    return {t["name"]: t for t in rpc("tools/list", {}).get("tools", [])}


JSON_TYPES = {"object": dict, "array": list, "string": str, "boolean": bool,
              "integer": int, "number": (int, float), "null": type(None)}


def schema_mismatch(value, schema, root, path="$"):
    """Where value does not fit schema, or None. Covers what the tool schemas use."""
    if schema is True:
        return None
    if "$ref" in schema:
        target = root
        for part in schema["$ref"].removeprefix("#/").split("/"):
            target = target[part]
        error = schema_mismatch(value, target, root, path)
        if error:
            return error
    for keyword in ("anyOf", "oneOf"):
        if keyword in schema:
            errors = [schema_mismatch(value, branch, root, path) for branch in schema[keyword]]
            fits = errors.count(None)
            if fits == 0 or (keyword == "oneOf" and fits > 1):
                return f"{path}: {value!r} fits {fits} of {keyword} ({'; '.join(e for e in errors if e)})"
    types = schema.get("type", [])
    types = [types] if isinstance(types, str) else types
    # bool is an int to Python, not to JSON.
    if types and not any(isinstance(value, JSON_TYPES[t]) and (t == "boolean" or not isinstance(value, bool))
                         for t in types):
        return f"{path}: {value!r} is not of type {types}"
    if "const" in schema and value != schema["const"]:
        return f"{path}: {value!r} is not {schema['const']!r}"
    if "enum" in schema and value not in schema["enum"]:
        return f"{path}: {value!r} is not one of {schema['enum']}"
    if isinstance(value, list) and "items" in schema:
        for i, item in enumerate(value):
            error = schema_mismatch(item, schema["items"], root, f"{path}[{i}]")
            if error:
                return error
    if isinstance(value, dict) and ("object" in types or "properties" in schema or "additionalProperties" in schema):
        missing = [key for key in schema.get("required", []) if key not in value]
        if missing:
            return f"{path}: required {missing} missing"
        for key, item in value.items():
            declared = schema.get("properties", {}).get(key, schema.get("additionalProperties", False))
            if declared is False:
                return f"{path}.{key}: not declared in the schema"
            error = schema_mismatch(item, declared, root, f"{path}.{key}")
            if error:
                return error
    return None


def tool_result(name, arguments, timeout):
    """One tools/call. A successful answer must carry structuredContent that fits
    the tool's outputSchema; an error carries only text."""
    CALL_COUNTER["n"] += 1
    result = rpc("tools/call", {"name": name, "arguments": arguments or {}}, timeout=timeout)
    if not result.get("isError"):
        expect("structuredContent" in result, f"{name} returned no structuredContent: {result}")
        schema = tools_by_name()[name]["outputSchema"]
        error = schema_mismatch(result["structuredContent"], schema, schema)
        expect(error is None, f"{name} structuredContent does not fit its outputSchema: {error}")
    return result


def call_tool(name, arguments=None, timeout=DEFAULT_TIMEOUT):
    """Returns (is_error, content_list, joined_text)."""
    result = tool_result(name, arguments, timeout)
    content = result.get("content", [])
    text = "\n".join(c.get("text", "") for c in content if c.get("type") == "text")
    return bool(result.get("isError")), content, text


def tool_text(name, arguments=None, timeout=DEFAULT_TIMEOUT):
    """Call a tool, fail the test if it reports isError, return its text."""
    is_err, _, text = call_tool(name, arguments, timeout)
    if is_err:
        raise TestFailure(f"{name}({arguments}) returned error: {text}")
    return text


def tool_data(name, arguments=None, timeout=DEFAULT_TIMEOUT):
    """Call a tool, fail the test if it reports isError, return its structuredContent."""
    result = tool_result(name, arguments, timeout)
    if result.get("isError"):
        raise TestFailure(f"{name}({arguments}) returned error: {result.get('content')}")
    return result["structuredContent"]


# ──────────────────────────────────────────────────────────────────────
# Test helpers
# ──────────────────────────────────────────────────────────────────────

def expect(cond, msg):
    if not cond:
        raise TestFailure(msg)


def navigate(url, tab_id=None):
    args = {"url": url}
    if tab_id is not None:
        args["tab_id"] = tab_id
    return tool_data("browser_navigate", args, timeout=NAVIGATE_TIMEOUT)


def get_tabs(**args):
    """Returns the tab list; pass limit/query to exercise paging."""
    args.setdefault("limit", 200)
    return tool_data("browser_get_tabs", args)["tabs"]


def tab_entry(tabs, tab_id):
    for tab in tabs:
        if tab.get("tab_id") == tab_id:
            return tab
    return None


def close_tab(tab_id):
    """Best-effort close; ignores errors (tab may already be gone)."""
    try:
        call_tool("browser_close_tab", {"tab_id": tab_id})
    except MCPError:
        pass


@contextmanager
def fixture_tab(page):
    """Open a fixture in a new background tab; always close it afterwards."""
    info = navigate(fixture_url(page))
    tab_id = info["tab_id"]
    try:
        yield tab_id
    finally:
        close_tab(tab_id)


def exec_js(tab_id, script, timeout=DEFAULT_TIMEOUT, **args):
    """The script's value, as JSON made it."""
    return tool_data("browser_execute_js", {"tab_id": tab_id, "script": script, **args}, timeout)["value"]


def js_text(tab_id, element_id):
    return exec_js(tab_id, f"document.getElementById('{element_id}').textContent")


def snapshot(tab_id, **args):
    return tool_data("browser_snapshot", {"tab_id": tab_id, **args}, timeout=15)


def find_ref(snap, needle, role=None):
    """The first element whose name, value or href contains needle. Returns (ref, element)."""
    for element in snap["elements"]:
        if role in (None, element["role"]) and any(needle in element.get(key, "") for key in ("name", "value", "href")):
            return element["ref"], element
    raise TestFailure(f"snapshot has no {role or 'element'} matching {needle!r}: {snap['elements'][:30]}")


def fenced_body(text):
    """What stands inside the <untrusted> wrapper."""
    start = text.index("<untrusted>") + len("<untrusted>")
    return text[start:text.index("</untrusted>")].strip()


def has_warning(outcome, needle):
    return any(needle in warning for warning in outcome["warnings"])


def tool_error(name, arguments=None, timeout=DEFAULT_TIMEOUT):
    """Call a tool that must report isError, return its text."""
    result = tool_result(name, arguments, timeout)
    text = "\n".join(c.get("text", "") for c in result.get("content", []) if c.get("type") == "text")
    expect(result.get("isError"), f"{name}({arguments}) must be an error, got: {text[:300]!r}")
    expect("structuredContent" not in result, f"{name}: an error must carry only text: {result}")
    return text


def refused(name, arguments):
    """The message of a call refused as a tool error or, for a parameter that does not
    parse, as a JSON-RPC error."""
    try:
        return tool_error(name, arguments)
    except MCPError as exc:
        expect("JSON-RPC error" in str(exc), f"{name}({arguments}) failed in transport: {exc}")
        return str(exc)


def timed(fn, *args, **kwargs):
    start = time.monotonic()
    result = fn(*args, **kwargs)
    return result, time.monotonic() - start


def field_value(tab_id, element_id):
    return exec_js(tab_id, f"document.getElementById('{element_id}').value")


def poll(fn, predicate, attempts=10, delay=0.3):
    """Re-evaluate fn() until predicate(result) or attempts exhausted. Returns last result."""
    result = None
    for i in range(attempts):
        result = fn()
        if predicate(result):
            break
        if i < attempts - 1:
            time.sleep(delay)
    return result


# ──────────────────────────────────────────────────────────────────────
# Tests
# ──────────────────────────────────────────────────────────────────────

TESTS = []


def test(fn):
    TESTS.append(fn)
    return fn


# ──────────────────────────────────────────────────────────────────────
# Protocol surface — the tool list, its annotations, and the negotiated
# spec revision. Nothing pinned these, so a refactor that dropped a tool,
# flipped a readOnlyHint back to the destructive default, or renamed a
# response field shipped green.
# ──────────────────────────────────────────────────────────────────────

EXPECTED_TOOLS = {
    "browser_navigate", "browser_go_back", "browser_go_forward", "browser_reload",
    "browser_wait", "browser_get_tabs", "browser_get_current_tab", "browser_switch_tab",
    "browser_close_tab", "browser_snapshot", "browser_get_page_info",
    "browser_get_page_content", "browser_execute_js", "browser_click", "browser_type",
    "browser_fill_form", "browser_dismiss_overlay", "browser_hover", "browser_scroll",
    "browser_press_key", "browser_select_option", "browser_screenshot", "browser_control_animations", "browser_start_video", "browser_stop_video",
    "browser_console_messages", "browser_network_requests", "browser_handle_dialog",
    "browser_upload_file", "browser_get_history", "browser_search_history_content",
    "browser_get_later", "browser_get_playing_tabs", "render_ui",
    "mail_list_inbox", "mail_search", "mail_read_thread", "mail_create_draft",
    "mail_show", "mail_set_summaries", "mail_add_tasks",
    "calendar_list_events", "calendar_get_event", "calendar_find_free_time",
    "calendar_draft_event",
    "tasks_list", "tasks_add",
}

# Tools a host must be able to auto-approve. If any of these loses
# readOnlyHint, cautious clients start prompting on every page read and
# unattended runs stall at step 2.
READ_ONLY_TOOLS = {
    "browser_snapshot", "browser_get_page_content", "browser_get_page_info",
    "browser_get_tabs", "browser_get_current_tab", "browser_get_history",
    "browser_search_history_content", "browser_get_later",
    "browser_get_playing_tabs", "browser_console_messages",
    "browser_network_requests", "browser_wait",
    "mail_list_inbox", "mail_search", "mail_read_thread",
    "calendar_list_events", "calendar_get_event", "calendar_find_free_time",
    "tasks_list",
}


# A wait for a page that loads is over when it is one of these.
SETTLED = ("ready", "live", "partial")
TOOL_HINTS = ("readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint")


def allows_null(schema):
    if not isinstance(schema, dict):
        return False
    return "null" in schema.get("type", "") or any(
        allows_null(branch) for branch in schema.get("anyOf", []) + schema.get("oneOf", []))


def nullable_optionals(schema, path="$"):
    """Paths of optional fields that may be null: leaving the field out says the same."""
    if isinstance(schema, list):
        for branch in schema:
            yield from nullable_optionals(branch, path)
    if not isinstance(schema, dict):
        return
    for keyword, value in schema.items():
        if keyword in ("properties", "$defs"):
            for name, field in value.items():
                if keyword == "properties" and name not in schema.get("required", []) and allows_null(field):
                    yield f"{path}.{name}"
                yield from nullable_optionals(field, f"{path}.{name}")
        elif keyword in ("items", "anyOf", "oneOf", "allOf", "additionalProperties"):
            yield from nullable_optionals(value, f"{path}.{keyword}")


@test
def local_mcp_rejects_browser_origin():
    """The native-only listener must reject browser requests even from its own origin."""
    origin = urlparse(MCP_URL)._replace(path="", params="", query="", fragment="").geturl()
    try:
        _http_post_json({"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
                        DEFAULT_TIMEOUT, {"Origin": origin})
    except MCPError as exc:
        expect(str(exc).startswith("HTTP 403 "), f"expected origin rejection, got {exc}")
        return
    raise TestFailure("local listener accepted a browser Origin header")


@test
def tools_list_surface_is_pinned():
    """Every documented tool is present and nothing extra crept in."""
    tools = tools_by_name()
    missing = EXPECTED_TOOLS - set(tools)
    extra = set(tools) - EXPECTED_TOOLS
    expect(not missing, f"tools/list is missing: {sorted(missing)}")
    expect(not extra, f"tools/list has undocumented tools: {sorted(extra)}")


@test
def read_tools_are_annotated_read_only():
    """readOnlyHint is what lets a host stop prompting on every page read, and an
    acting tool that claims it would run without asking."""
    claimed = {name for name, tool in tools_by_name().items()
               if (tool.get("annotations") or {}).get("readOnlyHint") is True}
    expect(claimed == READ_ONLY_TOOLS,
           f"read-only hint missing on {sorted(READ_ONLY_TOOLS - claimed)}, "
           f"wrongly set on {sorted(claimed - READ_ONLY_TOOLS)}")


@test
def every_tool_is_titled_hinted_and_typed():
    for name, tool in tools_by_name().items():
        annotations = tool.get("annotations") or {}
        expect(tool.get("title") or annotations.get("title"), f"{name} has no title")
        for hint in TOOL_HINTS:
            expect(isinstance(annotations.get(hint), bool), f"{name} must state {hint}: {annotations}")
        output = tool.get("outputSchema") or {}
        expect(output.get("type") == "object" and output.get("properties") is not None,
               f"{name} needs an outputSchema with an object root: {output}")
        for schema in [output, *output.get("$defs", {}).values()]:
            for field, sub in schema.get("properties", {}).items():
                # The value of a script is any JSON, so it names no type.
                if (name, field) != ("browser_execute_js", "value"):
                    expect(any(k in sub for k in ("type", "$ref", "anyOf", "oneOf", "enum", "const")),
                           f"{name}.{field} has no type: {sub}")
        # A script passes a result's tab_id to the next call without checking for it.
        if "tab_id" in output.get("properties", {}):
            expect("tab_id" in output.get("required", []), f"{name}: tab_id is always sent, so it is required")
        for side in ("inputSchema", "outputSchema"):
            nullable = list(nullable_optionals(tool.get(side)))
            expect(not nullable, f"{name} {side}: optional fields that allow null: {nullable}")


@test
def discover_advertises_the_2026_07_28_revision():
    """The revision that defines tool annotations and per-request `_meta`."""
    versions = mcp_discover().get("supportedVersions", [])
    expect(PROTOCOL_VERSION in versions,
           f"server/discover supportedVersions {versions!r} lacks {PROTOCOL_VERSION}")


@test
def legacy_initialize_is_still_served():
    """A pre-2026 client's `initialize` must keep working (rmcp's fallback)."""
    version = mcp_initialize_legacy().get("protocolVersion", "")
    expect(version == LEGACY_PROTOCOL_VERSION,
           f"legacy initialize negotiated {version!r}, expected {LEGACY_PROTOCOL_VERSION!r}")


@test
def tasks_add_and_list_round_trip():
    """tasks_add writes a dated task into the workspace notes; tasks_list reads it back (003-tasks AGT-1)."""
    marker = f"E2E task {int(time.time() * 1000)}"
    task = tool_data("tasks_add", {"text": f"{marker} [x]", "due": "2026-12-01", "notes": "First line\n- [ ] step"})
    expect(task.get("due") == "2026-12-01", f"tasks_add should write the due date: {task}")
    expect("[x]" not in task["text"], f"brackets must be stripped (AGT-2): {task}")
    tasks = tool_data("tasks_list")["tasks"]
    hit = [t for t in tasks if t["text"].startswith(marker)]
    expect(hit and hit[0].get("due") == "2026-12-01" and hit[0]["done"] is False and hit[0].get("added"),
           f"tasks_list should list the new task: {tasks}")
    expect(fenced_body(hit[0].get("notes", "")) == "First line\n- [ ] step",
           f"tasks_list should return the task's notes, fenced: {hit[0]}")
    is_err, _, text = call_tool("tasks_add", {"text": "x", "due": "someday soon"})
    expect(is_err, f"a due that is not a date must be refused: {text}")


# ──────────────────────────────────────────────────────────────────────
# Agent-safety and context-budget behaviour
# ──────────────────────────────────────────────────────────────────────

@test
def navigate_refuses_javascript_and_data_urls():
    """An agent takes URLs from pages it just read — these are code, not pages."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        for bad in ("javascript:window.__pwn=1",
                    "data:text/html,<h1>pwn</h1>",
                    "JavaScript:window.__pwn=1"):
            is_err, _, text = call_tool("browser_navigate", {"tab_id": tab_id, "url": bad})
            expect(is_err, f"browser_navigate accepted {bad!r}: {text[:200]!r}")
        # The page was never touched.
        val = exec_js(tab_id, "String(window.__pwn)")
        expect(val == "undefined", f"javascript: URL executed in the page: {val!r}")
    finally:
        close_tab(tab_id)


@test
def navigate_reports_where_it_landed_and_how_settled():
    """A redirect into a login wall must not look like a clean load."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        expect(info["url"].endswith("basic.html"),
               f"navigate reported the wrong landing url: {info['url']!r}")
        expect(info["status"] in SETTLED, f"unexpected status: {info['status']!r}")
        expect(info["title"] == "OW Fixture: Basic", f"navigate reported the wrong title: {info['title']!r}")
        text = tool_text("browser_navigate", {"tab_id": tab_id, "url": fixture_url("basic.html")},
                         timeout=NAVIGATE_TIMEOUT)
        expect("basic.html" in text, f"the text answer does not name the page: {text!r}")
    finally:
        close_tab(tab_id)


@test
def page_content_pages_instead_of_dumping_everything():
    """One call must not be able to eat the caller's whole context window."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        head = tool_text("browser_get_page_content", {"tab_id": tab_id, "limit": 20})
        first_line = head.split("\n", 1)[0]
        expect(first_line.startswith("[showing characters "),
               f"truncated content must lead with a paging note: {head[:200]!r}")
        expect("offset:" in first_line,
               f"paging note must carry the resume offset: {first_line!r}")
        expect(head.index("<untrusted>") > head.index(first_line),
               "the paging note must sit outside the untrusted fence")
        full = tool_text("browser_get_page_content", {"tab_id": tab_id, "limit": 0})
        expect(not full.startswith("[showing characters "),
               f"limit:0 must not be truncated: {full[:120]!r}")
        # Compare the page text itself, not the replies: only the truncated one
        # carries a paging note, which on a short fixture is longer than the
        # content it withheld.
        expect(len(fenced_body(full)) > len(fenced_body(head)),
               f"limit:0 should return more page text than limit:20 "
               f"({len(fenced_body(full))} vs {len(fenced_body(head))})")
        page = tool_data("browser_get_page_content", {"tab_id": tab_id, "limit": 20})
        expect(page["offset"] == 0 and page.get("next_offset") == 20 and page["total"] > 20,
               f"paging fields are wrong: {page}")
    finally:
        close_tab(tab_id)


@test
def snapshot_find_and_limit_narrow_the_map():
    """find/limit are how an agent avoids paying for the whole page."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        capped = snapshot(tab_id, limit=1)
        expect(len(capped["elements"]) == 1 and capped["total"] > 1,
               f"limit:1 must list one element and count them all: {capped}")
        nomatch = snapshot(tab_id, find="zzz-no-such-control-zzz")
        expect(nomatch["elements"] == [] and nomatch["total"] == 0,
               f"find with no matches must be empty: {nomatch}")
    finally:
        close_tab(tab_id)


@test
def page_derived_text_is_fenced_as_untrusted():
    """The agent can click and type — it must know which bytes are the page's."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        for tool in ("browser_get_page_content", "browser_snapshot"):
            text = tool_text(tool, {"tab_id": tab_id})
            expect("<untrusted>" in text and "</untrusted>" in text,
                   f"{tool} output is not fenced: {text[:200]!r}")
    finally:
        close_tab(tab_id)


@test
def scroll_reports_the_resulting_position():
    """Without this an agent paging a feed has no termination condition."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        position = tool_data("browser_scroll", {"tab_id": tab_id, "direction": "bottom"})
        expect(position["at_bottom"] and position["top"] > 0 and position["viewport"] > 0,
               f"scroll must report position, got {position}")
    finally:
        close_tab(tab_id)


@test
def unknown_workspace_token_is_refused_not_silently_defaulted():
    """A bad token must never fall through to the user's real workspace."""
    payload = {
        "jsonrpc": "2.0", "id": 999999, "method": "tools/call",
        "params": {"name": "browser_get_tabs", "arguments": {}},
    }
    req = urllib.request.Request(
        MCP_URL, data=json.dumps(payload).encode(),
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "X-Octoweb-Workspace": "deadbeef" * 4,
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=DEFAULT_TIMEOUT) as resp:
            body = json.loads(resp.read().decode("utf-8", "replace"))
    except urllib.error.HTTPError:
        return  # rejected at the transport — also correct
    result = body.get("result", {})
    text = "\n".join(c.get("text", "") for c in result.get("content", []))
    expect(body.get("error") or result.get("isError"),
           f"unknown workspace token was accepted: {text[:200]!r}")


@test
def cross_origin_pages_cannot_drive_the_browser():
    """Any site the user visits could otherwise fetch() this endpoint."""
    payload = {
        "jsonrpc": "2.0", "id": 999998, "method": "tools/call",
        "params": {"name": "browser_get_tabs", "arguments": {}},
    }
    req = urllib.request.Request(
        MCP_URL, data=json.dumps(payload).encode(),
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "Origin": "https://evil.example",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=DEFAULT_TIMEOUT) as resp:
            body = resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as exc:
        expect(exc.code in (400, 403),
               f"expected the Origin to be rejected, got HTTP {exc.code}")
        return
    raise TestFailure(f"cross-origin request was served: {body[:200]!r}")


@test
def type_reports_what_the_field_actually_holds():
    """Setting a value is an assertion; reading it back is the observation."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        # A field that accepts the value cleanly must NOT be flagged.
        ok = exec_js(tab_id, "(function(){var i=document.createElement('input');i.id='octoweb_probe';"
                             "document.body.appendChild(i);return 'ok';})()")
        expect(ok == "ok", f"could not create probe input: {ok!r}")
        clean = tool_data("browser_type", {"tab_id": tab_id, "selector": "#octoweb_probe",
                                           "text": "hello world"})
        expect(clean.get("text_kept") is True and not has_warning(clean, "TEXT DID NOT STICK"),
               f"a field that accepted the value was flagged: {clean}")

        # A field whose value the page reverts must be flagged, not reported as typed.
        exec_js(tab_id, "(function(){var i=document.getElementById('octoweb_probe');"
                        "i.addEventListener('input',function(){i.value='';});return 'armed';})()")
        reverted = tool_data("browser_type", {"tab_id": tab_id, "selector": "#octoweb_probe",
                                              "text": "this will be thrown away"})
        expect(reverted.get("text_kept") is False and has_warning(reverted, "TEXT DID NOT STICK"),
               f"a reverted value was reported as typed: {reverted}")
    finally:
        close_tab(tab_id)


@test
def snapshot_shows_contenteditable_content():
    """Without val= a rich editor reads identically full or empty."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        exec_js(tab_id, "(function(){var d=document.createElement('div');d.contentEditable='true';"
                        "d.id='octoweb_ce';d.textContent='DRAFTBODY';document.body.appendChild(d);"
                        "return 'ok';})()")
        snap = snapshot(tab_id, find="DRAFTBODY")
        expect(any("DRAFTBODY" in e.get("value", "") for e in snap["elements"]),
               f"contenteditable content missing from snapshot: {snap}")
    finally:
        close_tab(tab_id)


@test
def fill_form_reports_per_field_effects_not_just_ticks():
    """A bare tick is the same claim-instead-of-observation shape as browser_type's."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        exec_js(tab_id, "(function(){var i=document.createElement('input');i.id='octoweb_ff';"
                        "i.addEventListener('input',function(){i.value='';});"
                        "document.body.appendChild(i);return 'ok';})()")
        args = {"tab_id": tab_id, "fields": [{"selector": "#octoweb_ff", "value": "value the page rejects"}]}
        form = tool_data("browser_fill_form", args)
        expect(form["filled"] == 0 and form["fields"][0]["kept"] is False and form["submitted"] is False,
               f"a rejected field must not count as filled: {form}")
        text = tool_text("browser_fill_form", args)
        expect("TEXT DID NOT STICK" in text,
               f"fill_form hid a rejected value behind a tick: {text!r}")
        expect("Filled 0/1" in text,
               f"a rejected field must not count as filled: {text!r}")
    finally:
        close_tab(tab_id)


@test
def nav_default_is_background():
    """navigate without tab_id opens a NEW tab that is NOT active."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        current = tool_data("browser_get_current_tab")
        expect(current["tab_id"] != tab_id, f"navigate without tab_id took over the active tab: {current}")
        entry = tab_entry(get_tabs(), tab_id)
        expect(entry is not None, f"new tab {tab_id} missing from browser_get_tabs")
        expect(not entry.get("active"),
               f"new background tab must not be active, got {entry}")
    finally:
        close_tab(tab_id)


@test
def agent_tab_blocks_scripted_autoplay():
    """A background page cannot start audio on load, but an explicit play gesture works."""
    with fixture_tab("autoplay.html") as tab:
        result = lambda: js_text(tab, "result")
        expect("NotAllowedError" in poll(result, lambda text: "NotAllowedError" in text),
               "page-initiated play was not denied by the media policy")
        tool_text("browser_click", {"tab_id": tab, "selector": "#play"})
        expect("playing" in poll(result, lambda text: "playing" in text),
               "explicit playback was blocked as well")


@test
def nav_in_place():
    """navigate with tab_id reuses the tab; no extra tab appears."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        count_before = len(get_tabs())
        info2 = navigate(fixture_url("textarea.html"), tab_id=tab_id)
        expect(info2["tab_id"] == tab_id,
               f"in-place navigation changed tab id: {tab_id} -> {info2['tab_id']}")
        tabs = get_tabs()
        expect(len(tabs) == count_before,
               f"tab count changed on in-place navigation: {count_before} -> {len(tabs)}")
        entry = tab_entry(tabs, tab_id)
        expect(entry is not None and "textarea.html" in entry.get("url", ""),
               f"tab {tab_id} url not updated after in-place navigation: {entry}")
    finally:
        close_tab(tab_id)


@test
def nav_dead_tab():
    """navigate with a nonexistent tab_id errors and suggests omitting tab_id."""
    is_err, _, text = call_tool(
        "browser_navigate",
        {"url": fixture_url("basic.html"), "tab_id": 99999},
        timeout=NAVIGATE_TIMEOUT,
    )
    expect(is_err, f"navigate to dead tab 99999 must be isError, got success: {text[:200]!r}")
    expect("omit" in text.lower(),
           f"dead-tab error should mention omitting tab_id, got: {text[:300]!r}")


@test
def switch_and_close_tab():
    """switch_tab makes a tab active; close_tab removes it from the list."""
    info = navigate(fixture_url("basic.html"))
    tab_id = info["tab_id"]
    try:
        switched = tool_data("browser_switch_tab", {"tab_id": tab_id})
        expect(switched["tab_id"] == tab_id, f"switch_tab answered for another tab: {switched}")
        entry = tab_entry(get_tabs(), tab_id)
        expect(entry is not None, f"tab {tab_id} missing after switch")
        expect(entry.get("active") is True,
               f"tab {tab_id} not active after browser_switch_tab: {entry}")
        current = tool_data("browser_get_current_tab")
        expect(current["tab_id"] == tab_id, f"the switched tab is not the current one: {current}")
        expect(switched.get("active") is True and switched["url"].endswith("basic.html")
               and switched["title"] == "OW Fixture: Basic", f"switch_tab does not describe the tab: {switched}")
        closed = tool_data("browser_close_tab", {"tab_id": tab_id})
        expect(closed["tab_id"] == tab_id, f"close_tab answered for another tab: {closed}")
        expect(tab_entry(get_tabs(), tab_id) is None,
               f"tab {tab_id} still listed after browser_close_tab")
    finally:
        close_tab(tab_id)


@test
def type_textarea():
    """Typing into a <textarea> works (regression: used to throw)."""
    with fixture_tab("textarea.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#ta", "text": "hello textarea"})
        value = exec_js(tab, "document.getElementById('ta').value")
        expect(value == "hello textarea", f"textarea value mismatch: {value!r}")


@test
def type_is_paced_like_a_person():
    """Short text arrives as trusted keystrokes, unevenly spaced, at 500-700 a minute; several lines do not."""
    with fixture_tab("textarea.html") as tab:
        exec_js(tab, "(() => { window.__k = []; document.getElementById('ta').addEventListener('keydown', "
                     "function (e) { window.__k.push([e.isTrusted, performance.now()]); }); return 1; })()")
        words = "Typed at a person's own pace."
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#ta", "text": words}, timeout=30)
        expect(typed.get("text_kept") is True, f"paced typing failed: {typed}")
        expect(exec_js(tab, "document.getElementById('ta').value") == words, "the text did not land whole")
        keys = exec_js(tab, "window.__k")
        expect(len(keys) == len(words) and all(k[0] for k in keys), f"one trusted keydown per character: {keys}")
        gaps = [b[1] - a[1] for a, b in zip(keys, keys[1:])]
        cpm = 60000 * len(gaps) / sum(gaps)
        # Page timers and the machine's load move each key a little.
        expect(400 < cpm < 800, f"typed at {cpm:.0f} characters a minute")
        expect(max(gaps) - min(gaps) > 10, f"the gaps are all alike: {gaps}")
        tool_text("browser_type", {"tab_id": tab, "selector": "#ta", "text": "two\nlines"})
        count = exec_js(tab, "window.__k.length")
        expect(count == len(words), f"a line break was typed: {count}")


@test
def typed_text_is_not_rewritten_by_smart_quotes_or_dashes():
    """Keys land as sent on a Mac with smart quotes and dashes on, and the field keeps its own spellcheck setting."""
    with fixture_tab("textarea.html") as tab:
        words = 'It\'s "quoted" -- as sent.'
        for mode in ({}, {"mode": "keys"}):
            typed = tool_data("browser_type", {"tab_id": tab, "selector": "#ta", "text": words, **mode}, timeout=30)
            expect(typed.get("text_kept") is True, f"typing failed: {typed}")
            value = exec_js(tab, "document.getElementById('ta').value")
            expect(value == words, f"the text was rewritten: {value!r}")
            kept = exec_js(tab, "String(document.getElementById('ta').getAttribute('spellcheck'))")
            expect(kept == "null", f"the field's spellcheck setting was not put back: {kept}")


@test
def paced_typing_follows_code_boxes_and_stops_when_focus_leaves():
    """One-character code boxes hand over to the next; a focus jump elsewhere stops the typing and says so."""
    with fixture_tab("textarea.html") as tab:
        exec_js(tab, "(() => { document.body.innerHTML = '<input id=a maxlength=1><input id=b maxlength=1>"
                     "<input id=c maxlength=1><input id=name><input id=other>'; ['a', 'b'].forEach(function (id, i) { "
                     "document.getElementById(id).addEventListener('input', function () { "
                     "document.getElementById('bc'[i]).focus(); }); }); "
                     "document.getElementById('name').addEventListener('input', function (e) { "
                     "if (e.target.value.length === 5) document.getElementById('other').focus(); }); return 1; })()")
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#a", "text": "123"})
        code = exec_js(tab, "['a', 'b', 'c'].map(function (id) { return document.getElementById(id).value; }).join('')")
        expect(code == "123" and typed.get("text_kept") is not False, f"code boxes hold {code!r}: {typed}")
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#name", "text": "Ada Lovelace"})
        expect(typed.get("text_kept") is False and has_warning(typed, "focus moved"),
               f"a focus jump must be reported: {typed}")


@test
def type_react_controlled():
    """Typed text must survive a controlled input that re-renders from state."""
    with fixture_tab("controlled_input.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#ctl", "text": "controlled text"})
        mirror = js_text(tab, "mirror")
        expect("controlled text" in mirror,
               f"state not updated -- 'input' event was not dispatched (mirror={mirror!r})")
        time.sleep(0.3)  # let the 100ms re-render interval wipe non-event typing
        value = exec_js(tab, "document.getElementById('ctl').value")
        expect("controlled text" in value,
               f"value wiped by controlled re-render -- native value setter + input event required (value={value!r})")


@test
def click_pointer_only():
    """Button listening only to pointerdown/pointerup must react to click tool."""
    with fixture_tab("pointer_only.html") as tab:
        tool_text("browser_click", {"tab_id": tab, "selector": "#ptr-btn"}, timeout=15)
        status = js_text(tab, "status")
        expect("pointer-activated" in status,
               f"pointer-only button not activated, status={status!r}")


@test
def click_listener_div():
    """div interactive only via addEventListener('click') is in snapshot and clickable via @ref."""
    with fixture_tab("listener_div.html") as tab:
        ref, element = find_ref(snapshot(tab), "Listener Div Target")
        expect(element["role"] == "clickable", f"listener div should have role 'clickable': {element}")
        tool_text("browser_click", {"tab_id": tab, "selector": ref}, timeout=15)
        status = js_text(tab, "status")
        expect("div-clicked" in status, f"listener div not clicked, status={status!r}")


@test
def shadow_dom():
    """Button inside an open shadow root is in snapshot and clickable via @ref."""
    with fixture_tab("shadow_dom.html") as tab:
        ref, _ = find_ref(snapshot(tab), "Shadow Button")
        tool_text("browser_click", {"tab_id": tab, "selector": ref}, timeout=15)
        status = js_text(tab, "status")
        expect("shadow-clicked" in status, f"shadow button not clicked, status={status!r}")
        attr = exec_js(tab, "document.getElementById('host').getAttribute('data-clicked')")
        expect(attr == "1", f"host data-clicked attribute not set: {attr!r}")


@test
def iframe_click():
    """Button inside a same-origin iframe is in snapshot and clickable via @ref."""
    with fixture_tab("iframe_outer.html") as tab:
        ref, _ = find_ref(snapshot(tab), "Iframe Button")
        tool_text("browser_click", {"tab_id": tab, "selector": ref}, timeout=15)
        status = js_text(tab, "iframe-status")
        expect("iframe-clicked" in status, f"iframe button not clicked, status={status!r}")


@test
def enter_submits_form():
    """Type + Enter submits the form; /submitted echoes the value."""
    with fixture_tab("form_submit.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#q", "text": "octotest123"})
        tool_text("browser_press_key", {"tab_id": tab, "key": "Enter", "selector": "#q"})
        tool_data("browser_wait", {"tab_id": tab, "event": "load", "timeout_ms": 10000}, timeout=15)
        content = poll(
            lambda: tool_data("browser_get_page_content", {"tab_id": tab})["text"],
            lambda c: "octotest123" in c,
        )
        expect("octotest123" in content,
               f"submitted page does not echo the typed value: {content[:300]!r}")


@test
def occluded_click_blocked():
    """Click on a permanently covered button errors mentioning 'covered'."""
    with fixture_tab("occluded.html") as tab:
        is_err, _, text = call_tool("browser_click", {"tab_id": tab, "selector": "#target"}, timeout=15)
        expect(is_err, f"click on occluded button must error, got success: {text[:200]!r}")
        expect("covered" in text.lower(),
               f"occlusion error should mention 'covered', got: {text[:300]!r}")
        status = js_text(tab, "status")
        expect("unclicked" in status, f"occluded button must not have been clicked: {status!r}")


@test
def occluded_click_retry():
    """Overlay removes itself after 800ms; click auto-retry succeeds."""
    with fixture_tab("occluded_retry.html") as tab:
        tool_text("browser_click", {"tab_id": tab, "selector": "#target"}, timeout=15)
        status = js_text(tab, "status")
        expect(status == "clicked", f"retry click did not land, status={status!r}")


@test
def late_element_click():
    """Button added 750ms after load is clickable by CSS selector (resolve retry)."""
    with fixture_tab("late.html") as tab:
        tool_text("browser_click", {"tab_id": tab, "selector": "#late"}, timeout=15)
        status = js_text(tab, "status")
        expect("late-clicked" in status, f"late button not clicked, status={status!r}")


@test
def select_option():
    """browser_select_option fires the change handler with the right value."""
    with fixture_tab("select_option.html") as tab:
        outcome = tool_data("browser_select_option", {"tab_id": tab, "selector": "#sel", "value": "beta"})
        expect(outcome["changed"] is True, f"select_option saw no effect: {outcome}")
        status = js_text(tab, "status")
        expect("beta" in status, f"select change handler saw wrong value: {status!r}")


@test
def contenteditable_type():
    """Typing into contenteditable updates its textContent."""
    with fixture_tab("contenteditable.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#editor", "text": "editable text here"})
        content = js_text(tab, "editor")
        expect("editable text here" in content,
               f"contenteditable textContent mismatch: {content!r}")


@test
def controlled_editor_type():
    """Typing into a model-backed editor updates its internal model, not just
    the DOM — a submit button gated on that model must enable. Guards the
    rich-editor (Lexical/DraftJS/ProseMirror) regression where synthetic DOM
    writes left the model empty and the button disabled."""
    with fixture_tab("controlled_editor.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#editor", "text": "model gets this"})
        content = js_text(tab, "editor")
        expect(content == "model gets this",
               f"controlled editor textContent mismatch (expected exact replace, no doubling): {content!r}")
        disabled = exec_js(tab, "document.getElementById('post').disabled")
        expect(disabled is False,
               f"submit button gated on the editor model did not enable: disabled={disabled!r}")


@test
def paragraph_editor_type():
    """Multi-paragraph text into a Medium-shaped editor (one host, title +
    body blocks, paste handler that splits lines into <p>): the paste must be
    recognised as landed (no double insert, no error) and the replace must be
    scoped to the targeted block — the title survives."""
    with fixture_tab("paragraph_editor.html") as tab:
        text = "First paragraph of the post.\n\nSecond paragraph, with \"quotes\" and more."
        result = tool_text("browser_type", {"tab_id": tab, "selector": "#body", "text": text})
        expect("keystrokes" not in result,
               f"paste handler was bypassed — fell through to native typing: {result!r}")
        host = exec_js(tab, "document.getElementById('host').textContent")
        expect("First paragraph" in host and "Second paragraph" in host,
               f"pasted paragraphs missing from editor: {host!r}")
        expect(host.count("First paragraph") == 1,
               f"text was inserted twice (paste + editing-command fallback): {host!r}")
        expect("Draft title" in js_text(tab, "title"),
               "replace was not scoped to the target block — the title was wiped")
        paragraphs = exec_js(tab, "document.querySelectorAll('#host p').length")
        expect(paragraphs == 3, f"expected 3 <p> blocks after paste, got {paragraphs!r}")
        pastes = exec_js(tab, "window.__pastes")
        expect(pastes == 1, f"expected exactly one paste event, got {pastes!r}")


@test
def medium_editor_keeps_its_structure():
    """Typing into a Medium-shaped editor fills its title and paragraphs. Deleting everything
    before the paste used to wipe the blocks the editor needs; real Medium then showed loose,
    unstyled text. Placeholders are not content in the snapshot either."""
    with fixture_tab("medium_editor.html") as tab:
        editors = [e for e in snapshot(tab)["elements"] if e["role"] == "textbox"]
        # The placeholder may name the field; it must not read as its value.
        expect(editors and not any(e.get("value") for e in editors),
               f"placeholder reported as editor content: {editors}")
        tool_text("browser_type", {"tab_id": tab, "selector": "#host",
                                   "text": "A title\nFirst paragraph.\nSecond paragraph."}, timeout=15)
        title = exec_js(tab, "document.querySelector('#host section h3.graf--title').textContent")
        expect(title == "A title", f"title block wrong: {title!r}")
        paras = exec_js(tab, "Array.from(document.querySelectorAll('#host p.graf--p')).map(p => p.textContent).join('|')")
        expect("First paragraph.|Second paragraph." in paras, f"paragraph blocks wrong: {paras!r}")
        # Replacing a filled editor: an insert in front of the old text also contains what was sent.
        result = tool_data("browser_type", {"tab_id": tab, "selector": "#host",
                                            "text": "New title\nNew body."}, timeout=15)
        expect(result.get("text_kept") is not False, f"replace reported as failed: {result}")
        text = exec_js(tab, "document.getElementById('host').textContent")
        expect("New title" in text and "New body." in text and "First paragraph" not in text,
               f"old content survived the replace: {text!r}")


@test
def type_keys_mode():
    """mode=\"keys\" types with trusted native keystrokes: the text lands in a
    plain contenteditable, and a newline becomes a real Enter (a new block)."""
    with fixture_tab("contenteditable.html") as tab:
        result = tool_text("browser_type", {"tab_id": tab, "selector": "#editor",
                                            "text": "typed by keys\nsecond line", "mode": "keys"})
        expect("keystrokes" in result, f"expected the native-keystroke path, got: {result!r}")
        content = js_text(tab, "editor")
        expect("typed by keys" in content and "second line" in content,
               f"keystroke typing did not land: {content!r}")
        blocks = exec_js(tab, "document.getElementById('editor').querySelectorAll('div,p,br').length")
        expect(blocks > 0,
               f"Enter did not produce a line/block break: {blocks!r}")


@test
def type_rejects_non_editable():
    """browser_type must error (not falsely succeed) when the target is not a
    text field — the false 'success' that masks a wrong selector."""
    with fixture_tab("contenteditable.html") as tab:
        is_err, _, text = call_tool("browser_type", {"tab_id": tab, "selector": "h1", "text": "nope"})
        expect(is_err, f"typing into a non-editable <h1> should error, got success: {text!r}")
        expect("not a text field" in text,
               f"expected a clear 'not a text field' error, got: {text!r}")
        is_err, _, text = call_tool("browser_type", {"tab_id": tab, "selector": "#editor",
                                                     "text": "x", "mode": "paste"})
        expect(is_err and "mode must be" in text,
               f"unknown mode should be rejected, got: {text!r}")


@test
def console_messages():
    """console.log/warn/error and an uncaught error are captured with right levels."""
    with fixture_tab("console_log.html") as tab:
        needles = ["fixture-log-message", "fixture-warn-message",
                   "fixture-error-message", "fixture-uncaught-error"]

        def fetch():
            return tool_data("browser_console_messages", {"tab_id": tab})["messages"]

        entries = poll(fetch, lambda es: all(
            any(n in e.get("text", "") for e in es) for n in needles))

        def entry_for(sub):
            for e in entries:
                if sub in e.get("text", ""):
                    return e
            return None

        log_e = entry_for("fixture-log-message")
        expect(log_e is not None, f"console.log entry missing: {entries}")
        expect(any(k in log_e.get("level", "").lower() for k in ("log", "info")),
               f"console.log entry has wrong level: {log_e}")
        warn_e = entry_for("fixture-warn-message")
        expect(warn_e is not None, f"console.warn entry missing: {entries}")
        expect("warn" in warn_e.get("level", "").lower(),
               f"console.warn entry has wrong level: {warn_e}")
        err_e = entry_for("fixture-error-message")
        expect(err_e is not None, f"console.error entry missing: {entries}")
        expect("error" in err_e.get("level", "").lower(),
               f"console.error entry has wrong level: {err_e}")
        uncaught = entry_for("fixture-uncaught-error")
        expect(uncaught is not None,
               f"uncaught window.onerror not captured: {entries}")
        expect("error" in uncaught.get("level", "").lower(),
               f"uncaught error entry has wrong level: {uncaught}")


@test
def network_requests():
    """fetch + XHR to /api/data both captured with status 200; filter param works."""
    with fixture_tab("network.html") as tab:
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "#done", "timeout_ms": 5000}, timeout=15)
        expect(waited["status"] == "ready", f"fixture requests did not finish: {waited}")
        entries = tool_data("browser_network_requests", {"tab_id": tab})["requests"]

        def entry_for(sub):
            for e in entries:
                if sub in e.get("url", ""):
                    return e
            return None

        fetch_e = entry_for("src=fetch")
        xhr_e = entry_for("src=xhr")
        expect(fetch_e is not None, f"fetch request to /api/data not captured: {entries}")
        expect(xhr_e is not None, f"XHR request to /api/data not captured: {entries}")
        expect(fetch_e.get("status") == 200, f"fetch status != 200: {fetch_e}")
        expect(xhr_e.get("status") == 200, f"XHR status != 200: {xhr_e}")

        filtered = tool_data("browser_network_requests", {"tab_id": tab, "filter": "api/data"})["requests"]
        expect(len(filtered) >= 2, f"filter 'api/data' should match both requests: {filtered}")
        expect(all("api/data" in e.get("url", "") for e in filtered),
               f"filter returned non-matching entries: {filtered}")


@test
def dialog_accept():
    """Armed accept makes confirm() return true. ALWAYS arm before triggering."""
    with fixture_tab("dialogs.html") as tab:
        armed = tool_data("browser_handle_dialog", {"action": "accept"})
        expect(armed["action"] == "accept" and armed["count"] >= 1, f"handle_dialog did not arm: {armed}")
        tool_text("browser_click", {"tab_id": tab, "selector": "#confirm-btn"}, timeout=15)
        result = poll(lambda: js_text(tab, "confirm-result"), lambda r: "none" not in r)
        expect("accepted" in result, f"confirm() not auto-accepted: {result!r}")


@test
def dialog_dismiss():
    """Armed dismiss makes confirm() return false."""
    with fixture_tab("dialogs.html") as tab:
        armed = tool_data("browser_handle_dialog", {"action": "dismiss"})
        expect(armed["action"] == "dismiss" and armed["count"] >= 1, f"handle_dialog did not arm: {armed}")
        tool_text("browser_click", {"tab_id": tab, "selector": "#confirm-btn"}, timeout=15)
        result = poll(lambda: js_text(tab, "confirm-result"), lambda r: "none" not in r)
        expect("dismissed" in result, f"confirm() not auto-dismissed: {result!r}")


@test
def prompt_text():
    """Armed accept with prompt_text answers prompt() with that text."""
    with fixture_tab("dialogs.html") as tab:
        armed = tool_data("browser_handle_dialog", {"action": "accept", "prompt_text": "hello"})
        expect(armed["action"] == "accept", f"handle_dialog did not arm: {armed}")
        tool_text("browser_click", {"tab_id": tab, "selector": "#prompt-btn"}, timeout=15)
        result = poll(lambda: js_text(tab, "prompt-result"), lambda r: "none" not in r)
        expect("hello" in result, f"prompt() did not receive armed text: {result!r}")


@test
def upload_file():
    """Armed file-chooser answers with the temp file; change handler sees its name."""
    fd, path = tempfile.mkstemp(prefix="ow_upload_", suffix=".txt")
    os.write(fd, b"octoweb upload fixture")
    os.close(fd)
    try:
        with fixture_tab("upload.html") as tab:
            armed = tool_data("browser_upload_file", {"paths": [path]})
            expect(armed["files"] == 1, f"upload_file did not arm one file: {armed}")
            tool_text("browser_click", {"tab_id": tab, "selector": "#file-input"}, timeout=15)
            name = os.path.basename(path)
            status = poll(lambda: js_text(tab, "file-status"), lambda s: name in s)
            expect(name in status, f"file input did not receive {name!r}: {status!r}")
    finally:
        os.unlink(path)


@test
def container_scroll():
    """browser_scroll with a selector scrolls the nearest scrollable container — and keeps
    going: re-centring the anchor first used to undo each step."""
    with fixture_tab("scroll_container.html") as tab:
        for _ in range(2):
            position = tool_data("browser_scroll",
                                 {"tab_id": tab, "selector": "#inner-top", "direction": "down", "pixels": 300})
        result = exec_js(tab, "document.getElementById('box').scrollTop")
        expect(result >= 600, f"#box.scrollTop should be 600 after two 300px scrolls, got {result!r}")
        expect(position["top"] >= 600, f"scroll with a selector must report the container: {position}")


@test
def wait_selector_ready():
    """browser_wait on a selector that appears at 750ms returns 'ready'."""
    with fixture_tab("late.html") as tab:
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "#late", "timeout_ms": 5000}, timeout=15)
        expect(waited["status"] == "ready", f"wait for #late should be 'ready', got: {waited}")


@test
def wait_selector_timeout():
    """browser_wait on a never-appearing selector times out AND actually waits."""
    with fixture_tab("basic.html") as tab:
        start = time.monotonic()
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "#never", "timeout_ms": 1500}, timeout=15)
        elapsed = time.monotonic() - start
        expect(waited["status"] == "timeout", f"wait for #never should time out, got: {waited}")
        expect(elapsed >= 1.4,
               f"LOUD FLAG: browser_wait returned in {elapsed:.2f}s (< 1.4s) -- "
               "the Promise-based wait is NOT actually awaiting, it resolved instantly")


@test
def snapshot_scroll_header():
    """Snapshot header line mentions scroll position / page height."""
    with fixture_tab("basic.html") as tab:
        snap = tool_text("browser_snapshot", {"tab_id": tab}, timeout=15)
        lines = [ln for ln in snap.splitlines() if ln.strip()]
        expect(lines, "snapshot is empty")
        # Line 0 is the <untrusted> fence; the meta line is the one naming the page.
        meta = next((ln for ln in lines if ln.lower().startswith("page: ")), "")
        expect(re.search(r"viewport \d+-\d+ of \d+px", meta.lower()) is not None,
               f"snapshot header lacks scroll/height info: {meta!r}")


@contextmanager
def recorded_clip(tab):
    clip = tool_data("browser_stop_video", {"tab_id": tab})
    path = Path(clip["path"]).resolve()
    expect(path.parent.parent == Path(tempfile.gettempdir()).resolve()
           and re.fullmatch(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", path.parent.name)
           and path.name == "viewport.mp4", "not a recorder artifact in the test user's temporary directory")
    try:
        expect(0 < path.stat().st_size == clip["bytes"] <= 8 * 1024 * 1024, str(clip))
        expect(isinstance(clip["skipped_capture_attempts"], int) and clip["skipped_capture_attempts"] >= 0, str(clip))
        # All inter-frame gaps plus the final hold sum to the duration.
        expect(clip["duration_ms"] / clip["frames"] - 1 <= clip["longest_gap_ms"] <= clip["duration_ms"], str(clip))
        yield clip, path
    finally:
        path.unlink()
        path.parent.rmdir()


@test
def video_is_tab_scoped_and_time_bounded():
    with fixture_tab("video.html") as tab, fixture_tab("basic.html") as other:
        started = tool_data("browser_start_video", {"tab_id": tab, "fps": 2})
        expect(started["tab_id"] == tab, str(started))
        expect(call_tool("browser_stop_video", {"tab_id": other})[0], "another tab collected the clip")
        expect(call_tool("browser_start_video", {"tab_id": other})[0], "second encoder started")
        # Wait on the animation completion, deliberately longer than the recording budget.
        exec_js(tab, """(async () => {
          document.body.style.animationDuration = '16s';
          document.body.classList.add('playing');
          await document.body.getAnimations()[0].finished;
        })()""", timeout_ms=22000, timeout=25)
        with recorded_clip(tab) as (clip, _):
            expect(clip["duration_ms"] == 15000 and 1 < clip["frames"] <= 31, str(clip))


@test
def video_animation_control_holds_repeatable_frames():
    with fixture_tab("video.html") as tab:
        def control(action, **kwargs):
            return tool_data("browser_control_animations", {"tab_id": tab, "action": action, **kwargs})

        expect(call_tool("browser_control_animations", {"tab_id": tab, "action": "seek"})[0], "missing seek time accepted")
        expect(control("pause")["affected"] == 0, "empty document has animations")
        exec_js(tab, """(() => {
          document.body.style.animationDuration = '100s';
          document.body.classList.add('playing');
          const button = document.querySelector('button');
          button.style.transition = 'opacity 100s linear';
          getComputedStyle(button).opacity;
          button.style.opacity = 0;
          const child = document.body.appendChild(document.createElement('iframe')).contentDocument;
          const held = child.body.animate([{opacity: 0}, {opacity: 1}], 100000);
          held.pause();
        })()""")
        expect(control("pause")["affected"] == 3, "did not pause CSS animation, transition and WAAPI effect")
        pixels = []
        for t in (50000, 25000, 50000):
            expect(control("seek", time_ms=t)["affected"] == 3, "held animation disappeared")
            state = exec_js(tab, """({
              times: [...document.getAnimations(), ...frames[0].document.getAnimations()].map(a => a.currentTime),
              opacity: Number(getComputedStyle(document.querySelector('button')).opacity)
            })""")
            expect(state["times"] == [t] * 3 and state["opacity"] == 1 - t / 100000, str(state))
            error, content, text = call_tool("browser_screenshot", {"tab_id": tab})
            expect(not error, text)
            png = next(item["data"] for item in content if item["type"] == "image")
            pixels.append(exec_js(tab, """(async () => {
              const image = new Image();
              image.src = 'data:image/png;base64,""" + png + """';
              await image.decode();
              const ctx = document.createElement('canvas').getContext('2d');
              ctx.drawImage(image, image.width / 2, image.height / 2, 1, 1, 0, 0, 1, 1);
              return Array.from(ctx.getImageData(0, 0, 1, 1).data);
            })()"""))
        expect(pixels[0] == pixels[2] and pixels[0] != pixels[1], f"seek did not reproduce painted pixels: {pixels}")
        expect(control("resume")["affected"] == 2, "resumed an originally paused effect")
        expect(control("resume")["affected"] == 0, "double resume restarted effects")
        expect(exec_js(tab, "frames[0].document.getAnimations()[0].playState") == "paused",
               "page-owned pause lost")


@test
def video_trace_follows_the_recorded_document():
    with fixture_tab("video.html") as tab, fixture_tab("video.html") as other:
        tool_text("browser_start_video", {"tab_id": tab})
        exec_js(other, "console.error('other tab')")
        tool_text("browser_click", {"tab_id": tab, "selector": "button", "expect": "text:Finished"})
        exec_js(tab, "fetch('/missing-video-resource').then(r => r.status)")
        navigate(fixture_url("basic.html"), tab)
        exec_js(tab, "console.error('after navigation')")
        with recorded_clip(tab) as (clip, _):
            trace = clip["trace"]
            kinds = [e["kind"] for e in trace]
            expect(kinds[0] == "click" and "request_failed" in kinds
                   and "navigation" in kinds[kinds.index("request_failed")+1:] and kinds[-1] == "console_error", str(trace))
            times = [e["time_ms"] for e in trace]
            expect(times == sorted(times) and 0 <= times[0] <= times[-1] <= clip["duration_ms"], str(trace))
            expect(clip["trace_dropped"] == 0, str(clip))
        tool_text("browser_start_video", {"tab_id": tab})
        exec_js(tab, "Array.from({length: 130}, () => console.error('bounded trace'))")
        with recorded_clip(tab) as (clip, _):
            expect([e["kind"] for e in clip["trace"]] == ["console_error"] * 128
                   and clip["trace_dropped"] == 2, str(clip))


@test
def video_close_discards_the_recording():
    with fixture_tab("basic.html") as tab:
        tool_text("browser_start_video", {"tab_id": tab})
    expect(call_tool("browser_stop_video", {"tab_id": tab})[0], "a closed tab exposed its clip")
    with fixture_tab("basic.html") as other:
        tool_text("browser_start_video", {"tab_id": other})
        with recorded_clip(other) as (clip, _):
            expect(clip["frames"] >= 1, "new tab did not capture its first frame")


@test
def video_records_background_animation():
    """Decode the delivered MP4, not just its container header or the live page."""
    with fixture_tab("video.html") as tab:
        args = {"tab_id": tab}
        for fps in (0, 31):
            expect(call_tool("browser_start_video", {**args, "fps": fps})[0], f"accepted fps={fps}")
        expect(call_tool("browser_stop_video", args)[0], "stopped a nonexistent recording")
        tool_text("browser_start_video", args)
        expect(call_tool("browser_start_video", args)[0], "overlapping start succeeded")
        tool_text("browser_click", {**args, "selector": "button", "expect": "text:Finished"})
        with recorded_clip(tab) as (clip, path):
            expect(clip["frames"] > 2 and max(clip["width"], clip["height"]) <= 1280, str(clip))
            expect(clip["duration_ms"] <= 15000, str(clip))
            data = base64.b64encode(path.read_bytes()).decode("ascii")
        expect(call_tool("browser_stop_video", args)[0], "collected the same clip twice")
        colors = exec_js(tab, """(async () => {
          const v = document.createElement('video');
          v.muted = true;
          await new Promise((ok, no) => {
            v.onloadedmetadata = ok; v.onerror = () => no(Error('Cannot decode recording'));
            v.src = 'data:video/mp4;base64,""" + data + """';
          });
          const ctx = document.createElement('canvas').getContext('2d');
          const colors = [];
          for (const t of [0.001, ...[.2,.4,.6,.8].map(f => f*v.duration), v.duration - 0.01]) {
            await new Promise(ok => { v.onseeked = ok; v.currentTime = t; });
            ctx.drawImage(v, 0, 0, 100, 100);
            colors.push([...ctx.getImageData(50, 50, 1, 1).data]);
          }
          return colors;
        })()""")
        first, *middle, last = colors
        expect(first[0] > 200 and last[2] > 200 and last[0] < 50, f"expected red → blue, got {colors}")
        expect(any(r > 40 and b > 40 for r, _, b, _ in middle), f"missing intermediate animation frames: {colors}")


@test
def screenshot_image():
    """browser_screenshot returns image content."""
    with fixture_tab("basic.html") as tab:
        result = tool_result("browser_screenshot", {"tab_id": tab}, 20)
        expect(not result.get("isError"), f"browser_screenshot errored: {result}")
        shot = result["structuredContent"]
        expect(shot["tab_id"] == tab and shot["width"] > 0 and shot["height"] > 0, f"wrong size or tab: {shot}")
        content = result["content"]
        images = [c for c in content if c.get("type") == "image"]
        expect(images, f"no image content in screenshot result: {content}")
        expect(images[0].get("data"), "screenshot image item has empty data")


@test
def page_content_and_info():
    """get_page_content includes fixture text; get_page_info identifies the page."""
    with fixture_tab("basic.html") as tab:
        content = tool_data("browser_get_page_content", {"tab_id": tab})["text"]
        expect("Basic Fixture Heading" in content,
               f"page content missing fixture heading: {content[:300]!r}")
        info = tool_data("browser_get_page_info", {"tab_id": tab})
        expect(info["title"] == "OW Fixture: Basic" and info["url"].endswith("basic.html"),
               f"page info lacks fixture title/url: {info}")


@test
def read_tools_answer_typed_data():
    """Calls the list tools no other test reaches, so their results meet their schemas."""
    tool_data("browser_get_history", {"limit": 5})
    tool_data("browser_search_history_content", {"query": "octoweb", "limit": 5})
    tool_data("browser_get_later")
    tool_data("browser_get_playing_tabs")


@test
def page_content_window_edges():
    with fixture_tab("basic.html") as tab:
        def window(**args):
            return tool_data("browser_get_page_content", {"tab_id": tab, **args})

        full = window(offset=0, limit=0)
        expect(full["offset"] == 0 and "next_offset" not in full and full["total"] > 0, f"whole page: {full}")
        for offset in (full["total"], full["total"] + 100):
            end = window(offset=offset)
            expect(fenced_body(end["text"]) == "" and "next_offset" not in end and end["total"] == full["total"],
                   f"offset {offset} is at or past the end: {end}")


@test
def snapshot_diff_without_a_change_is_empty():
    with fixture_tab("basic.html") as tab:
        snapshot(tab)
        diff = snapshot(tab, diff=True)
        expect(diff["elements"] == [] and diff["total"] == 0 and "removed" not in diff,
               f"nothing changed, the diff says otherwise: {diff}")


@test
def click_outcomes_are_data():
    with fixture_tab("effects.html") as tab:
        silent = tool_data("browser_click", {"tab_id": tab, "selector": "#silent"}, timeout=15)
        expect(silent["changed"] is False and "navigated" not in silent, f"a silent click: {silent}")
        unmet = tool_data("browser_click", {"tab_id": tab, "selector": "#silent", "expect": "text:Nope404"},
                          timeout=15)
        expect(unmet.get("expect_met") is False, f"an unmet expect: {unmet}")
        left = tool_data("browser_click", {"tab_id": tab, "selector": "#navigate"}, timeout=20)
        landed = left.get("navigated") or {}
        expect(left["changed"] and landed.get("url", "").endswith("basic.html") and landed.get("status") in SETTLED,
               f"a click that navigates: {left}")


@test
def expect_is_judged_on_the_page_a_click_leads_to():
    """A script submits and checks expect_met: a page load must not lose the verdict."""
    for condition, met in (("url:basic.html", True), ("text:Nope404", False)):
        with fixture_tab("effects.html") as tab:
            left = tool_data("browser_click", {"tab_id": tab, "selector": "#navigate", "expect": condition}, timeout=30)
            expect("navigated" in left and left.get("expect_met") is met, f"{condition} after a page load: {left}")


@test
def an_emoji_cut_in_half_breaks_no_answer():
    """Half a surrogate pair is no valid JSON text for Rust: one log line hid every other."""
    with fixture_tab("basic.html") as tab:
        half = exec_js(tab, "console.log('a'.repeat(499) + '😀'), 'a😀'.slice(0, 2)")
        expect(half == "a\N{REPLACEMENT CHARACTER}", f"half an emoji came back as {half!r}")
        messages = tool_data("browser_console_messages", {"tab_id": tab})["messages"]
        expect(any(m["text"].startswith("aaaa") for m in messages), f"the console is unreadable: {messages}")


@test
def execute_js_returns_values_as_json():
    with fixture_tab("basic.html") as tab:
        for script, value in (("undefined", None), ("({a: [1, 'b'], c: true})", {"a": [1, "b"], "c": True}),
                              ("'plain text'", "plain text")):
            got = exec_js(tab, script)
            expect(got == value, f"{script} came back as {got!r}")


@test
def script_chain_needs_no_text_parsing():
    """What a client that runs tools from code does: snapshot, pick a ref, click, read the result."""
    with fixture_tab("effects.html") as tab:
        ref, _ = find_ref(snapshot(tab), "Show toast", role="button")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": ref}, timeout=15)
        expect(outcome["changed"] and "Saved successfully" in outcome.get("new_text", ""),
               f"the click's result: {outcome}")


def background_field_keeps_foreground_caret():
    """Editing an off-screen field must not take the visible field's keyboard."""
    with fixture_tab("textarea.html") as front:
        tool_text("browser_switch_tab", {"tab_id": front})
        tool_text("browser_click", {"tab_id": front, "selector": "#ta"})
        exec_js(front, "(() => { ta.value = 'abcd'; ta.setSelectionRange(2, 2); return true })()")
        caret = "document.hasFocus() && document.activeElement === ta && ta.selectionStart === 2 && ta.selectionEnd === 2"
        expect(exec_js(front, caret) is True, "foreground fixture did not acquire the caret")
        with fixture_tab("textarea.html") as back:
            tool_text("browser_click", {"tab_id": back, "selector": "#ta"})
            expect(exec_js(back, "document.activeElement === ta") is True,
                   "agent could not focus its own DOM field")
            expect(exec_js(front, caret) is True, "background field stole the foreground caret")
            tool_text("browser_switch_tab", {"tab_id": back})
            expect(poll(lambda: exec_js(back, "document.hasFocus()"), lambda v: v is True) is True,
                   "formerly parked tab could not take focus when selected")


def address_bar_navigation_keeps_selected_tab_and_history():
    """Requires macOS System Events keystroke permission and a frontmost Octoweb."""
    first = fixture_url("basic.html")
    second = fixture_url("textarea.html")
    with fixture_tab("basic.html") as tab:
        tool_text("browser_switch_tab", {"tab_id": tab})
        before = {entry["tab_id"] for entry in get_tabs()}
        try:
            script = """
            on run argv
                tell application "System Events"
                    if (name of first application process whose frontmost is true) is not "octoweb" then
                        error "Octoweb must be frontmost"
                    end if
                    keystroke "e" using command down
                    delay 0.3
                    keystroke "a" using command down
                    keystroke (item 1 of argv)
                    key code 36
                end tell
            end run
            """
            subprocess.run(["osascript", "-e", script, second], check=True, timeout=10)
            tabs = poll(get_tabs, lambda rows: any(row["url"] == second for row in rows))
            expect({entry["tab_id"] for entry in tabs} == before, "address bar edit changed the tab set")
            selected = tab_entry(tabs, tab)
            expect(selected and selected.get("active") and selected["url"] == second,
                   f"edited URL did not land in the selected tab: {selected}")
            tool_text("browser_go_back", {"tab_id": tab})
            landing = exec_js(tab, "location.href")
            expect(landing == first, f"Back did not reach the previous page: {landing}")
        finally:
            # Clean up the extra fixture tab when run against a build with the bug.
            for entry in get_tabs():
                if entry["tab_id"] not in before and entry["url"] == second:
                    close_tab(entry["tab_id"])


FOREGROUND_TESTS = [background_field_keeps_foreground_caret, address_bar_navigation_keeps_selected_tab_and_history]


@test
def trusted_click():
    """Native click: the page sees isTrusted=true and the effect line names the new text."""
    with fixture_tab("trusted_click.html") as tab:
        ref, _ = find_ref(snapshot(tab), "Request access")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": ref}, timeout=15)
        status = js_text(tab, "status")
        expect(status == "trusted-click", f"click was not trusted: status={status!r}")
        activation = js_text(tab, "activation")
        expect(activation in ("true", "unsupported"), f"no user activation after click: {activation!r}")
        expect("Request sent to owner" in outcome.get("new_text", ""),
               f"the outcome should quote the new status text, got: {outcome}")
        notices = snapshot(tab)["notices"]
        expect(any("Request sent to owner" in n for n in notices), f"snapshot lacks role=status text: {notices}")


@test
def hover_fires_menu():
    """Hover fires the element's mouseover listener so JS hover menus open.
    On a background (hidden) tab WebKit can't paint CSS :hover, so hover is
    delivered via synthetic enter events there (trusted native move upgrades a
    visible tab); either way the JS listener must run and reveal the menu."""
    # Unique query defeats WKWebView's in-session memory cache (trusted_click.html
    # is shared with another test; no-store alone doesn't stop the memory cache).
    info = navigate(fixture_url("trusted_click.html") + "?hovtest=1")
    tab = info["tab_id"]
    try:
        tool_text("browser_hover", {"tab_id": tab, "selector": "#hoverzone"}, timeout=15)
        hovered = js_text(tab, "hovered")
        expect(hovered in ("trusted-hover", "synthetic-hover"),
               f"hover listener did not fire: {hovered!r}")
        menu = exec_js(tab, "document.getElementById('menu-status') ? document.getElementById('menu-status').textContent : 'n/a'")
        # menu revealed via JS (see fixture) rather than CSS :hover, so it works on background tabs.
        expect("shown" in menu, f"hover menu did not open: {menu!r}")
    finally:
        close_tab(tab)


@test
def trusted_key_events():
    """Native keys: trusted keydown, Space activates a button, characters insert."""
    with fixture_tab("trusted_key.html") as tab:
        tool_text("browser_press_key", {"tab_id": tab, "key": "a", "selector": "#field"}, timeout=15)
        keys = js_text(tab, "keys")
        expect(keys == "trusted:a", f"keydown not trusted / wrong key: {keys!r}")
        value = exec_js(tab, "document.getElementById('field').value")
        expect("a" in value, f"native key press did not insert the character: {value!r}")
        tool_text("browser_press_key", {"tab_id": tab, "key": "Space", "selector": "#btn"}, timeout=15)
        status = js_text(tab, "btnstatus")
        expect(status == "activated-trusted", f"Space did not activate the button natively: {status!r}")


@test
def press_key_rejects_unknown():
    """A typo'd key name errors instead of pressing garbage."""
    with fixture_tab("basic.html") as tab:
        is_err, _, text = call_tool("browser_press_key", {"tab_id": tab, "key": " \""})
        expect(is_err, f"bogus key must error, got: {text[:200]!r}")
        expect("Unknown key" in text, f"error should say Unknown key: {text[:200]!r}")


@test
def command_shortcuts_copy_and_paste_rich_text():
    """meta+a/c/v run the Edit actions on the tab: a trusted paste event with
    text/html lands in the editor and keeps the formatting. Overwrites the clipboard."""
    with fixture_tab("rich_paste.html") as tab:
        tool_text("browser_press_key", {"tab_id": tab, "key": "a", "modifiers": ["meta"], "selector": "#source"}, timeout=15)
        tool_text("browser_press_key", {"tab_id": tab, "key": "c", "modifiers": ["meta"]}, timeout=15)
        tool_text("browser_press_key", {"tab_id": tab, "key": "v", "modifiers": ["meta"], "selector": "#target"}, timeout=15)
        status = js_text(tab, "pastestatus")
        expect(status == "trusted:html", f"meta+v did not fire a trusted paste with text/html: {status!r}")
        html = exec_js(tab, "document.getElementById('target').innerHTML")
        expect("<b>bold</b>" in html and 'href="https://example.com/"' in html,
               f"pasted content lost its formatting: {html[:300]!r}")


@test
def snapshot_labels_and_state():
    """Snapshot shows <label> text for controls, headings, alerts and hidden-control count."""
    with fixture_tab("labels_state.html") as tab:
        snap = snapshot(tab)
        for name in ("Viewer", "Commenter", "Editor"):
            find_ref(snap, name, role="radio")
        _, editor = find_ref(snap, "Editor", role="radio")
        expect(editor.get("checked") is True, f"checked state missing on Editor radio: {editor}")
        find_ref(snap, "Message (optional)", role="textbox")
        find_ref(snap, "Search query", role="textbox")
        expect(any("You need access" in h for h in snap["headings"]), f"h1 missing: {snap['headings']}")
        expect(any("alert" in n and "Access denied for this account" in n for n in snap["notices"]),
               f"role=alert missing: {snap['notices']}")
        expect(any("present-but-hidden controls" in n for n in snap.get("notes", [])),
               f"hidden toolbar count missing: {snap}")
        expect(not any("Download" in e["name"] for e in snap["elements"]), "hidden buttons must not get @refs")
        find_ref(snap, "Ada Lovelace", role="link")
        find_ref(snap, "Bookmark", role="button")


@test
def effect_feedback_variants():
    """Action results describe the observable effect: text, route, dialog, requests, or silence."""
    with fixture_tab("effects.html") as tab:
        def click(selector):
            return tool_data("browser_click", {"tab_id": tab, "selector": selector}, timeout=15)

        outcome = click("#toast")
        expect("Saved successfully" in outcome.get("new_text", ""), f"toast text not reported: {outcome}")
        outcome = click("#route")
        expect("#/settings" in outcome.get("navigated", {}).get("url", ""), f"SPA route change: {outcome}")
        outcome = click("#fetch")
        expect(any("api/data?src=effect" in q["url"] for q in outcome["requests"]), f"fetch: {outcome}")
        outcome = click("#dialog")
        expect("Confirm the thing" in outcome.get("dialog", ""), f"dialog not reported: {outcome}")
        click("#dlg-close")
        text = tool_text("browser_click", {"tab_id": tab, "selector": "#silent"}, timeout=15)
        expect("no observable change" in text, f"silent click must say so: {text!r}")


@test
def click_reports_navigation():
    """A click that navigates is reported as success naming the new URL, not as a dropped call."""
    with fixture_tab("effects.html") as tab:
        start = time.monotonic()
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#navigate"}, timeout=20)
        elapsed = time.monotonic() - start
        expect("basic.html" in outcome.get("navigated", {}).get("url", ""), f"navigation not reported: {outcome}")
        expect(elapsed < 6, f"navigation report took {elapsed:.1f}s — should not wait for the watchdog")


@test
def click_into_spa_route_waits_for_the_new_view():
    """A click that routes an SPA answers once the new view rendered — a Medium article read empty before."""
    with fixture_tab("spa_slow.html") as tab:
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#open"}, timeout=20)
        landed = outcome.get("navigated", {})
        expect("#/article" in landed.get("url", "") and landed.get("status") in SETTLED,
               f"route change not reported as a settled navigation: {outcome}")
        content = tool_data("browser_get_page_content", {"tab_id": tab})["text"]
        expect("Article body loaded" in content,
               f"click answered before the routed view rendered: {content[:300]!r}")


@test
def navigate_waits_for_api_data():
    """An SPA shell is DOM-quiet while its API call is in flight — navigate must wait for the data."""
    info = navigate(fixture_url("api_shell.html"))
    tab_id = info["tab_id"]
    try:
        content = tool_data("browser_get_page_content", {"tab_id": tab_id})["text"]
        expect("Loaded profile" in content,
               f"navigate returned before the API data rendered ({info['status']}): {content[:300]!r}")
    finally:
        close_tab(tab_id)


@test
def background_tab_runs_animation_frames():
    """MCP tabs are background tabs; a page animating its splash away must still get frames."""
    with fixture_tab("raf_splash.html") as tab:
        is_err, _, text = call_tool("browser_click", {"tab_id": tab, "selector": "#buy"}, timeout=15)
        expect(not is_err and "bought" in js_text(tab, "status"),
               f"click blocked by a splash that never animated away: {text!r}")
        vis = exec_js(tab, "document.visibilityState")
        expect(vis == "visible", f"a driven background tab must render as visible, got {vis!r}")
        tabs = get_tabs()
        expect(not tab_entry(tabs, tab).get("active"), "waking a tab must not show it to the user")


@test
def history_steps_report_landing_or_refuse():
    """go_back/forward and reload answer where the tab settled; go_back on a fresh tab refuses."""
    with fixture_tab("effects.html") as tab:
        is_err, _, text = call_tool("browser_go_back", {"tab_id": tab}, timeout=15)
        expect(is_err and "no earlier page" in text, f"go_back with no history must refuse: {text!r}")
        tool_data("browser_click", {"tab_id": tab, "selector": "#navigate"}, timeout=20)
        for step, page in (("browser_go_back", "effects.html"), ("browser_go_forward", "basic.html"),
                           ("browser_reload", "basic.html")):
            landed = tool_data(step, {"tab_id": tab}, timeout=20)
            expect(page in landed["url"] and landed["status"] in SETTLED,
                   f"{step} must report where it settled: {landed}")


@test
def go_back_across_spa_route_settles_promptly():
    """Back across a pushState entry is no page load; it must not wait out the stale timer (X did)."""
    with fixture_tab("spa.html") as tab:
        tool_data("browser_click", {"tab_id": tab, "selector": "#to-settings"}, timeout=15)
        start = time.monotonic()
        landed = tool_data("browser_go_back", {"tab_id": tab}, timeout=25)
        elapsed = time.monotonic() - start
        expect(landed["status"] in SETTLED and "#/settings" not in landed["url"],
               f"go_back did not settle on the home route: {landed}")
        expect(elapsed < 6, f"go_back across an SPA route took {elapsed:.1f}s")


@test
def wait_networkidle():
    """networkidle waits out an in-flight fetch instead of resolving at once."""
    with fixture_tab("basic.html") as tab:
        exec_js(tab, "(fetch('/api/slow?ms=1200'), 1)")
        start = time.monotonic()
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "networkidle", "timeout_ms": 5000}, timeout=15)
        elapsed = time.monotonic() - start
        expect(waited["status"] == "ready", f"networkidle should resolve ready: {waited}")
        expect(elapsed >= 1.0, f"networkidle resolved in {elapsed:.2f}s with a fetch still in flight")


@test
def click_refuses_unrendered_target():
    """A display:none target is refused, not clicked at (0,0) — where the page's home button sits."""
    with fixture_tab("hidden_target.html") as tab:
        is_err, _, text = call_tool("browser_click", {"tab_id": tab, "selector": "#menu-item"}, timeout=15)
        expect(is_err and "not rendered" in text, f"unrendered target must be refused: {text!r}")
        status = js_text(tab, "status")
        expect("idle" in status, f"a click meant for a hidden item landed elsewhere: {status!r}")


@test
def fill_form_skips_submit_when_a_field_did_not_stick():
    """Submitting after a field was rewritten sends data the caller never meant to send."""
    with fixture_tab("reject_field.html") as tab:
        form = tool_data("browser_fill_form", {"tab_id": tab, "submit": "#go", "fields": [
            {"selector": "#name", "value": "Ada"}, {"selector": "#code", "value": "123456"}]}, timeout=30)
        expect(form["filled"] == 1 and form["submitted"] is False and form.get("problem"),
               f"submit must be skipped: {form}")
        expect("idle" in js_text(tab, "status"), "the form was submitted anyway")


@test
def keystroke_typing_reads_the_field_back():
    """mode:keys reports a value the field refused, like the scripted path does."""
    with fixture_tab("reject_field.html") as tab:
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#short", "text": "abcdef", "mode": "keys"},
                          timeout=20)
        expect(typed.get("text_kept") is False and has_warning(typed, "DID NOT STICK"),
               f"maxlength truncation went unreported: {typed}")


@test
def keystroke_typing_waits_for_a_slow_editor():
    """A slow editor still receiving keystrokes is not reported as rejecting the text.
    6600 keys at 5 ms each (~33 s) outlast both the old fixed 3 s wait and the
    old 30 s ceiling on every MCP call. 5 ms leaves room under the 10 ms/key
    budget for the ~3 ms a CI runner adds to deliver each key."""
    words = "slow editor keystroke " * 300
    with fixture_tab("slow_editor.html") as tab:
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#editor", "text": words, "mode": "keys"},
                          timeout=90)
        expect(typed.get("text_kept") is True, f"a slow editor was reported as failing: {typed}")
        content = js_text(tab, "editor")
        expect(content.count("keystroke") == 300, f"not every keystroke landed: {content[-120:]!r}")


@test
def navigation_that_discards_a_draft_says_so():
    """Typed text a route change throws away is reported by the action that threw it away."""
    with fixture_tab("draft_loss.html") as tab:
        draft = "A reply long enough to matter, typed before switching tabs in the app."
        tool_text("browser_type", {"tab_id": tab, "selector": "#draft", "text": draft}, timeout=30)
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#tab-b"}, timeout=20)
        expect(has_warning(outcome, "TEXT LOST"), f"discarded draft not reported: {outcome}")


@test
def dismiss_overlay_leaves_page_buttons_alone():
    """With no overlay on the page, the page's own Close button is not pressed."""
    with fixture_tab("plain_close.html") as tab:
        out = tool_text("browser_dismiss_overlay", {"tab_id": tab}, timeout=15)
        expect("No dismissible overlay" in out, f"should find nothing to dismiss: {out!r}")
        still = exec_js(tab, "!!document.getElementById('panel')")
        expect(still is True, "the page's own panel was closed")


@test
def waits_see_attribute_only_reveals():
    """text: and selector waits resolve when a reveal only flips attributes."""
    with fixture_tab("reveal.html") as tab:
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "text:Payment confirmed", "timeout_ms": 4000},
                           timeout=15)
        expect(waited["status"] == "ready", f"text wait missed an attribute-only reveal: {waited}")
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "#badge.success", "timeout_ms": 4000}, timeout=15)
        expect(waited["status"] == "ready", f"selector wait missed a class change: {waited}")


@test
def scoped_diff_reports_removals():
    """A within+diff snapshot names refs that left the scope."""
    with fixture_tab("spa.html") as tab:
        ref, _ = find_ref(snapshot(tab, within="#save-form"), "Save", role="button")
        exec_js(tab, "(document.getElementById('save').remove(), 1)")
        diff = snapshot(tab, within="#save-form", diff=True)
        expect(ref in diff.get("removed", []), f"scoped diff did not report {ref} removed: {diff}")


@test
def find_names_the_menu_that_hides_a_match():
    """A control in a closed shadow-DOM menu is reported with the @ref that opens it."""
    with fixture_tab("shadow_menu.html") as tab:
        notes = "\n".join(snapshot(tab, find="Switch to").get("notes", []))
        m = re.search(r'menuitem "Switch to Markdown" .*browser_click (@\d+) button "More options"', notes)
        expect(m, f"closed-menu match not traced to its opener: {notes!r}")
        expect("Repost" not in notes, f"an unrelated page menu was offered as the opener: {notes!r}")
        expect("not displayed in this state" in notes, f"the unrendered top toggle went unreported: {notes!r}")
        tool_text("browser_click", {"tab_id": tab, "selector": m.group(1)}, timeout=15)
        item, _ = find_ref(snapshot(tab, find="Switch to"), "Switch to Markdown", role="menuitem")
        tool_text("browser_click", {"tab_id": tab, "selector": item}, timeout=15)
        expect("markdown" in js_text(tab, "status"), "the menu item was not reachable through the opener")


DOWNLOADS_DIR = os.path.expanduser("~/Downloads")


@contextmanager
def download_target(prefix):
    """Unique filename in ~/Downloads; removed afterwards."""
    import uuid
    name = f"{prefix}-{uuid.uuid4().hex[:8]}.txt"
    path = os.path.join(DOWNLOADS_DIR, name)
    try:
        yield name, path
    finally:
        try:
            os.remove(path)
        except OSError:
            pass


@test
def attachment_click_downloads():
    """Clicking a link to an attachment saves the file and the effect line says so; the tab stays put."""
    with fixture_tab("effects.html") as tab, download_target("octoweb-e2e-click") as (name, path):
        exec_js(tab, f"document.getElementById('download').href = '/api/attachment?name={name}'")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#download"}, timeout=20)
        expect(name in outcome.get("download", ""), f"the click should report the download: {outcome}")
        found = poll(lambda: os.path.exists(path), lambda x: x, attempts=20, delay=0.25)
        expect(found, f"attachment was not saved to {path}")
        info = tool_data("browser_get_page_info", {"tab_id": tab})
        expect("effects.html" in info["url"], f"tab must keep its page after a download, got: {info}")


@test
def attachment_navigate_downloads():
    """browser_navigate to an attachment URL returns promptly with a download note instead of hanging."""
    with fixture_tab("basic.html") as tab, download_target("octoweb-e2e-nav") as (name, path):
        start = time.monotonic()
        landed = navigate(fixture_url(f"api/attachment?name={name}"), tab_id=tab)
        elapsed = time.monotonic() - start
        expect(name in landed.get("download", "") and landed["url"] == fixture_url("basic.html")
               and landed["title"] == "OW Fixture: Basic",
               f"navigate should report the download and keep the page: {landed}")
        for after in (tool_data("browser_get_page_info", {"tab_id": tab}), tab_entry(get_tabs(), tab)):
            expect(after["url"] == fixture_url("basic.html") and after["title"] == "OW Fixture: Basic",
                   f"a download must not change the tab's address or title: {after}")
        expect(elapsed < 10, f"navigate-to-attachment took {elapsed:.1f}s (stale-pending fallback?)")
        found = poll(lambda: os.path.exists(path), lambda x: x, attempts=20, delay=0.25)
        expect(found, f"attachment was not saved to {path}")


@test
def network_sees_beacons_and_images():
    """Resource-timing capture: sendBeacon and <img> loads show up in browser_network_requests."""
    with fixture_tab("effects.html") as tab:
        tool_text("browser_click", {"tab_id": tab, "selector": "#beacon"}, timeout=15)

        def entries():
            return tool_data("browser_network_requests", {"tab_id": tab, "filter": "api/data"})["requests"]

        got = poll(entries, lambda es: any("src=beacon" in e["url"] for e in es) and any("src=img" in e["url"] for e in es))
        expect(any("src=beacon" in e["url"] for e in got), f"beacon not captured: {got}")
        expect(any("src=img" in e["url"] for e in got), f"image load not captured: {got}")


@test
def execute_js_errors_and_timeouts():
    """JS exceptions carry their message; a slow script times out as 'still running', not 'navigated'."""
    with fixture_tab("basic.html") as tab:
        is_err, _, text = call_tool("browser_execute_js",
                                    {"tab_id": tab, "script": "(() => { throw new TypeError('boom from page'); })()"})
        expect(is_err and "boom from page" in text, f"exception message not surfaced: {text!r}")
        start = time.monotonic()
        is_err, _, text = call_tool("browser_execute_js",
                                    {"tab_id": tab, "script": "new Promise(r => setTimeout(r, 3000))", "timeout_ms": 1000},
                                    timeout=15)
        elapsed = time.monotonic() - start
        expect(is_err, f"slow script should time out, got: {text!r}")
        expect("did not finish" in text and "did NOT navigate" in text,
               f"timeout must be reported as a timeout, not a navigation: {text!r}")
        expect(0.9 <= elapsed < 3.0, f"timeout_ms not honoured: {elapsed:.1f}s")


@test
def wait_ready_on_static_page():
    """browser_wait event=ready resolves 'ready' on a static page (regression: phantom 'navigated')."""
    with fixture_tab("basic.html") as tab:
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "ready"}, timeout=15)
        expect(waited["status"] in ("ready", "live"), f"wait ready on static page returned: {waited}")


@test
def get_tabs_paging():
    """browser_get_tabs honours limit and query and always reports total."""
    with fixture_tab("basic.html") as tab:
        page = tool_data("browser_get_tabs", {"limit": 1})
        expect(page["total"] >= 1 and len(page["tabs"]) == 1, f"limit=1 not honoured: {page}")
        text = tool_text("browser_get_tabs", {"query": "basic.html"})
        expect('"total"' in text and "basic.html" in text, f"the tab listing is not readable: {text!r}")
        page = tool_data("browser_get_tabs", {"query": "basic.html", "limit": 200})
        ids = [t["tab_id"] for t in page["tabs"]]
        expect(tab in ids, f"query did not match the fixture tab: {page}")
        expect(all("basic.html" in t["url"] for t in page["tabs"]), f"query returned non-matching tabs: {page}")
        expect(not any(t.get("playing_audio") is False for t in page["tabs"]),
               "false flags should be omitted from tab entries")


@test
def expect_met_and_unmet():
    """`expect` waits for the outcome and reports it in one call — no separate wait."""
    with fixture_tab("spa.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#name", "text": "Ada"})
        # Async success text appears ~600ms after click; expect should wait for it.
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#save", "expect": "text:Saved Ada"},
                            timeout=15)
        expect(outcome.get("expect_met") is True, f"expect-met not reported: {outcome}")
        # An outcome that never happens is reported as unmet, not as success.
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#save", "expect": "text:Nope404"},
                            timeout=15)
        expect(outcome.get("expect_met") is False, f"expect-unmet not reported: {outcome}")


@test
def expect_url_on_route():
    """expect url:<frag> confirms an SPA route change from a click."""
    with fixture_tab("spa.html") as tab:
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#to-settings", "expect": "url:#/settings"},
                            timeout=15)
        expect(outcome.get("expect_met") is True, f"route expect not met: {outcome}")


@test
def wait_for_text():
    """browser_wait event=text:<phrase> resolves when the text appears."""
    with fixture_tab("spa.html") as tab:
        tool_text("browser_type", {"tab_id": tab, "selector": "#name", "text": "Bo"})
        tool_text("browser_click", {"tab_id": tab, "selector": "#save"})
        waited = tool_data("browser_wait", {"tab_id": tab, "event": "text:Saved Bo", "timeout_ms": 4000}, timeout=15)
        expect(waited["status"] == "ready", f"wait for text should be ready: {waited}")
        gone = tool_data("browser_wait", {"tab_id": tab, "event": "text_gone:Saving", "timeout_ms": 4000}, timeout=15)
        expect(gone["status"] == "ready", f"wait text_gone should be ready: {gone}")


@test
def fill_form_batch():
    """browser_fill_form fills fields and submits with an expectation in one call."""
    with fixture_tab("spa.html") as tab:
        args = {
            "tab_id": tab,
            "fields": [{"selector": "#name", "value": "Cy"}, {"selector": "#email", "value": "cy@x.test"}],
            "submit": "#save",
            "expect": "text:Saved Cy",
        }
        form = tool_data("browser_fill_form", args, timeout=20)
        expect(form["filled"] == 2 and all(f["kept"] for f in form["fields"]), f"fill_form field count wrong: {form}")
        expect(form["submitted"] and form.get("submit", {}).get("expect_met") is True,
               f"fill_form submit/expect not verified: {form}")
        text = tool_text("browser_fill_form", args, timeout=20)
        expect("Filled 2/2" in text, f"the text answer lacks the field count: {text!r}")
        vals = exec_js(tab, "document.getElementById('name').value + '|' + document.getElementById('email').value")
        expect(vals == "Cy|cy@x.test", f"fields not actually filled: {vals!r}")


@test
def snapshot_stable_refs_and_diff():
    """Refs stay stable across snapshots; diff returns only what changed."""
    with fixture_tab("spa.html") as tab:
        snap1 = snapshot(tab)
        save_ref, _ = find_ref(snap1, "Save", role="button")
        # Re-snapshot: the same element keeps its @ref.
        snap2 = snapshot(tab)
        save_ref2, _ = find_ref(snap2, "Save", role="button")
        expect(save_ref == save_ref2, f"ref not stable: {save_ref} vs {save_ref2}")
        # Trigger a state change, then diff should surface the new status line, not the whole page.
        tool_text("browser_type", {"tab_id": tab, "selector": "#name", "text": "Di"})
        tool_text("browser_click", {"tab_id": tab, "selector": "#save", "expect": "text:Saved Di"}, timeout=15)
        diff = snapshot(tab, diff=True)
        expect(any("Saved Di" in n for n in diff["notices"]), f"diff should include the new status text: {diff}")
        # The diff must be smaller than the full snapshot.
        expect(len(diff["elements"]) < len(snap1["elements"]),
               f"diff not smaller than full snapshot ({len(diff['elements'])} vs {len(snap1['elements'])})")


@test
def snapshot_within_scope():
    """within scopes the scan to one container."""
    with fixture_tab("spa.html") as tab:
        scoped = snapshot(tab, within="#save-form")
        find_ref(scoped, "Save", role="button")
        expect(not any("Settings" in e["name"] for e in scoped["elements"]),
               f"scoped snapshot leaked outside the container: {scoped}")


@test
def network_response_body():
    """include_body surfaces the JSON payload behind a fetch."""
    with fixture_tab("network.html") as tab:
        tool_data("browser_wait", {"tab_id": tab, "event": "#done", "timeout_ms": 5000}, timeout=15)
        entries = tool_data("browser_network_requests",
                            {"tab_id": tab, "filter": "api/data", "include_body": True})["requests"]
        withbody = [e for e in entries if e.get("body")]
        expect(withbody, f"no response body captured: {entries}")
        expect(any('"value": 42' in e["body"] or '"value":42' in e["body"] for e in withbody),
               f"captured body missing payload: {[e.get('body') for e in withbody]}")
        # Default (no include_body) must NOT carry bodies.
        plain = tool_data("browser_network_requests", {"tab_id": tab, "filter": "api/data"})["requests"]
        expect(all("body" not in e for e in plain), f"body leaked without include_body: {plain}")


@test
def dismiss_overlay_rejects():
    """browser_dismiss_overlay clears a consent wall via Reject, unblocking the page."""
    with fixture_tab("cookie_banner.html") as tab:
        # The CTA is covered by the overlay → a plain click reports occluded.
        is_err, _, text = call_tool("browser_click", {"tab_id": tab, "selector": "#cta"}, timeout=15)
        expect(is_err and "covered" in text.lower(), f"CTA should be occluded by the banner: {text[:200]!r}")
        # Dismiss chooses Reject (not Accept) and the banner leaves.
        out = tool_data("browser_dismiss_overlay", {"tab_id": tab}, timeout=15)
        expect(out["changed"] and "reject" in out.get("target", "").lower(),
               f"dismiss should use the reject control: {out}")
        gone = exec_js(tab, "!document.getElementById('cookie-consent')")
        expect(gone is True, f"overlay not removed: {gone!r}")
        # Now the underlying CTA is clickable.
        tool_text("browser_click", {"tab_id": tab, "selector": "#cta", "expect": "text:bought"}, timeout=15)
        status = js_text(tab, "cta-status")
        expect(status == "bought", f"CTA not reachable after dismiss: {status!r}")


@test
def dismiss_overlay_never_accepts():
    """When only an accept/agree control exists, dismiss reports it and does NOT click."""
    with fixture_tab("cookie_accept_only.html") as tab:
        out = tool_text("browser_dismiss_overlay", {"tab_id": tab}, timeout=15)
        expect("accept" in out.lower() and "not clicking" in out.lower(),
               f"should refuse to auto-accept: {out!r}")
        still = exec_js(tab, "!!document.getElementById('consent')")
        expect(still is True, f"accept-only overlay must be left in place: {still!r}")


# ──────────────────────────────────────────────────────────────────────
# Loads that fail, stall, or never finish
# ──────────────────────────────────────────────────────────────────────

def tab_count():
    return tool_data("browser_get_tabs", {"limit": 1})["total"]


@test
def failed_load_is_an_error_and_leaves_no_tab_behind():
    before = tab_count()
    text, elapsed = timed(tool_error, "browser_navigate", {"url": dead_url()}, timeout=NAVIGATE_TIMEOUT)
    expect(elapsed < 6, f"a refused connection took {elapsed:.1f}s: {text!r}")
    expect(tab_count() == before, "the tab opened for a failed load was left open")
    with fixture_tab("basic.html") as tab:
        text = tool_error("browser_navigate", {"url": dead_url(), "tab_id": tab}, timeout=NAVIGATE_TIMEOUT)
        expect(re.search(rf"tab[ _](id )?{tab}\b", text, re.I), f"the error does not name tab {tab}: {text!r}")
        expect(tab_entry(get_tabs(), tab) is not None, "the caller's own tab was closed")


@test
def reload_fails_while_the_server_is_down_and_recovers():
    with second_server() as server:
        tab = navigate(server.url("basic.html"))["tab_id"]
        try:
            server.stop()
            for _ in range(2):  # the second reload starts from the error page
                text = tool_error("browser_reload", {"tab_id": tab}, timeout=NAVIGATE_TIMEOUT)
                expect("failed" in text.lower() or "-1004" in text, f"reload of a dead server: {text!r}")
            server.start()
            landed = tool_data("browser_reload", {"tab_id": tab}, timeout=NAVIGATE_TIMEOUT)
            expect(landed["status"] in SETTLED and landed["title"] == "OW Fixture: Basic",
                   f"reload after the server came back: {landed}")
            expect(snapshot(tab)["elements"], "the reloaded page has no controls")
        finally:
            close_tab(tab)


@test
def history_step_to_a_dead_server_is_not_a_loaded_page():
    """The page cache may still serve the page; an error page passed off as ready may not."""
    with second_server() as server:
        tab = navigate(server.url("textarea.html"))["tab_id"]
        try:
            navigate(fixture_url("basic.html"), tab)
            tool_data("browser_go_back", {"tab_id": tab}, timeout=NAVIGATE_TIMEOUT)
            tool_data("browser_go_forward", {"tab_id": tab}, timeout=NAVIGATE_TIMEOUT)
            server.stop()
            result = tool_result("browser_go_back", {"tab_id": tab}, NAVIGATE_TIMEOUT)
            if not result.get("isError"):
                landed = result["structuredContent"]
                expect(landed["title"] == "OW Fixture: Textarea", f"go_back to a dead server: {landed}")
        finally:
            close_tab(tab)


@test
def click_on_a_dead_link_reports_a_failed_navigation():
    with fixture_tab("effects.html") as tab:
        exec_js(tab, f"document.getElementById('navigate').href = '{dead_url()}'")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#navigate"}, timeout=20)
        expect(outcome.get("navigated", {}).get("status") == "failed" and outcome["warnings"],
               f"a click that leads nowhere: {outcome}")


@test
def navigate_to_a_hash_of_the_same_page_answers_promptly():
    with fixture_tab("spa.html") as tab:
        landed, elapsed = timed(navigate, fixture_url("spa.html#/settings"), tab)
        expect(elapsed < 6 and "#/settings" in landed["url"], f"hash change took {elapsed:.1f}s: {landed}")
        landed = navigate(fixture_url("spa.html#/settings"), tab)
        expect(landed["status"] in SETTLED, f"loading the same address again: {landed}")


@test
def navigate_to_a_204_says_no_page_came():
    with fixture_tab("basic.html") as tab:
        text, elapsed = timed(tool_error, "browser_navigate", {"tab_id": tab, "url": fixture_url("api/204")},
                              timeout=NAVIGATE_TIMEOUT)
        expect(elapsed < 6 and "sent no page" in text, f"204 after {elapsed:.1f}s: {text!r}")
        info = tool_data("browser_get_page_info", {"tab_id": tab})
        expect(info["url"] == fixture_url("basic.html"), f"the tab must keep its page: {info}")


@test
def a_navigate_that_replaces_another_falls_back_on_the_page_shown():
    with fixture_tab("basic.html") as tab, ThreadPoolExecutor() as pool:
        first = pool.submit(tool_error, "browser_navigate",
                            {"tab_id": tab, "url": fixture_url("api/page?ms=4000")}, NAVIGATE_TIMEOUT)
        time.sleep(0.5)
        text = tool_error("browser_navigate", {"tab_id": tab, "url": fixture_url("api/204")}, timeout=NAVIGATE_TIMEOUT)
        expect("Superseded" in first.result(), f"first navigation: {first.result()!r}")
        expect("sent no page" in text, f"an empty answer after a replaced load: {text!r}")
        info = tool_data("browser_get_page_info", {"tab_id": tab})
        expect(info["url"] == fixture_url("basic.html"), f"the tab must keep its page: {info}")


@test
def navigate_to_a_sound_file_answers_promptly():
    with fixture_tab("basic.html") as tab:
        result, elapsed = timed(tool_result, "browser_navigate", {"tab_id": tab, "url": fixture_url("api/tone.wav")},
                                NAVIGATE_TIMEOUT)
        expect(elapsed < 6, f"a sound file took {elapsed:.1f}s: {result}")
        if not result.get("isError"):
            landed = result["structuredContent"]
            expect(landed["url"].endswith("tone.wav") and landed["status"] in SETTLED, f"sound file: {landed}")


@test
def navigate_follows_a_script_redirect():
    info, elapsed = timed(navigate, fixture_url("redirect.html"))
    try:
        expect(elapsed < 6 and info["status"] in SETTLED, f"redirect took {elapsed:.1f}s: {info}")
        expect(info["url"] == fixture_url("basic.html") and info["title"] == "OW Fixture: Basic",
               f"navigate did not report where the redirect led: {info}")
    finally:
        close_tab(info["tab_id"])


@test
def navigate_download_into_a_new_tab():
    with download_target("octoweb-e2e-newtab") as (name, path):
        landed = navigate(fixture_url(f"api/attachment?name={name}"))
        try:
            expect(name in landed.get("download", "") and landed["tab_id"] > 0, f"download in a new tab: {landed}")
            expect(poll(lambda: os.path.exists(path), bool, attempts=20, delay=0.25), "not saved")
        finally:
            close_tab(landed["tab_id"])


@test
def navigate_refuses_empty_and_unknown_addresses():
    before = tab_count()
    for url in ("", "   "):
        text = tool_error("browser_navigate", {"url": url})
        expect("url is empty" in text, f"empty url: {text!r}")
    text = tool_error("browser_navigate", {"url": "nosuchscheme-octoweb:x"})
    expect("No app registered" in text, f"unknown scheme: {text!r}")
    expect(tab_count() == before, "a refused address opened a tab")


@test
def a_load_over_25_seconds_answers_loading():
    info = tool_data("browser_navigate", {"url": fixture_url("api/page?ms=30000")}, timeout=40)
    try:
        expect(info["status"] == "loading" and info["tab_id"] > 0, f"slow page: {info}")
    finally:
        close_tab(info["tab_id"])


@test
def a_newer_navigation_supersedes_the_one_in_flight():
    with fixture_tab("basic.html") as tab, ThreadPoolExecutor() as pool:
        first = pool.submit(tool_error, "browser_navigate",
                            {"tab_id": tab, "url": fixture_url("api/page?ms=3000")}, NAVIGATE_TIMEOUT)
        time.sleep(0.5)
        landed = navigate(fixture_url("textarea.html"), tab)
        expect(landed["url"] == fixture_url("textarea.html"), f"second navigation: {landed}")
        expect("Superseded" in first.result(), f"first navigation: {first.result()!r}")


@test
def closing_a_loading_tab_answers_the_navigation():
    with fixture_tab("basic.html") as tab, ThreadPoolExecutor() as pool:
        pending = pool.submit(tool_error, "browser_navigate",
                              {"tab_id": tab, "url": fixture_url("api/page?ms=8000")}, NAVIGATE_TIMEOUT)
        time.sleep(0.5)
        start = time.monotonic()
        close_tab(tab)
        text = pending.result()
        expect(text == "Tab closed" and time.monotonic() - start < 2, f"navigation of a closed tab: {text!r}")


@test
def go_forward_without_a_later_page_refuses():
    with fixture_tab("basic.html") as tab:
        text = tool_error("browser_go_forward", {"tab_id": tab})
        expect("no later page" in text and "basic.html" in text, f"go_forward on a fresh tab: {text!r}")


@test
def a_slow_first_byte_still_counts_as_navigation():
    """The server answers after 900 ms: a click, Enter and a select must all wait for it."""
    actions = (
        ("browser_click", {"selector": "#link"}),
        ("browser_press_key", {"selector": "#q", "key": "Enter"}),
        ("browser_select_option", {"selector": "#sel", "value": "b"}),
    )
    for name, args in actions:
        with fixture_tab("slow_nav.html") as tab:
            outcome = tool_data(name, {"tab_id": tab, **args}, timeout=25)
            expect("/submitted" in outcome.get("navigated", {}).get("url", "") and outcome["changed"],
                   f"{name} did not report the navigation: {outcome}")


@test
def a_very_slow_page_is_waited_for():
    """An action's own time limit is 13.5 s; one that is loading a page gets the caller's 29 s."""
    with fixture_tab("slow_nav.html") as tab:
        exec_js(tab, "document.getElementById('link').href = '/submitted?ms=16000&from=link'")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#link"}, timeout=35)
        expect("/submitted" in outcome.get("navigated", {}).get("url", ""), f"a page after 16 s: {outcome}")


@test
def a_slow_answer_without_a_page_is_not_a_navigation():
    with fixture_tab("slow_nav.html") as tab, download_target("octoweb-e2e-slow") as (name, _):
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#empty"}, timeout=25)
        expect("navigated" not in outcome, f"a 204 is no navigation: {outcome}")
        exec_js(tab, f"document.getElementById('file').href = '/api/attachment?ms=900&name={name}'")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#file"}, timeout=25)
        expect(name in outcome.get("download", ""), f"slow attachment: {outcome}")


@test
def select_that_changes_the_route_reports_it():
    with fixture_tab("select_option.html") as tab:
        exec_js(tab, "(document.getElementById('sel').addEventListener('change', "
                     "() => history.pushState({}, '', '#/picked')), 1)")
        outcome = tool_data("browser_select_option", {"tab_id": tab, "selector": "#sel", "value": "beta"})
        expect("#/picked" in outcome.get("navigated", {}).get("url", ""), f"route change: {outcome}")


# ──────────────────────────────────────────────────────────────────────
# Waits, tabs, history and page facts
# ──────────────────────────────────────────────────────────────────────

def wait_for(tab_id, event, timeout_ms=5000):
    return tool_data("browser_wait", {"tab_id": tab_id, "event": event, "timeout_ms": timeout_ms}, timeout=15)


@test
def wait_kinds_and_edges():
    with fixture_tab("basic.html") as tab:
        expect(wait_for(tab, "domcontentloaded")["status"] == "ready", "domcontentloaded")
        expect(wait_for(tab, "text_gone:zzz-not-there")["status"] == "ready", "text_gone")
        waited, elapsed = timed(wait_for, tab, "#never", 0)
        expect(waited["status"] == "timeout" and elapsed < 2, f"timeout_ms 0: {waited} after {elapsed:.1f}s")
        tool_error("browser_wait", {"tab_id": tab, "event": "div["})


@test
def wait_ends_when_another_page_loads():
    with fixture_tab("textarea.html") as tab:
        exec_js(tab, "(setTimeout(() => location.href = 'basic.html', 500), 1)")
        waited = wait_for(tab, "#never", 8000)
        expect(waited["status"] == "navigated" and waited["url"].endswith("basic.html"), f"wait: {waited}")


@test
def wait_and_execute_js_survive_a_route_change():
    with fixture_tab("basic.html") as tab:
        for change in ("replaceState", "pushState"):
            exec_js(tab, f"(setTimeout(() => history.{change}({{}}, '', '?{change}'), 300), "
                         f"setTimeout(() => document.body.append(' after-{change}'), 1100), 1)")
            waited = wait_for(tab, f"text:after-{change}")
            expect(waited["status"] == "ready", f"wait across {change}: {waited}")
            value = exec_js(tab, f"(async () => {{ history.{change}({{}}, '', '?again-{change}'); "
                                 "await new Promise(r => setTimeout(r, 500)); return 'still here'; })()")
            expect(value == "still here", f"script across {change}: {value!r}")


@test
def missing_tab_is_refused_by_every_page_tool():
    current = tool_data("browser_get_current_tab")["tab_id"]
    calls = [
        ("browser_get_page_info", {}), ("browser_get_page_content", {}), ("browser_snapshot", {}),
        ("browser_execute_js", {"script": "1"}), ("browser_click", {"selector": "a"}),
        ("browser_hover", {"selector": "a"}), ("browser_type", {"selector": "a", "text": "x"}),
        ("browser_scroll", {"direction": "down"}), ("browser_press_key", {"key": "Tab"}),
        ("browser_select_option", {"selector": "a", "value": "x"}), ("browser_dismiss_overlay", {}),
        ("browser_screenshot", {}), ("browser_console_messages", {}), ("browser_network_requests", {}),
        ("browser_reload", {}), ("browser_go_back", {}), ("browser_go_forward", {}), ("browser_wait", {}),
        ("browser_switch_tab", {}), ("browser_close_tab", {}), ("browser_start_video", {}),
        ("browser_stop_video", {}), ("browser_control_animations", {"action": "pause"}),
    ]
    for name, args in calls:
        text = tool_error(name, {"tab_id": 99999, **args})
        expect("not found" in text.lower(), f"{name} on a missing tab: {text!r}")
    tool_error("browser_close_tab", {"tab_id": 0})
    expect(tool_data("browser_get_current_tab")["tab_id"] == current, "a refused call changed the current tab")


@test
def get_tabs_limit_zero_and_no_match():
    with fixture_tab("basic.html"):
        page = tool_data("browser_get_tabs", {"limit": 0})
        expect(len(page["tabs"]) == 1, f"limit 0 is read as 1: {page}")
        page = tool_data("browser_get_tabs", {"query": "zzz-no-such-tab"})
        expect(page == {"total": 0, "tabs": []}, f"a query without a match: {page}")


@test
def searched_tabs_are_read_side_by_side():
    with fixture_tab("basic.html") as one, fixture_tab("textarea.html") as two, ThreadPoolExecutor() as pool:
        listed = {t["tab_id"] for t in get_tabs(query=FIXTURE_BASE)}
        expect({one, two} <= listed, f"tabs missing from the search: {listed}")
        pages = list(pool.map(lambda tab: tool_data("browser_get_page_content", {"tab_id": tab, "limit": 0}),
                              (one, two)))
        for page, needle in zip(pages, ("Basic Fixture Heading", "Textarea Fixture")):
            expect(needle in page["text"] and "next_offset" not in page, f"{needle}: {page}")


@test
def history_lists_newest_first_and_feeds_navigate():
    marker = f"hist{int(time.time() * 1000)}"
    with fixture_tab("basic.html") as tab:
        navigate(fixture_url(f"basic.html?{marker}-older"), tab)
        navigate(fixture_url(f"textarea.html?{marker}-newer"), tab)
        pages = tool_data("browser_get_history", {"limit": 50})["pages"]
        ours = [p for p in pages if marker in p["url"]]
        expect([p["url"].rsplit("-", 1)[1] for p in ours] == ["newer", "older"], f"history order: {ours}")
        expect(all(re.search(r"T\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)$", p["visited_at"]) for p in ours),
               f"visited_at is not RFC 3339: {ours}")
        expect(len(tool_data("browser_get_history", {"limit": 1})["pages"]) == 1, "limit 1")
        expect(tool_data("browser_get_history", {"limit": 0})["pages"] == [], "limit 0")
        landed = navigate(ours[0]["url"], tab)
        expect(landed["title"] == "OW Fixture: Textarea", f"history url did not load: {landed}")


@test
def history_search_finds_page_text():
    word = f"quokka{int(time.time() * 1000)}"
    with fixture_tab(f"submitted?word={word}"):
        hits = poll(lambda: tool_data("browser_search_history_content", {"query": word})["pages"], bool,
                    attempts=20, delay=0.5)
        expect(hits and word in hits[0]["url"] and word in hits[0].get("snippet", ""), f"no hit: {hits}")
    for query in ("zzz-never-written-zzz", ""):
        pages = tool_data("browser_search_history_content", {"query": query})["pages"]
        expect(pages == [], f"query {query!r} found: {pages}")


@test
def page_info_carries_the_description_when_there_is_one():
    with fixture_tab("described.html") as tab:
        info = tool_data("browser_get_page_info", {"tab_id": tab})
        expect(info.get("description") == 'A "quoted" summary ' + chr(0x1F600), f"description: {info}")
    with fixture_tab("basic.html") as tab:
        info = tool_data("browser_get_page_info", {"tab_id": tab})
        expect("description" not in info, f"a page without a description: {info}")


# ──────────────────────────────────────────────────────────────────────
# Typing and filling
# ──────────────────────────────────────────────────────────────────────

@test
def typing_into_a_field_that_syncs_the_address():
    with fixture_tab("url_sync.html") as tab:
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#q", "text": "ada lovelace"}, timeout=15)
        expect(typed.get("text_kept") is True, f"readback lost to replaceState: {typed}")
        form = tool_data("browser_fill_form", {"tab_id": tab, "submit": "#go", "expect": "text:Results", "fields": [
            {"selector": "#q", "value": "grace"}, {"selector": "#r", "value": "hopper"}]}, timeout=20)
        expect(form["filled"] == 2 and form["submitted"] and form["submit"].get("expect_met") is True,
               f"a URL-syncing form did not submit: {form}")


@test
def typing_that_loads_another_page_says_how_far_it_got():
    for _ in range(3):
        with fixture_tab("type_navigates.html") as tab:
            typed = tool_data("browser_type", {"tab_id": tab, "selector": "#f", "text": "123456789012"}, timeout=20)
            expect(typed.get("text_kept") is False and has_warning(typed, "of 12"), f"cut-short typing: {typed}")


@test
def fill_form_stops_at_a_field_that_loads_another_page():
    with fixture_tab("type_navigates.html") as tab:
        form = tool_data("browser_fill_form", {"tab_id": tab, "submit": "#go", "fields": [
            {"selector": "#a", "value": "one"}, {"selector": "#f", "value": "two"},
            {"selector": "#b", "value": "three"}]}, timeout=20)
        expect(form["submitted"] is False and len(form["fields"]) == 2 and form.get("problem", "").startswith("Stopped"),
               f"filling went on into another page: {form}")
        expect("from=typing" in exec_js(tab, "location.href"), "the submit button was clicked")


@test
def fill_form_stops_at_a_field_that_submits_slowly():
    """The field still holds its text in the old page while the server takes its time."""
    with fixture_tab("slow_nav.html") as tab:
        exec_js(tab, "(document.getElementById('q').addEventListener('input', "
                     "e => e.target.value === 'two' && e.target.form.submit()), 1)")
        form = tool_data("browser_fill_form", {"tab_id": tab, "submit": "#link", "fields": [
            {"selector": "#q", "value": "two"}, {"selector": "#q", "value": "three"}]}, timeout=25)
        expect(form["submitted"] is False and len(form["fields"]) == 1 and form.get("problem", "").startswith("Stopped"),
               f"filling went on into another page: {form}")


@test
def fill_form_reports_an_unusable_submit_control():
    with fixture_tab("spa.html") as tab:
        exec_js(tab, "(() => { const c = document.createElement('div'); c.style.cssText = "
                     "'position:fixed;left:0;top:0;width:100%;height:100%'; c.id = 'cover'; "
                     "document.body.appendChild(c); })()")
        for submit in ("#nope", "#save"):
            form = tool_data("browser_fill_form", {"tab_id": tab, "submit": submit,
                                                   "fields": [{"selector": "#name", "value": "Eve"}]}, timeout=20)
            expect(form["filled"] == 1 and form["submitted"] is False and form.get("problem")
                   and "submit" not in form, f"submit {submit}: {form}")


@test
def checkbox_radio_button_and_file_are_not_typed_into():
    with fixture_tab("controls.html") as tab:
        for control in ("check", "radio", "button", "file"):
            read = f"String(document.getElementById('{control}').getAttribute('value'))"
            before = exec_js(tab, read)
            tool_error("browser_type", {"tab_id": tab, "selector": f"#{control}", "text": "true"})
            form = tool_data("browser_fill_form", {"tab_id": tab, "submit": "#go",
                                                   "fields": [{"selector": f"#{control}", "value": "true"}]})
            expect(form["filled"] == 0 and form["submitted"] is False and form["fields"][0]["kept"] is False,
                   f"{control} counted as filled: {form}")
            expect(exec_js(tab, read) == before, f"the value attribute of {control} was overwritten")
        expect(exec_js(tab, "window.__submits") == 0, "the form was submitted")


@test
def empty_text_clears_a_field():
    for page, selector, read in (("textarea.html", "#ta", "document.getElementById('ta').value"),
                                 ("contenteditable.html", "#editor",
                                  "document.getElementById('editor').textContent")):
        with fixture_tab(page) as tab:
            tool_data("browser_type", {"tab_id": tab, "selector": selector, "text": "to be removed"})
            typed = tool_data("browser_type", {"tab_id": tab, "selector": selector, "text": ""})
            expect(typed.get("text_kept") is True and exec_js(tab, read) == "", f"{page} not cleared: {typed}")


@test
def text_over_300_characters_is_entered_at_once():
    """300 characters are typed key by key, about half a minute of it; 301 are not."""
    with fixture_tab("textarea.html") as tab:
        exec_js(tab, "(window.__keys = 0, document.getElementById('ta').addEventListener('keydown', "
                     "() => window.__keys++), 1)")
        for length, keys in ((301, 0), (300, 300)):
            typed = tool_data("browser_type", {"tab_id": tab, "selector": "#ta", "text": "a" * length}, timeout=60)
            expect(typed.get("text_kept") is True and exec_js(tab, "window.__keys") == keys,
                   f"{length} characters: {exec_js(tab, 'window.__keys')} keydown events, {typed}")


@test
def typing_reaches_iframe_and_shadow_root_fields():
    for page, setup, read in (
        ("iframe_outer.html", "frames[0].document.body", "frames[0].document.getElementById('in').value"),
        ("shadow_dom.html", "document.getElementById('host').shadowRoot",
         "document.getElementById('host').shadowRoot.getElementById('in').value"),
    ):
        with fixture_tab(page) as tab:
            wait_for(tab, "ready")
            exec_js(tab, f"(() => {{ const i = document.createElement('input'); i.id = 'in'; "
                         f"i.setAttribute('aria-label', 'Nested field'); {setup}.appendChild(i); }})()")
            ref, _ = find_ref(snapshot(tab), "Nested field", role="textbox")
            for mode, text in (({}, "paced"), ({"mode": "keys"}, "native")):
                typed = tool_data("browser_type", {"tab_id": tab, "selector": ref, "text": text, **mode})
                value = exec_js(tab, read)
                expect(typed.get("text_kept") is True and value == text, f"{page} {mode}: {value!r}, {typed}")


@test
def date_and_number_inputs_report_what_they_took():
    with fixture_tab("basic.html") as tab:
        exec_js(tab, "(() => { for (const type of ['date', 'number']) { const i = document.createElement('input'); "
                     "i.type = type; i.id = type; document.body.appendChild(i); } })()")
        for selector, text, kept in (("#date", "2026-12-25", True), ("#date", "25.12.2026", False),
                                     ("#number", "abc", False)):
            typed = tool_data("browser_type", {"tab_id": tab, "selector": selector, "text": text})
            expect(typed.get("text_kept") is kept, f"{selector} <- {text!r}: {typed}")


@test
def field_removed_while_typing_is_reported():
    with fixture_tab("textarea.html") as tab:
        exec_js(tab, "(() => { let n = 0; const ta = document.getElementById('ta'); ta.addEventListener('input', () => { "
                     "if (++n === 5) { const next = document.createElement('textarea'); next.id = 'next'; "
                     "ta.replaceWith(next); } }); })()")
        typed = tool_data("browser_type", {"tab_id": tab, "selector": "#ta", "text": "Ada Lovelace"}, timeout=15)
        expect(typed.get("text_kept") is False and has_warning(typed, "of 12"), f"removed field: {typed}")
        expect(field_value(tab, "next") == "", "typing went on in the replacement field")


@test
def bad_typing_parameters_change_nothing():
    with fixture_tab("textarea.html") as tab:
        for name, args, needle in (
            ("browser_type", {"selector": "#ta", "text": "x", "mode": "fast"}, "mode must be"),
            ("browser_type", {"selector": "", "text": "x"}, "selector is empty"),
            ("browser_fill_form", {"fields": []}, "fields is empty"),
        ):
            text = tool_error(name, {"tab_id": tab, **args})
            expect(needle in text, f"{name} {args}: {text!r}")
        expect(field_value(tab, "ta") == "", "a refused call typed")


@test
def disconnected_client_stops_the_form():
    """Each field takes about 6 s to type; the client leaves during the first."""
    with fixture_tab("url_sync.html") as tab:
        payload, headers = rpc_request("tools/call", {"name": "browser_fill_form", "arguments": {
            "tab_id": tab, "submit": "#go",
            "fields": [{"selector": "#q", "value": "a" * 60}, {"selector": "#r", "value": "b" * 60}]}})
        url = urlparse(MCP_URL)
        client = http.client.HTTPConnection(url.hostname, url.port, timeout=DEFAULT_TIMEOUT)
        client.request("POST", url.path, json.dumps(payload),
                       {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
                        **headers})
        started = poll(lambda: field_value(tab, "q"), bool, attempts=20, delay=0.2)
        expect(started, "typing never started")
        client.close()
        time.sleep(1)
        left = field_value(tab, "q")
        time.sleep(2)
        expect(field_value(tab, "q") == left and len(left) < 60, "typing went on after the client left")
        time.sleep(4)
        expect(field_value(tab, "r") == "" and js_text(tab, "result") == "",
               "the form was filled on or submitted after the client left")


# ──────────────────────────────────────────────────────────────────────
# Clicks, keys, selects, scrolling and overlays
# ──────────────────────────────────────────────────────────────────────

@test
def every_kind_of_expect_can_be_met():
    with fixture_tab("spa.html") as tab:
        for condition in ("text:Saved Zed", "Saved Zed", "text_gone:Saving", "gone:Saving",
                          "selector:#result[role=status]", "css:#result[role=status]", "selector_gone:#result:not([role])"):
            exec_js(tab, "(() => { const r = document.getElementById('result'); r.textContent = ''; "
                         "r.removeAttribute('role'); document.getElementById('name').value = 'Zed'; })()")
            outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#save", "expect": condition},
                                timeout=15)
            expect(outcome.get("expect_met") is True, f"{condition}: {outcome}")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#to-settings", "expect": "url:settings"},
                            timeout=15)
        expect(outcome.get("expect_met") is True, f"url: {outcome}")


@test
def expect_met_the_moment_the_pointer_arrives_is_no_old_state():
    with fixture_tab("effects.html") as tab:
        exec_js(tab, "(document.getElementById('silent').addEventListener('mouseover', "
                     "() => document.body.append('Opened at once')), 1)")
        outcome = tool_data("browser_hover", {"tab_id": tab, "selector": "#silent", "expect": "text:Opened at once"},
                            timeout=15)
        expect(outcome.get("expect_met") is True and not has_warning(outcome, "already true"), f"instant menu: {outcome}")


@test
def expect_that_already_held_is_called_out():
    with fixture_tab("effects.html") as tab:
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#silent", "expect": "text:Effects Fixture"},
                            timeout=15)
        expect(has_warning(outcome, "already true"), f"an empty confirmation: {outcome}")


@test
def click_on_a_blank_target_link_names_the_new_tab():
    with fixture_tab("basic.html") as tab:
        exec_js(tab, "(document.getElementById('self-link').target = '_blank', 1)")
        outcome = tool_data("browser_click", {"tab_id": tab, "selector": "#self-link"}, timeout=15)
        opened = outcome.get("opened_tab")
        try:
            expect(opened and opened != tab and outcome["changed"], f"new tab not reported: {outcome}")
            expect(tab_entry(get_tabs(), opened) is not None, f"tab {opened} is not listed")
        finally:
            if opened:
                close_tab(opened)


@test
def actions_in_one_tab_take_turns_and_tabs_run_side_by_side():
    def click(tab, selector, expected):
        return tool_data("browser_click", {"tab_id": tab, "selector": selector, "expect": f"text:{expected}"},
                         timeout=15)

    with fixture_tab("queue.html") as tab, fixture_tab("queue.html") as other, ThreadPoolExecutor() as pool:
        slow = pool.submit(click, tab, "#a", "Alpha finished")
        time.sleep(0.2)
        quick = pool.submit(click, tab, "#b", "Bravo finished")
        for pending, own, foreign in ((slow, "Alpha", "Bravo"), (quick, "Bravo", "Alpha")):
            outcome = pending.result()
            new_text = outcome.get("new_text", "")
            expect(outcome.get("expect_met") is True and own in new_text and foreign not in new_text,
                   f"the {own} click got another action's readback: {outcome}")
        gap = exec_js(tab, "window.__clicks.b - window.__clicks.a")
        expect(gap >= 1400, f"the second action started {gap} ms after the first, before it was done")
        exec_js(tab, "(window.__clicks = {}, document.getElementById('out').textContent = '', 1)")
        list(pool.map(lambda t: click(t, "#a", "Alpha finished"), (tab, other)))
        stamps = [exec_js(t, "window.__clicks.a") for t in (tab, other)]
        expect(abs(stamps[0] - stamps[1]) < 1200, f"tabs waited for each other: {stamps}")


@test
def select_by_label_value_and_refusals():
    with fixture_tab("select_option.html") as tab:
        def pick(value):
            return tool_data("browser_select_option", {"tab_id": tab, "selector": "#sel", "value": value})

        pick("Beta")
        expect(js_text(tab, "status") == "beta", "choice by visible label")
        for selector, value, needle in (("#sel", "delta", "no option"), ("h1", "alpha", "not a <select>")):
            text = tool_error("browser_select_option", {"tab_id": tab, "selector": selector, "value": value})
            expect(needle in text, f"{selector} {value}: {text!r}")

        def select_element():
            return next(e for e in snapshot(tab)["elements"] if e.get("options"))

        pick(select_element()["options"][2]["value"])
        element = select_element()
        expect(element.get("value", "").lower() == "gamma" and js_text(tab, "status") == "gamma",
               f"an option taken from the snapshot: {element}")
        exec_js(tab, "(document.getElementById('sel').disabled = true, 1)")
        text = tool_error("browser_select_option", {"tab_id": tab, "selector": "#sel", "value": "alpha"})
        expect("disabled" in text, f"disabled select: {text!r}")


@test
def select_without_a_handler_changes_and_a_restored_one_says_so():
    with fixture_tab("controls.html") as tab:
        outcome = tool_data("browser_select_option", {"tab_id": tab, "selector": "#plain", "value": "b"})
        expect(outcome["changed"] is True and not outcome["warnings"], f"plain select: {outcome}")
        outcome = tool_data("browser_select_option", {"tab_id": tab, "selector": "#restore", "value": "b"})
        expect(has_warning(outcome, "DID NOT STICK"), f"a select that restores itself: {outcome}")


@test
def hover_answers_with_data():
    info = navigate(fixture_url("trusted_click.html") + "?hovdata=1")
    tab = info["tab_id"]
    try:
        outcome = tool_data("browser_hover", {"tab_id": tab, "selector": "#hoverzone", "expect": "text:shown"},
                            timeout=15)
        expect(outcome.get("expect_met") is True and outcome.get("target"), f"hover: {outcome}")
        tool_error("browser_hover", {"tab_id": tab, "selector": "#menu"}, timeout=15)
    finally:
        close_tab(tab)


@test
def press_key_submits_moves_focus_and_shifts():
    with fixture_tab("spa.html") as tab:
        tool_data("browser_press_key", {"tab_id": tab, "selector": "#name", "key": "A", "modifiers": ["shift"]})
        expect(field_value(tab, "name") == "A", "shift+A did not insert A")
        outcome = tool_data("browser_press_key", {"tab_id": tab, "key": "Tab"})
        expect("email" in outcome.get("focus", ""), f"Tab: {outcome}")
    with fixture_tab("form_submit.html") as tab:
        outcome = tool_data("browser_press_key", {"tab_id": tab, "selector": "#q", "key": "Enter",
                                                  "expect": "text:submitted"}, timeout=20)
        expect("navigated" in outcome and outcome.get("expect_met") is True, f"Enter: {outcome}")


@test
def modifier_names_are_accepted_in_either_spelling():
    with fixture_tab("textarea.html") as tab:
        exec_js(tab, "(() => { window.__mods = []; document.getElementById('ta').addEventListener('keydown', "
                     "e => window.__mods.push(e.key + ':' + e.metaKey + e.ctrlKey)); })()")
        for name in ("Control", "ctrl"):
            tool_data("browser_press_key", {"tab_id": tab, "selector": "#ta", "key": "a", "modifiers": [name]})
        seen = [m for m in exec_js(tab, "window.__mods") if m.startswith("a:")]
        expect(seen == ["a:falsetrue"] * 2, f"modifiers that reached the page: {seen}")
        # Select all is an editing command: the page sees its effect, not the key.
        for name in ("Meta", "meta"):
            exec_js(tab, "(() => { const t = document.getElementById('ta'); t.value = 'abc'; t.setSelectionRange(3, 3); })()")
            tool_data("browser_press_key", {"tab_id": tab, "selector": "#ta", "key": "a", "modifiers": [name]})
            marked = exec_js(tab, "(t => [t.selectionStart, t.selectionEnd])(document.getElementById('ta'))")
            expect(marked == [0, 3], f"{name}+a selected {marked}")
        exec_js(tab, "(document.getElementById('ta').value = '', 1)")
        text = refused("browser_press_key", {"tab_id": tab, "selector": "#ta", "key": "b", "modifiers": ["hyper"]})
        expect(field_value(tab, "ta") == "", f"an unknown modifier still pressed the key: {text!r}")


@test
def scroll_positions_at_both_ends():
    with fixture_tab("basic.html") as tab:
        def scroll(direction, **args):
            return tool_data("browser_scroll", {"tab_id": tab, "direction": direction, **args})

        expect(scroll("down", pixels=0)["top"] == 0, "down 0 moved")
        end = scroll("down", pixels=1_000_000)
        expect(end["top"] == end["max"] > 0 and end["at_bottom"], f"down past the end: {end}")
        up = scroll("up", pixels=300)
        expect(up["top"] == end["max"] - 300 and not up["at_bottom"], f"up: {up}")
        expect(scroll("top")["top"] == 0, "top")
        text = tool_error("browser_scroll", {"tab_id": tab, "direction": "left"})
        expect("direction" in text.lower(), f"left: {text!r}")


@test
def dismiss_overlay_answers_with_data():
    for page, warnings in (("cookie_accept_only.html", 1), ("plain_close.html", 0)):
        with fixture_tab(page) as tab:
            out = tool_data("browser_dismiss_overlay", {"tab_id": tab}, timeout=15)
            expect(out["changed"] is False and len(out["warnings"]) == warnings, f"{page}: {out}")


# ──────────────────────────────────────────────────────────────────────
# Reading: network, console, snapshot, scripts, content, pictures
# ──────────────────────────────────────────────────────────────────────

MILLISECONDS = r"T\d\d:\d\d:\d\d\.\d{3}"


@test
def network_flags_tell_failures_from_opaque_answers():
    with fixture_tab("network.html") as tab:
        wait_for(tab, "#done")
        exec_js(tab, f"""(async () => {{
          await fetch('http://localhost:{FIXTURE_PORT}/api/data?src=nocors', {{mode: 'no-cors'}});
          await fetch('{dead_url()}?src=refused').catch(() => 0);
          await fetch('/missing?src=notfound');
        }})()""")

        def requests(**args):
            return tool_data("browser_network_requests", {"tab_id": tab, **args})["requests"]

        def one(needle):
            found = [e for e in requests() if needle in e["url"]]
            expect(found, f"{needle} not captured: {requests()}")
            return found[0]

        opaque = one("src=nocors")
        expect(not opaque.get("failed") and "status" not in opaque, f"a no-cors fetch that went through: {opaque}")
        refused_entry = one("src=refused")
        expect(refused_entry.get("failed") is True and refused_entry.get("error"), f"refused: {refused_entry}")
        missing = one("src=notfound")
        expect(missing.get("failed") is True and missing.get("status") == 404, f"404: {missing}")
        everything = requests(limit=0)
        expect(len(everything) >= 5, f"limit 0 means all entries: {everything}")
        expect(requests(limit=1) == everything[-1:], "limit 1 is not the newest entry")
        expect(requests(filter="zzz-no-request") == [], "a filter without a match")
        expect(all(re.search(MILLISECONDS, e["time"]) for e in everything), f"times lack ms: {everything}")


@test
def cut_response_body_is_marked():
    with fixture_tab("basic.html") as tab:
        exec_js(tab, "Promise.all([fetch('/api/big').then(r => r.text()), "
                     "fetch('/api/data?src=small').then(r => r.text())]).then(() => 1)")

        def bodies():
            return tool_data("browser_network_requests",
                             {"tab_id": tab, "filter": "/api/", "include_body": True})["requests"]

        got = poll(bodies, lambda es: len([e for e in es if e.get("body")]) == 2)
        by_size = sorted(got, key=lambda e: len(e.get("body", "")))
        expect(len(by_size) == 2 and not by_size[0].get("body_truncated")
               and by_size[1].get("body_truncated") is True and len(by_size[1]["body"]) < BIG_BODY_CHARS,
               f"body_truncated: {[(e['url'], len(e.get('body', '')), e.get('body_truncated')) for e in got]}")


@test
def console_level_and_limit():
    with fixture_tab("console_log.html") as tab:
        def messages(**args):
            return tool_data("browser_console_messages", {"tab_id": tab, **args})["messages"]

        everything = poll(lambda: messages(limit=0),
                          lambda es: any("uncaught" in e["text"] for e in es))
        expect(len(everything) >= 4, f"limit 0 means all entries: {everything}")
        expect(messages(limit=1) == everything[-1:], "limit 1 is not the newest entry")
        errors = messages(level="error")
        expect(errors and errors == [e for e in everything if e["level"] == "error"], f"level error: {errors}")
        expect(all(re.search(MILLISECONDS, e["time"]) for e in everything), f"times lack ms: {everything}")
        text = refused("browser_console_messages", {"tab_id": tab, "level": "warning"})
        expect("warn" in text, f"the refusal does not name the levels: {text!r}")


@test
def snapshot_limit_within_and_text_agree_with_data():
    with fixture_tab("basic.html") as tab:
        total = snapshot(tab)["total"]
        for limit in (1, total):
            result = tool_result("browser_snapshot", {"tab_id": tab, "limit": limit}, 15)
            data = result["structuredContent"]
            text = result["content"][0]["text"]
            listed = [ln for ln in text.splitlines() if ln.lstrip().startswith("@")]
            expect(len(listed) == len(data["elements"]) == limit and data["total"] == total,
                   f"limit {limit}: {data} / {text!r}")
            dropped = any("showing first" in n for n in data.get("notes", []))
            expect(dropped == (limit < total), f"limit {limit} of {total}: {data.get('notes')}")
        for within in ("#nope", "@9999", "[["):
            text = tool_error("browser_snapshot", {"tab_id": tab, "within": within})
            expect("no element matched" in text, f"within {within!r}: {text!r}")


@test
def snapshot_text_names_scope_removals_and_no_match():
    with fixture_tab("spa.html") as tab:
        ref, _ = find_ref(snapshot(tab, within="#save-form"), "Save", role="button")
        exec_js(tab, "(document.getElementById('save').remove(), 1)")
        text = tool_text("browser_snapshot", {"tab_id": tab, "within": "#save-form", "diff": True})
        expect("within: #save-form" in text and re.search(rf"removed \([^)]*{ref}\b", text), f"diff text: {text!r}")
        text = tool_text("browser_snapshot", {"tab_id": tab, "find": "zzz-nothing"})
        expect("no elements matching" in text, f"no-match text: {text!r}")
        text = tool_text("browser_reload", {"tab_id": tab}, timeout=20)
        expect("Reloaded" in text and re.search(r"ready|live|partial", text), f"reload text: {text!r}")
        text = tool_text("browser_scroll", {"tab_id": tab, "direction": "top"})
        expect("scrollTop 0 of" in text, f"scroll text: {text!r}")


@test
def snapshot_states_of_controls():
    with fixture_tab("basic.html") as tab:
        exec_js(tab, "(document.body.innerHTML = '<button disabled>Off</button><input aria-label=Must required>"
                     "<input aria-label=Fixed readonly value=v><input type=checkbox aria-label=Box>"
                     "<input type=password aria-label=Secret value=hunter2>', 1)")
        snap = snapshot(tab)
        by_name = {e["name"]: e for e in snap["elements"]}
        expect(by_name["Off"].get("disabled") is True, f"disabled: {snap}")
        expect(by_name["Must"].get("required") is True and "value" not in by_name["Must"], f"required: {snap}")
        expect(by_name["Fixed"].get("readonly") is True and by_name["Fixed"].get("value") == "v", f"readonly: {snap}")
        expect(by_name["Box"].get("checked") is False, f"unchecked: {snap}")
        expect("value" not in by_name["Secret"] and "hunter2" not in json.dumps(snap), f"password leaked: {snap}")


@test
def page_that_redefines_to_json_is_still_readable():
    with fixture_tab("console_log.html") as tab:
        exec_js(tab, "(Array.prototype.toJSON = () => 'broken', 1)")
        expect(isinstance(snapshot(tab)["elements"], list), "snapshot")
        messages = tool_data("browser_console_messages", {"tab_id": tab})["messages"]
        expect(any("fixture-log-message" in m["text"] for m in messages), f"console: {messages}")
        tool_data("browser_network_requests", {"tab_id": tab})


@test
def snapshot_refs_fill_and_submit_a_form():
    with fixture_tab("spa.html") as tab:
        snap = snapshot(tab)
        name, _ = find_ref(snap, "name", role="textbox")
        email, _ = find_ref(snap, "email", role="textbox")
        save, _ = find_ref(snap, "Save", role="button")
        args = {"tab_id": snap["tab_id"], "submit": save, "expect": "text:Saved Ida",
                "fields": [{"selector": name, "value": "Ida"}, {"selector": email, "value": "ida@x.test"}]}
        form = tool_data("browser_fill_form", args, timeout=20)
        expect(form["submitted"] and form["submit"].get("expect_met") is True
               and [f["selector"] for f in form["fields"]] == [name, email], f"form by refs: {form}")
        args["fields"][1]["selector"] = "@9999"
        form = tool_data("browser_fill_form", args, timeout=20)
        expect(form["submitted"] is False and form.get("problem"), f"unknown ref: {form}")


@test
def execute_js_edge_values_and_failures():
    with fixture_tab("basic.html") as tab:
        for script, value in (("null", None), ("NaN", None), ("Infinity", None), ("() => 1", None),
                              ("Symbol()", None), ("0", 0), ("''", ""), ("false", False), ("[]", []),
                              ("new Map([[1, 2]])", {}), ("new Date(0)", "1970-01-01T00:00:00.000Z")):
            got = exec_js(tab, script)
            expect(got == value and type(got) is type(value), f"{script} came back as {got!r}")
        big = exec_js(tab, "Array(1024).fill('x'.repeat(1024))")
        expect(len(big) == 1024 and len(big[-1]) == 1024, "1 MB was not returned whole")
        for script, needle in (("1n", "BigInt"), ("(() => { const o = {}; o.o = o; return o })()", "cyclic"),
                               ("Promise.reject(new Error('rejected here'))", "rejected here"),
                               ("var a = 1; a", "SyntaxError"),
                               ("(() => { let d = []; for (let i = 0; i < 200; i++) d = [d]; return d })()", "flatten")):
            text = tool_error("browser_execute_js", {"tab_id": tab, "script": script})
            expect(needle.lower() in text.lower(), f"{script}: {text[:200]!r}")


@test
def content_pages_join_to_the_whole_text():
    with fixture_tab("basic.html") as tab:
        # An emoji (two UTF-16 units) and a combining accent, to be cut across pages.
        exec_js(tab, "(document.body.append((' ' + String.fromCodePoint(0x1F600) + ' e' + "
                     "String.fromCodePoint(0x301)).repeat(8)), 1)")

        def window(**args):
            return tool_data("browser_get_page_content", {"tab_id": tab, **args})

        def inner(text):
            return text.removeprefix("<untrusted>\n").removesuffix("</untrusted>")

        whole = window(limit=0)
        parts, offset = [], 0
        while offset is not None:
            page = window(offset=offset, limit=7)
            parts.append(inner(page["text"]))
            offset = page.get("next_offset")
        expect("".join(parts) == inner(whole["text"]), f"joined pages differ: {parts} != {whole['text']!r}")
        exact = window(limit=whole["total"])
        expect("next_offset" not in exact, f"limit equal to total: {exact}")
        expect(window(limit=1).get("next_offset") == 1, "limit 1")


@test
def full_page_screenshot_is_taller_than_the_viewport():
    with fixture_tab("basic.html") as tab:
        heights = []
        for full_page in (False, True):
            result = tool_result("browser_screenshot", {"tab_id": tab, "full_page": full_page}, 20)
            expect(not result.get("isError"), f"screenshot: {result}")
            shot = result["structuredContent"]
            png = base64.b64decode(next(c["data"] for c in result["content"] if c["type"] == "image"))
            expect(struct.unpack(">II", png[16:24]) == (shot["width"], shot["height"]), f"PNG size differs: {shot}")
            heights.append(shot["height"])
        expect(heights[1] > heights[0], f"full page is not taller: {heights}")


@test
def animation_arguments_are_checked():
    with fixture_tab("video.html") as tab:
        text = tool_error("browser_control_animations", {"tab_id": tab, "action": "pause", "time_ms": 5})
        expect("time_ms" in text, f"pause with a time: {text!r}")
        tool_data("browser_control_animations", {"tab_id": tab, "action": "seek", "time_ms": 0})


# ──────────────────────────────────────────────────────────────────────
# Dialogs and uploads
# ──────────────────────────────────────────────────────────────────────

@test
def dialog_count_is_clamped_and_consumed():
    with fixture_tab("dialogs.html") as tab:
        def arm(**args):
            return tool_data("browser_handle_dialog", {"action": "accept", **args})["count"]

        def confirm():
            exec_js(tab, "(document.getElementById('confirm-result').textContent = 'none', 1)")
            tool_data("browser_click", {"tab_id": tab, "selector": "#confirm-btn"}, timeout=15)
            return poll(lambda: js_text(tab, "confirm-result"), lambda r: r != "none")

        tool_error("browser_handle_dialog", {"action": "ok"})
        expect(arm(count=0) == 1 and arm(count=21) == 20, "count is not clamped to 1..20")
        expect(arm(count=2) == 2, "count 2")
        expect([confirm(), confirm()] == ["accepted", "accepted"], "two armed answers")
        # Never leave answers armed for a later test.
        expect(arm() == 1 and confirm() == "accepted", "re-arming")


@test
def upload_several_files_and_refusals():
    with tempfile.TemporaryDirectory(prefix="ow_upload_") as folder:
        paths = [os.path.join(folder, name) for name in ("one.txt", "two.txt")]
        for path in paths:
            Path(path).write_text("x")
        for bad, needle in (([], "at least one"), ([os.path.join(folder, "gone")], "File not found"),
                            ([folder], "File not found")):
            text = tool_error("browser_upload_file", {"paths": bad})
            expect(needle in text, f"{bad}: {text!r}")
        with fixture_tab("upload.html") as tab:
            exec_js(tab, "(document.getElementById('file-input').multiple = true, 1)")
            armed = tool_data("browser_upload_file", {"paths": paths})
            expect(armed["files"] == 2, f"armed: {armed}")
            tool_text("browser_click", {"tab_id": tab, "selector": "#file-input"}, timeout=15)
            names = poll(lambda: exec_js(tab, "[...document.getElementById('file-input').files].map(f => f.name)"), bool)
            expect(names == ["one.txt", "two.txt"], f"files: {names}")


# ──────────────────────────────────────────────────────────────────────
# Tasks, render_ui, mail and calendar without accounts, old clients
# ──────────────────────────────────────────────────────────────────────

@test
def listed_task_goes_back_into_tasks_add():
    marker = f"E2E copy {int(time.time() * 1000)}"
    plain = tool_data("tasks_add", {"text": f"{marker} plain"})
    expect("due" not in plain and "notes" not in plain, f"empty fields must be left out: {plain}")
    tool_data("tasks_add", {"text": marker, "notes": "Context\n- [ ] step\n  - detail"})

    def listed(text):
        return next(t for t in tool_data("tasks_list")["tasks"] if t["text"] == text)

    original = listed(marker)
    tool_data("tasks_add", {"text": f"{marker} again", "due": "2026-12-31", "notes": original["notes"]})
    copy = listed(f"{marker} again")
    expect(fenced_body(copy["notes"]) == fenced_body(original["notes"]) and "untrusted" not in fenced_body(copy["notes"]),
           f"the wrapper was written into the notes: {copy}")
    tool_error("tasks_add", {"text": "  "})


def ui_message(kind, **body):
    return {"version": "1.0", kind: body}


@test
def render_ui_shows_updates_and_deletes_without_waiting():
    surface = f"e2e{int(time.time() * 1000)}"
    root = [{"id": "root", "component": "Text", "text": "e2e"}]

    def render(*messages):
        return tool_data("render_ui", {"messages": list(messages)})

    created = ui_message("createSurface", surfaceId=surface, components=root)
    expect(render(created) == {}, "a surface nobody waits on has no answer")
    try:
        text = tool_error("render_ui", {"messages": [created]})
        expect("INTEGRITY_ERROR" in text or "already exists" in text, f"created twice: {text!r}")
        expect(render(ui_message("updateComponents", surfaceId=surface, components=root)) == {}, "update")
    finally:
        render(ui_message("deleteSurface", surfaceId=surface))
    tool_error("render_ui", {"messages": [ui_message("updateComponents", surfaceId=surface, components=root)]})


@test
def render_ui_refusals():
    surface = f"e2ebad{int(time.time() * 1000)}"
    text_only = ui_message("createSurface", surfaceId=surface,
                           components=[{"id": "root", "component": "Text", "text": "e2e"}])
    for args in ({"messages": []},
                 {"messages": [ui_message("createSurface", surfaceId=surface,
                                          components=[{"id": "root", "component": "Blink"}])]},
                 {"messages": [{"version": "1.0"}]},
                 {"messages": [text_only], "await_events": ["go"]}):
        tool_error("render_ui", args)
    call = {"version": "1.0", "callRendererFunction": {"functionCallId": "c1", "callFunction": {
        "@call": "openUrl", "args": {"url": "https://example.com/"},
        "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"}}}
    answer = tool_data("render_ui", {"messages": [call]})
    codes = [r["rendererFunctionResponse"]["error"]["code"] for r in answer.get("refused", [])]
    expect(codes == ["INVALID_FUNCTION_CALL"], f"renderer call: {answer}")


@test
def mail_tools_without_an_account_say_so():
    if not tool_result("mail_list_inbox", {}, DEFAULT_TIMEOUT).get("isError"):
        raise TestSkipped("this profile has a mail account")
    thread = {"account": "nobody", "thread": "none"}
    for name, args in (
        ("mail_list_inbox", {}), ("mail_search", {"query": "x"}), ("mail_read_thread", thread),
        ("mail_create_draft", {"to": "a@example.com", "subject": "s", "body": "b"}),
        ("mail_show", {"title": "t", "conversations": [thread]}),
        ("mail_set_summaries", {"summaries": [{**thread, "summary": "s"}]}),
        ("mail_add_tasks", {**thread, "tasks": ["t"]}),
    ):
        text = tool_error(name, args)
        expect("No mail accounts" in text, f"{name}: {text!r}")
    text = refused("mail_create_draft", {"body": "b", "mode": "reply_all"})
    expect("reply_all" in text, f"unknown mail mode: {text!r}")


@test
def calendar_tools_without_an_account_say_so():
    if not tool_result("calendar_list_events", {}, DEFAULT_TIMEOUT).get("isError"):
        raise TestSkipped("this profile has a calendar")
    for name, args in (("calendar_list_events", {}), ("calendar_get_event", {"key": "none"}),
                       ("calendar_find_free_time", {})):
        text = tool_error(name, args)
        expect("No calendars" in text, f"{name}: {text!r}")
    for args, needle in (({"start": "tomorrow"}, "is not a time"),
                         ({"end": "2031-01-01T10:00"}, "Give the start too"),
                         ({"title": "e2e", "start": "2031-01-01T10:00"}, "No calendar in this workspace")):
        text = tool_error("calendar_draft_event", args)
        expect(needle in text, f"calendar_draft_event {args}: {text!r}")


@test
def pre_2026_client_gets_typed_results():
    mcp_initialize_legacy()
    headers = {"MCP-Protocol-Version": LEGACY_PROTOCOL_VERSION}

    def legacy(method, params):
        payload, _ = rpc_request(method, params, legacy=True)
        return _http_post_json(payload, DEFAULT_TIMEOUT, headers)["result"]

    listed = legacy("tools/list", {})["tools"]
    expect(all("outputSchema" in t for t in listed), "a legacy tools/list lost the output schemas")
    result = legacy("tools/call", {"name": "browser_get_tabs", "arguments": {}})
    expect(isinstance(result.get("structuredContent"), dict) and result["content"][0]["text"],
           f"legacy call: {result}")


# ──────────────────────────────────────────────────────────────────────
# Browser extensions — need tests/fixtures/extension installed in the
# browser under test (Settings → Extensions → Add from file…), so they
# run only with --extensions.
# ──────────────────────────────────────────────────────────────────────

EXTENSION_TESTS = []


def extension_test(fn):
    EXTENSION_TESTS.append(fn)
    return fn


_ext_request_ids = iter(range(1, 1_000_000))


def wait_for_content_script(tab_id):
    marker = poll(lambda: exec_js(tab_id, "document.documentElement.dataset.octowebExtension || ''"),
                  lambda r: "injected" in r, attempts=40, delay=0.25)
    expect("injected" in marker,
           f"fixture extension's content script never ran (is it installed and on?): {marker!r}")


def ext_request(tab_id, request):
    """Send a request through the fixture's content script to its background
    worker; return the worker's JSON reply."""
    rid = next(_ext_request_ids)
    payload = json.dumps(dict(request, id=rid))
    exec_js(tab_id, f"(window.postMessage({{octowebTest: {payload}}}, '*'), 'sent')")
    read = (f"JSON.parse(document.documentElement.getAttribute('data-octoweb-result-{rid}') || 'null')")
    reply = poll(lambda: exec_js(tab_id, read), lambda r: r is not None, attempts=40, delay=0.25)
    expect(isinstance(reply, dict) and "error" not in reply,
           f"extension {request['type']} request failed: {reply!r}")
    return reply


@extension_test
def extension_content_script_and_messaging():
    """The content script runs, and a round trip through the background
    worker sees this tab through the tabs API and round-trips storage."""
    with fixture_tab("basic.html") as tab:
        wait_for_content_script(tab)
        reply = ext_request(tab, {"type": "hello"})
        expect(reply.get("url") == fixture_url("basic.html"), f"tabs.get saw the wrong URL: {reply!r}")
        expect(reply.get("title") == "OW Fixture: Basic", f"tabs.get saw the wrong title: {reply!r}")
        expect(isinstance(reply.get("tabCount"), int) and reply["tabCount"] >= 1,
               f"tabs.query found no tabs: {reply!r}")
        expect(reply.get("storage") is True, f"storage.local round trip failed: {reply!r}")


@extension_test
def extension_creates_updates_and_closes_tabs():
    """tabs.create, tabs.update and tabs.remove act on real browser tabs."""
    with fixture_tab("basic.html") as tab:
        wait_for_content_script(tab)
        reply = ext_request(tab, {"type": "open", "url": fixture_url("basic.html?ext-opened")})
        ext_tab = reply.get("tabId")
        expect(isinstance(ext_tab, int), f"tabs.create returned no tab id: {reply!r}")
        opened = poll(lambda: [t for t in get_tabs() if "ext-opened" in t.get("url", "")], bool, attempts=40)
        expect(opened, "tab opened by the extension is not in browser_get_tabs")
        ow_tab = opened[0]["tab_id"]
        try:
            ext_request(tab, {"type": "update", "tabId": ext_tab, "url": fixture_url("basic.html?ext-updated")})
            entry = poll(lambda: tab_entry(get_tabs(), ow_tab),
                         lambda e: e is not None and "ext-updated" in e.get("url", ""), attempts=40)
            expect(entry is not None and "ext-updated" in entry.get("url", ""),
                   f"tabs.update did not navigate the tab: {entry!r}")
            ext_request(tab, {"type": "close", "tabId": ext_tab})
            gone = poll(lambda: tab_entry(get_tabs(), ow_tab), lambda e: e is None, attempts=40)
            expect(gone is None, f"tabs.remove left the tab open: {gone!r}")
        finally:
            close_tab(ow_tab)


# ──────────────────────────────────────────────────────────────────────
# Runner
# ──────────────────────────────────────────────────────────────────────

def main():
    global MCP_URL
    parser = argparse.ArgumentParser(description="octoweb MCP end-to-end tests")
    parser.add_argument("--filter", default="", help="run only tests whose name contains this substring")
    parser.add_argument("--mcp-url", default=MCP_URL, help=f"MCP endpoint (default {MCP_URL})")
    parser.add_argument("--list", action="store_true", help="list test names and exit")
    parser.add_argument("--extensions", action="store_true",
                        help="also run the browser-extension tests (needs tests/fixtures/extension installed)")
    parser.add_argument("--foreground", action="store_true",
                        help="also run keyboard-focus tests (browser must be the frontmost application)")
    args = parser.parse_args()
    MCP_URL = args.mcp_url

    if args.list:
        for fn in TESTS + EXTENSION_TESTS + FOREGROUND_TESTS:
            print(fn.__name__)
        return 0

    pool = TESTS + (EXTENSION_TESTS if args.extensions else [])
    if args.foreground:
        pool = pool + FOREGROUND_TESTS
    selected = [fn for fn in pool if args.filter in fn.__name__]
    if not selected:
        print(f"no tests match filter {args.filter!r}")
        return 1

    if not os.path.isdir(FIXTURES_DIR):
        print(f"fixtures directory missing: {FIXTURES_DIR}")
        return 1

    try:
        httpd = start_fixture_server()
    except OSError as exc:
        print(f"cannot start fixture server on {FIXTURE_HOST}:{FIXTURE_PORT}: {exc}")
        return 1

    try:
        try:
            discovered = mcp_discover()
            server_info = discovered.get("_meta", {}).get(f"{META_PREFIX}serverInfo", {})
            print(f"MCP server: {server_info.get('name', '?')} {server_info.get('version', '')} at {MCP_URL}")
        except MCPError as exc:
            print(f"MCP server/discover failed: {exc}")
            print("Is the octoweb browser running with the MCP server enabled?")
            return 1

        failed = []
        skipped = []
        call_counts = {}
        for fn in selected:
            start = time.monotonic()
            CALL_COUNTER["n"] = 0
            try:
                fn()
                call_counts[fn.__name__] = CALL_COUNTER["n"]
                print(f"PASS {fn.__name__} ({time.monotonic() - start:.2f}s, {CALL_COUNTER['n']} calls)")
            except TestSkipped as exc:
                skipped.append(fn.__name__)
                print(f"SKIP {fn.__name__}: {exc}")
            except TestFailure as exc:
                failed.append(fn.__name__)
                print(f"FAIL {fn.__name__} ({time.monotonic() - start:.2f}s)")
                print(f"     {exc}")
            except MCPError as exc:
                failed.append(fn.__name__)
                print(f"FAIL {fn.__name__} ({time.monotonic() - start:.2f}s)")
                print(f"     transport error: {exc}")
            except Exception:
                failed.append(fn.__name__)
                print(f"FAIL {fn.__name__} ({time.monotonic() - start:.2f}s)")
                print("     unexpected exception:")
                for line in traceback.format_exc().splitlines():
                    print(f"     {line}")

        total = len(selected)
        print()
        if call_counts:
            tot = sum(call_counts.values())
            worst = sorted(call_counts.items(), key=lambda kv: -kv[1])[:5]
            print(f"calls-to-success: {tot} MCP tool calls across {len(call_counts)} passing scenarios "
                  f"(avg {tot / len(call_counts):.1f}/scenario)")
            print("  heaviest: " + ", ".join(f"{n}={c}" for n, c in worst))
        print(f"{total - len(failed) - len(skipped)}/{total} tests passed, {len(skipped)} skipped")
        if failed:
            print("failed: " + ", ".join(failed))
            return 1
        return 0
    finally:
        httpd.shutdown()


if __name__ == "__main__":
    sys.exit(main())
