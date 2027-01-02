# Octoweb — the keyboard-first AI browser for macOS

[![Latest release](https://img.shields.io/github/v/release/muvon/octoweb?sort=semver&color=blue)](https://github.com/muvon/octoweb/releases)
[![Platform](https://img.shields.io/badge/platform-macOS-black.svg)](https://github.com/muvon/octoweb/releases)
[![License](https://img.shields.io/badge/license-Apache%202.0-green.svg)](LICENSE)

**A macOS browser you drive from the keyboard, with an AI assistant in a sidebar and an MCP server your own AI tools can use.**

Built on WebKit and Rust, without Electron or Chromium. Needs macOS 13 or later.

🏠 [Website](https://octoweb.xyz) · [Releases](https://github.com/muvon/octoweb/releases) · [Changelog](CHANGELOG.md)

---

## Contents

- [Why Octoweb?](#why-octoweb)
- [Features](#features)
- [AI Assistant](#ai-assistant)
- [MCP server (AI browser control)](#mcp-server-ai-browser-control)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Install](#install)
- [Configuration](#configuration)
- [What it is (and isn't)](#what-it-is-and-isnt)
- [Tech stack](#tech-stack)

---

## Why Octoweb?

Most browsers are built around the mouse. Octoweb is built around the keyboard: tabs, search, the assistant, mail, notes and the terminal each open with a shortcut, and `⌘⇧F` follows links on a page. The AI assistant sits in a sidebar, not in a tab, and your own AI tools can drive the browser over MCP (Model Context Protocol, the standard way to give an AI client tools). Browsing works as soon as you open the app. The assistant needs a model provider first: see [Setup](#setup).

**Three things it does differently:**

1. **Keyboard-first navigation** — Tabs, search, panes and links on a page all have a shortcut, and you can [change most of them](#keyboard-shortcuts). The command palette (`⌘⇧P`) fuzzy-searches tabs and history. Pin any page to a fast-access slot with `⌘⇧1`–`⌘⇧0` and jump back with `⌘1`–`⌘9` from any tab.

2. **AI assistant built in** — A sidebar, not an extension and not a tab. It runs on [octomind](https://github.com/muvon/octomind), an agent server on your Mac. Ask questions about the current page, have code explained or content summarized, without leaving the browser.

3. **MCP server inside the browser** — Your AI tools can *drive* the browser. Octoweb runs an MCP server on `localhost:3434/mcp` with 48 tools for navigation, tab management, page interaction, content extraction, mail, calendar and tasks. Point Claude Code, or any MCP client that connects over HTTP, at it and watch it browse.

---

## Features

- **Command palette** (`⌘⇧P`) — Fuzzy search across tabs and history. Type a URL, a search query, or part of a page title.
- **Page memory** (`/` in the palette) — Search the text of pages you have visited, not just their titles, when you know you saw that pricing table somewhere. The AI assistant can run the same search. Private tabs are never indexed.
- **Copy for sharing** (`⌘⇧C`) — Copies the URL, or the selection with the URL under it, as plain text. `⌥⌘C` copies markdown instead: a quote with its source link, or the whole page as clean markdown when nothing is selected. ⌥-click the address bar's copy button for a `[title](url)` link.
- **Save for later** (`⌘⇧L`) — A reading queue, not a bookmark shelf. Saved pages sit on top of the palette and the new-tab page, and opening one from there removes it. After `later_days` (14 by default) the rest drop out, but their text stays searchable. The assistant's `digest-later` workflow sums up the newest 20 you never opened, in three lines each.
- **Ask about selection** (`⌘⇧K`) — Select text on any page and ask the sidebar to explain it, with the page as context. No selection asks about the page.
- **Private tabs** (`⌘⇧↵` in the palette) — Open any result in an isolated tab with in-memory cookies and storage. Nothing is written to history, the session file, or the favicon cache; closing the tab discards everything.
- **Fast-access slots** (`⌘1`–`⌘9`) — Pin up to 10 pages for instant access, one set per workspace. A footer bar shows all slots. Slot 10 opens with `⌘0` only after you [move zoom reset to another key](#fast-access-slots).
- **Tab pinning** (`⌘⇧N`) — Put the current tab in the first free slot of the fast-access bar, or take it out again.
- **Workspaces** (`⌘⇧O`) — Isolated browser profiles: each workspace has its own tabs, history, AI sessions, and a dedicated WebKit data store, so cookies, localStorage, and cache never leak between them. Switch with `⌘1`–`⌘0` while the popover is open.
- **Link routing** — When another app opens a link, it goes to the workspace that lists the site (Settings → General → Links from other apps): Octoweb switches there and opens it in a new tab. Sites on no list open in the workspace you are in.
- **History import** — Settings → General → Import copies the most recent pages from Arc, Chrome, Brave, Edge, Vivaldi, Firefox or Safari (Safari needs Full Disk Access). It only fills the room left under `max_history`, so your own history is never pushed out, and it reads a copy of that browser's file. History only: no bookmarks, passwords, cookies or tabs.
- **Configurable keybindings** — Remap shortcuts in Settings (`⌘,`). Changes apply on the next keystroke, no restart.
- **AI sidebar** (`⌘⇧A`) — Chat with an AI agent about the current page. Answers stream in, and code blocks have a copy button.
- **Inline AI edit** (`⌘⇧E`) — Select text on any page, transform it with AI. Rewrite, summarize, translate.
- **Proactive learning** — A background agent looks at your recent browsing now and then and remembers patterns for the assistant. **Off by default**: it reads your tabs, history and page text, so you turn it on yourself in Settings (`⌘,`).
- **MCP server** — 48 tools for AI clients to control the browser. Navigate, click, type, screenshot, extract content, read and search mail, read the calendar and draft events, list and add tasks.
- **Mail** (`⌘⇧I`) — Gmail, iCloud, Outlook, Private Email, or any IMAP account in a pane beside the page: Important and Other, single-key triage, snooze, undo send, send later, search, attachment previews. Accounts are scoped per workspace.
- **Calendar** (`⌘⇧G`) — The calendars of those same accounts (Google Calendar, Outlook, iCloud, CalDAV) in the pane: the next meeting with a Join button, an alert before it starts, `⌘J` to join from anywhere, list/day/week views, RSVP, quick add in plain English ("Lunch with anna@x.com tomorrow 1pm"), and your free times copied as text. Subscribe to `webcal://` / ICS feeds, import `.ics` files (drop them on the pane), and answer invitations right in the mail message. With Mail AI on (Settings → Mail, off by default): an event drafted from an email, free times offered in a reply, meeting prep from the guests' mail and last notes, and tasks or a follow-up from the meeting's notes.
- **Notes** (`⌘⇧J`) — One markdown file per workspace. `⌥⌘J` captures the page as a task, or the selection as a quote.
- **Tasks** (`⌥⌘T`) — The open `- [ ]` lines of the notes, above the text in a block you can fold: an add field, then Overdue, Today, Upcoming and the ones without a date. Click a task to open its details: the lines indented under it, subtasks included. `>fri` in a task becomes an Obsidian Tasks date (`📅 2026-10-30`); due tasks show in the calendar and as a count on the Notes tab.
- **Terminal** (`` ⌘` ``) — Your login shell under the page, with tabs and splits, per workspace. Layout, directories and output come back after a restart; programs that were running do not.
- **Extensions** — Chrome Web Store extensions, or a `.crx`, `.zip`, `.xpi`, or unpacked folder, scoped per workspace (macOS 15.4+).
- **Find-in-page** (`⌘F`) — Full-text search with highlighting.
- **Page zoom** — `⌘=` and `⌘-` to zoom, `⌘0` to reset.
- **Screenshots** — `⌘S` for viewport, `⌘⇧S` for full page. Copied to clipboard.
- **PDF & DOCX** — PDFs open in a tab. Attach a PDF or DOCX file to a chat and the assistant reads its text.
- **Session restore** — Tabs and history persist across restarts.
- **Favicon caching** — Site icons are kept on disk as base64, so they show at startup without a network request.
- **Content blocking** — Built-in tracker and ad blocker. Its rules run inside WebKit (`WKContentRuleList`) before a request goes out, so pages run no extra script.
- **Smart tab hibernation** — Background tabs you haven't used for a while are unloaded to free memory, sooner when macOS runs low. A tab loads again when you return to it, so text you typed there but didn't send is lost. Private tabs, tabs playing media and tabs in a call stay loaded.

---

## AI Assistant

Press `⌘⇧A` to open the sidebar. It talks to a local [octomind](https://github.com/muvon/octomind) agent server over WebSocket. Responses stream in as they arrive.

### How it works

```
octoweb  ──WebSocket (loopback, per-run token)──▶  octomind server
  │ one session per chat / background job              │
  │ (each with its own agent tag)               specialist agent configs
  │                                             from the tap registry
  ◀───────── MCP (browser tools, render_ui) ──────────────┤
                                              your chosen AI provider
```

Octoweb starts one `octomind server` process the first time an assistant is needed and runs every assistant in it:
every chat in every workspace, inline edit, background learning and the mail jobs. Each gets its own session and its
own agent tag (the agent's name, such as `octoweb:editor`). The server stops when Octoweb quits.

octomind runs AI agents. An agent is a config file with a system prompt and a set of tools, so you don't have to write those yourself. Octoweb brings its own agents in a folder of agent configs, called a tap (`tap/` in this repo), and registers it with octomind as `muvon/octoweb` at startup.

### Setup

**1. Install octomind.** The Homebrew cask installs it along with Octoweb. If you used the DMG and have Homebrew, Octoweb runs `brew install muvon/tap/octomind` for you the first time an assistant starts. To install it by hand:

```bash
curl -fsSL https://raw.githubusercontent.com/muvon/octomind/master/install.sh | bash
```

**2. Choose where models come from.** Run `octomind configure` in a terminal and pick the Octomind hub (you sign in and pay with credits), your own API key, or a model server on your Mac. If you skip this, octomind uses the hub, and the sidebar shows a **Sign in** button.

To set a key by hand instead, export it in your shell profile, name a model from that provider in octomind's config ([how](https://github.com/muvon/octomind#model-access)) and restart Octoweb:

```bash
export OPENROUTER_API_KEY="your_key"   # one key for models from many providers
# or: OPENAI_API_KEY, ANTHROPIC_API_KEY, etc.
```

**3. Nothing else to start.** Octoweb launches `octomind server` itself (on a free local port, with a new secret for
each run), finds the `octoweb` agent in the tap, and connects every sidebar chat to it.

**4. Open the sidebar in octoweb:** `⌘⇧A`

**Updating octomind:** after you replace the binary (`brew upgrade octomind`, or any new build), open **Settings (`⌘,`) → General → AI → Restart server**. Octoweb stops the running `octomind server` and starts a fresh one, so the new binary takes effect without restarting Octoweb. Chats reconnect on their own with their history intact; a job that is running at that moment is interrupted.

### Changing the agent

A new chat starts with the `octoweb` agent. To use another one, press `⌘T` while the sidebar is open and type its name in the **Agent** field: `developer`, `assistant`, or any agent your octomind knows, your own included. The field suggests names as you type.

Shipped agents include `octoweb` (sidebar chat), `octoweb:editor` (inline text transformation, used by `⌘⇧E`), `octoweb:learning` (background learning), and `octoweb:trend` (live social trend research). They live in this repo's `tap/agents/octoweb/`: `default.toml` is `octoweb`, and each other `<name>.toml` is `octoweb:<name>`.

Each browser workspace gives the `octoweb` agent its own working directory, so the lessons octomind saves from your
chats stay with the workspace they came from. The default workspace uses `~/.local/share/octoweb`; the others use
`~/.local/share/octoweb-workspaces/octoweb-<workspace-id>`. Renaming a workspace keeps its directory and its lessons.
Every directory has the same local tools, and links to the default workspace's `.env` and `AGENTS.md` when those
exist. If a workspace already has its own copy of either file, that copy is kept. Lessons saved before workspaces had
their own directories stay with the default workspace. All other agents share the default directory.

octomind makes the model calls, not the browser. Your prompts, and the page text an agent reads, go to the provider you chose in step 2. If that is a model server on your Mac, they stay on your Mac. An agent can also send data elsewhere through its tools. octomind reports anonymous usage, without prompts or file contents, and you can [turn that off](https://github.com/muvon/octomind#telemetry).

### Agent-rendered UI (A2UI)

With the `render_ui` tool, an agent can put forms, buttons and live views in the sidebar chat instead of plain text. A button can open a URL in a new tab or send your answer back to the agent.

Octoweb speaks [A2UI v1.0](https://a2ui.org/specification/v1.0-a2ui/), a format in which an agent describes a UI as data, and renders the full basic catalog (Card, Row/Column/List, Text, Image, Icon, Video, AudioPlayer, Button, TextField, CheckBox, ChoicePicker, Slider, DateTimeInput, Tabs, Modal, Divider), including data-model binding, `${…}` string interpolation, list templates, validation checks, and accessibility attributes. Messages are checked before they render, so a broken one comes back to the agent as an error that names the problem, not as a blank card.

### Proactive Learning

Octoweb can run a background agent that looks for patterns in your browsing and remembers them for the assistant. It is **off by default**, because it reads your open tabs, history and the active page's text. Turn it on in Settings (`⌘,`).

**How it works:**

1. The background agent wakes up every `learning_interval_min` minutes (default: 30)
2. It gets your open tabs, recent history, and the active page's text. Private tabs are left out, and so is the text of login and payment pages
3. It calls `remember` to check what it already knows, then `memorize` to save anything new
4. What it learns is stored on your Mac, in octomind's memory

**Configuration:**

```toml
proactive_learning    = false   # enable background learning (default: off)
learning_interval_min = 30     # minutes between runs (5 at least)
```

The learning agent runs in its own `octoweb:learning` session, separate from the sidebar chats, so you can use one without the other.

---

## MCP server (AI browser control)

Octoweb runs an MCP server on `localhost:3434/mcp`. Any AI client that connects to MCP servers over HTTP (Claude Code, octomind, your own scripts) can use it to control the browser. Every tool returns typed data (`outputSchema` and `structuredContent`) beside the readable text, so an agent that writes scripts can filter a result and pass it to the next call in the same script.

```
Claude Code / octomind / any MCP client
        │
        │  HTTP JSON-RPC
        ▼
  localhost:3434/mcp  (inside octoweb)
        │
        ▼
  WebKit WebView — navigate, click, type, read, run JS
```

**Available tools:**

| Tool | What it does |
|------|--------------|
| `browser_navigate` | Navigate to a URL — always in the background (new tab, or in-place via `tab_id`); never steals focus. Reports the URL it actually landed on and whether the page has finished loading. A new tab whose page does not load is closed again. `javascript:`/`data:`/`blob:`/`file:` are refused |
| `browser_go_back` | Go back in history |
| `browser_go_forward` | Go forward in history |
| `browser_reload` | Reload current page (`hard: true` bypasses the cache) |
| `browser_wait` | Wait for load / SPA readiness / network idle / a CSS selector to appear |
| `browser_get_tabs` | List all open tabs with IDs, titles, URLs |
| `browser_get_current_tab` | Get the tab the user is viewing |
| `browser_switch_tab` | Show a tab to the user. Closing the active tab, or clicking a link in it that opens a new tab, also changes what the user sees |
| `browser_close_tab` | Close a tab by ID |
| `browser_snapshot` | Map of the page's controls, with `@N` refs to pass to the other tools. Includes same-origin iframes, open shadow DOM and elements that only a script makes clickable. `find` filters to matching controls, `limit` caps the map (default 200), and the header reports what was dropped and any cross-origin frames it could not see into |
| `browser_get_page_info` | Get title, URL, meta description |
| `browser_get_page_content` | Get page text content (innerText) — first 20 000 characters by default, with the total and a resume `offset` |
| `browser_execute_js` | Run JavaScript in the page (Promises are awaited) |
| `browser_click` | Click an element — auto-retries until present, stable, and unobstructed; reports what covers it |
| `browser_type` | Replace the text of an input, textarea or rich editor. One line of up to 300 characters is typed key by key at 500–700 characters a minute; longer text is pasted |
| `browser_fill_form` | Fill several fields — and optionally submit — in one call |
| `browser_dismiss_overlay` | Dismiss cookie/consent overlays — prefers Reject/Decline, never auto-accepts |
| `browser_hover` | Hover with full pointer + mouse event sequence |
| `browser_scroll` | Scroll the window, or an element's scrollable container via `selector`. Returns the resulting position and whether that is the end of what is loaded |
| `browser_press_key` | Press a key; Enter on a form input submits like a real keypress |
| `browser_select_option` | Select an option in a `<select>` by value or label |
| `browser_screenshot` | Take a screenshot (`full_page: true` for entire page). Also replaces the clipboard, so it is not marked read-only |
| `browser_control_animations` | Pause, seek to a reproducible frame, or resume CSS and Web Animations. |
| `browser_start_video` / `browser_stop_video` | Record and collect a silent H.264 MP4 of one tab, including off-screen animations. [Limits, ownership and comparison](docs/video-capture.md) |
| `browser_console_messages` | Recent console output + JS errors of the page |
| `browser_network_requests` | Recent fetch/XHR activity with statuses and timings |
| `browser_handle_dialog` | Set the answer for `alert`/`confirm`/`prompt` dialogs that open in the next 60 seconds. Call it before the click that opens them |
| `browser_upload_file` | Set the local files for the next file chooser, for 60 seconds. Call it before the click that opens it. With `tab_id` the files go only to that tab |
| `browser_receive_file` | Bring a file from the agent's machine to your Mac, so it can be uploaded. The address it hands out takes one file and works for 10 minutes |
| `browser_get_history` | Get browsing history entries |
| `browser_get_later` | Pages saved for later and not yet opened |
| `browser_search_history_content` | Full-text search over the text of visited pages — title, URL, visit time, matching snippet |
| `browser_get_playing_tabs` | List tabs currently playing audio/video |
| `mail_list_inbox` | The workspace's inbox: Important, Other, New senders |
| `mail_search` | Search mail; understands `from:`, `to:`, `has:attachment`, `is:unread`, `before:`, `after:` |
| `mail_read_thread` | Read a conversation, fenced as untrusted |
| `mail_create_draft` | Save a draft for review in Mail → Drafts, opening it if Mail is visible — never sends |
| `mail_show` | Show a list of conversations in the mail pane |
| `mail_set_summaries` | Attach one-line summaries to inbox rows |
| `mail_add_tasks` | Add tasks linked to a conversation to the workspace notes |
| `tasks_list` | The workspace's tasks with their due dates |
| `tasks_add` | Add a task to the workspace notes, with an optional due date and details |
| `calendar_list_events` | The workspace's calendar events, local time |
| `calendar_get_event` | One event in full: guests and answers, video link, notes (fenced as untrusted) |
| `calendar_find_free_time` | Free working-hours slots over the next working days, as data and as pasteable text |
| `calendar_draft_event` | Open a filled-in event in the calendar pane for the user to add — never creates or invites |
| `render_ui` | Draw an interactive A2UI surface (forms, approval cards, live views) in the AI sidebar. Can wait for the user's answer, up to 30 minutes |

**Workspace routing:** one server serves every workspace. A request's `X-Octoweb-Workspace` token says which workspace it acts on; a request without a token acts on the first workspace. The sidebar's agents send their token automatically, so an agent driving tabs in a background workspace never disturbs the one you're looking at.

**Connect another agent:** Open **Settings (⌘,) → MCP**, choose the workspace, then **Copy local config**. The panel shows the actual bound address, including an `OCTOWEB_MCP_PORT` override. Paste the JSON into an HTTP MCP client that supports request headers (for example, a private Claude Code MCP config). Don't paste it into a chat or commit it: it contains a secret. In an Octoweb sidebar chat, `/mcp list` shows the servers and tools that *that agent* has loaded.

**Connect from outside your Mac:** Do **not** forward port 3434 or the panel's local endpoint. It trusts programs on your Mac and takes requests without a token, so anyone who reached it could use your browser. Instead:

Each workspace has its own local port for remote agents, its own tunnel and its own secret, so you can connect one workspace to one account and another workspace to a different one. The port asks for that workspace's secret on every request, even one that only lists the tools, and the tunnel gives it a public HTTPS address. A workspace keeps its port after a restart. Ports are given out from `4434` upwards, and **Run it yourself** shows the one in use.

1. In **Settings → MCP**, choose the workspace, then how your Mac gets its address:

   | Tab | What you get | What you do |
   |---|---|---|
   | **Temporary address** | A random `trycloudflare.com` address, new with every start | Run `brew install cloudflared` once, then press **Start** |
   | **Your own domain** | The same address every time. Starts with Octoweb until you press **Stop** | Run `brew install cloudflared` once, enter a name such as `octoweb.example.com`, press **Start** and sign in to Cloudflare. The domain must be in your Cloudflare account |
   | **Run it yourself** | Whatever your tunnel gives | Run the command shown for Cloudflare, ngrok or Localtunnel, or point another program at the port, then enter the address |

   For your own domain, Octoweb creates a tunnel for the address in your Cloudflare account, such as `octoweb-octoweb-example-com`, and a DNS record for the name. It never replaces a DNS record that points somewhere else. Give each workspace and each Mac a different name: two that run the same tunnel would share its requests.

2. Connect the agent:
   - **Octomind Cloud:** press **Connect to Octomind** and allow it on the page that opens. Your octos then use this browser instead of the cloud one, from the next start of their machines. The page opens in the chosen workspace and connects the Octomind account signed in there, so each workspace can go to a different account. Octoweb first checks that the address leads to itself. Octomind gets the secret with a code that works once, for ten minutes. To go back, open **Settings → apps & websites** in the Octomind panel and disconnect it there.
   - **Any other agent:** press **Copy tunnel config** and paste it into the agent's private MCP config. Use **Streamable HTTP**, not SSE. As a quick check, the `/mcp` URL without credentials should return HTTP **401**.

The secret is kept in the macOS Keychain and stays valid after a restart. **Replace secret** cuts off every agent that has it. Agents reach your Mac only while it is awake with Octoweb and the tunnel running.

A remote agent controls the browser of that workspace: it opens pages, clicks, types and runs scripts on the sites you are signed in to. Every workspace shares the switches in **Settings → MCP → From another device**, and a change applies from the agent's next call:

| Switch | Default | What it does |
|---|---|---|
| **Read only** | Off | Leaves only the tools that read. It also limits mail, calendar and tasks to reading |
| **Share mail** | Off | Read and search mail, save drafts. Mail holds sign-in codes and password reset links |
| **Share calendar** | Off | Read events and free times, open a filled-in event for you to add |
| **Share tasks** | Off | Read and add tasks. `mail_add_tasks` needs this and **Share mail** |
| **Allow file uploads** | Off | Agents can upload any file you can open on your Mac to a website, and bring files of their own to your Mac to upload |

Shared mail and calendars include the accounts that every workspace uses. Four tools only work on your Mac: `render_ui` needs a sidebar chat, `browser_start_video` and `browser_stop_video` save a file on your Mac, and `browser_search_history_content` searches the pages of all workspaces.

A page or an email can try to trick an agent into sending your data elsewhere, so connect only agents you trust and share only what the task needs. The HTTPS address is public, and the tunnel provider can read the traffic because it terminates TLS, so use only data you trust it to handle.

**Seeing and pausing agents.** While an agent works in a tab, the address bar shows a chip (`Agent in 2 tabs`) until two minutes after its last call, and those tabs carry an `Agent` pill in the command palette. Clicking the chip pauses every agent: each tool call is refused with a message telling the agent not to retry, until you click the chip again. The pause is not kept across a restart.

**Safety.** The endpoint validates the `Origin` header, so a page you happen to be visiting cannot `fetch()` it and drive your logged-in browser; command-line clients, which send no `Origin`, are unaffected. Read tools carry `readOnlyHint` so a host can auto-approve them instead of prompting on every page read. The text answers of `browser_get_page_content`, `browser_snapshot`, `browser_console_messages` and `browser_network_requests` come back inside an `<untrusted>` fence, because an agent that can click and type should know which bytes are the page's. In the typed data (`structuredContent`) only long text is fenced: page text, mail bodies, event and task notes. Element names, console messages and response bodies are plain there, so scripts can compare and parse them; treat them as page data all the same. Set `OCTOWEB_MCP_PORT` / `OCTOWEB_CONFIG_DIR` to run an isolated second instance (e.g. for the e2e suite: `python3 test_mcp.py --mcp-url http://127.0.0.1:3435/mcp`).

### Using octomind as the MCP client

octomind's built-in `mcp` tool can add a server while a session runs. The agent uses that tool, not you, so you ask for it in plain words. Of the agents octomind ships, the `octomind` agent has it:

```
octomind run octomind
> Add an HTTP MCP server named octoweb at http://localhost:3434/mcp, then enable it.
```

For the rest of that session the agent can open pages, extract content and interact with the browser, with no restart and no config change.

---

## Keyboard shortcuts

These shortcuts work while Octoweb is the active app. You can change them in Settings (`⌘,`); changes are saved to `~/Library/Application Support/octoweb/keybindings.json` and apply on the next keystroke, no restart. The `⌘`+digit slot keys go by their position on the keyboard and can't be changed.

### Global

| Shortcut | Action |
|---|---|
| `⌘⇧P` | Open command palette |
| `⌘W` | Close tab / session |
| `⌘T` | New AI session (while the sidebar is open), or new terminal tab (in the terminal) |
| `⌘R` | Reload current page |
| `⌘⇧R` | Hard reload (bypass cache) |
| `⌘[` | Back / previous terminal split |
| `⌘]` | Forward / next terminal split |
| `⌥H` / `⌥J` / `⌥K` / `⌥L` | Terminal split to the left / below / above / to the right |
| `⌘N` | New tab |
| `⌘⇧T` | Reopen last closed tab |
| `⌘.` | Stop loading |
| `⌘E` | Edit address |
| `⌘S` | Screenshot (viewport) — copy to clipboard |
| `⌘⇧S` | Screenshot (full page) — copy to clipboard |
| `⌘F` | Find in the focused page, assistant, or terminal pane |
| `⌘⇧F` | Follow a link on the page by keyboard |
| `⌘/` | Show keyboard shortcuts |
| `⌘,` | Settings |
| `⌘Q` | Quit |
| `⌘⇧A` | Toggle AI sidebar |
| `⌘⇧E` | AI edit selection |
| `⌘⇧K` | Ask AI about the selection (or the page) |
| `⌘⇧C` | Copy URL, or selection + URL, as plain text |
| `⌥⌘C` | Copy as markdown: quote with source link, or the whole page |
| `⌘⇧L` | Save the page for later / remove it |
| `⌘⇧I` | Toggle inbox (mail) |
| `⌥⌘I` | Toggle DevTools |
| `⌘⇧J` | Toggle notes |
| `⌥⌘T` | Add a task (notes' task list) |
| `⌥⌘J` | Capture page as task, or selection as quote, to notes |
| `⌘⇧G` | Toggle calendar |
| `⌘J` | Join the current or next meeting (only when there is one to join) |
| `` ⌘` `` | Toggle terminal |
| `⌘↵` | Fullscreen window |
| `⌘⇧↵` | Fullscreen AI sidebar / terminal |
| `⌘⇧N` | Pin/unpin tab |
| `⌘⇧O` | Toggle workspace switcher |
| `⌘⇧M` | Move current tab to another workspace |
| `⌘=` | Zoom in |
| `⌘-` | Zoom out |
| `⌘0` | Reset zoom |
| `⌘1` – `⌘9` | Open fast-access slot 1–9 |
| `⌘⇧1` – `⌘⇧9`, `⌘⇧0` | Save current page to slot 1–10 |
| `⌃N` | Next tab (MRU order) |
| `⌃P` | Previous tab (MRU order) |
| `⌃D` | Scroll half page down |
| `⌃U` | Scroll half page up |
| `⌃T` | Scroll to top of page |
| `⌃B` | Scroll to bottom of page |

### Fast-access slots

Pin any page to a numbered slot and jump back to it with one keystroke. Slots are shown in a footer bar at the bottom of the window and on the new-tab page.

- **`⌘⇧1`–`⌘⇧9` / `⌘⇧0`** — save the current page to slot 1–9 / 10
- **`⌘1`–`⌘9`** — navigate to the saved URL in that slot

Slots persist across restarts and are scoped per workspace — pinning in one workspace never touches another's. An empty slot does nothing.

`⌘0` defaults to zoom reset and wins over slot 10 — rebind zoom reset in Settings if you want `⌘0` to open slot 10. `⌘⇧0` still saves to slot 10.

### Workspaces (`⌘⇧O`)

The switcher popover lists every workspace with its tab count; the one you are in is highlighted.

| Shortcut | Action |
|---|---|
| `⌃N` / `⌃P` | Move selection down / up |
| `↵` | Switch to the selected workspace |
| `N` | New workspace |
| `E` | Rename the selected workspace |
| `D` | Delete the selected workspace (asks to confirm; the last one cannot be deleted) |
| `⌘1` – `⌘9`, `⌘0` | Switch to workspace 1–10 |
| `Esc` | Close |

`⌘⇧M` opens the same popover to pick a destination for the current tab. Selecting one moves the tab there and reloads it — workspaces have separate cookie and storage stores, so nothing of the live page carries across. If it was the workspace's last tab, a fresh one takes its place.

### Follow link (`⌘⇧F`)

Follow links and use controls *inside* a page without a mouse. Press `⌘⇧F` and every clickable thing in the viewport — links, buttons, form fields, ARIA controls — gets a short home-row label. Type the label to activate it.

| Shortcut | Action |
|---|---|
| `a`–`l` | Type the label to activate that element |
| `⇧` + last letter | Open that link in a new tab and switch to it |
| `Backspace` | Undo the last letter |
| `Esc` / `⌘⇧F` | Dismiss |

Labels are one character for up to 9 targets and two beyond that. Only what is on screen is labelled — scroll and press again. Elements hidden behind a modal or cookie banner are skipped, since a click would not reach them either. Same-origin iframes are included; cross-origin ones cannot be reached.

### Command palette (`⌘⇧P`)

Type a URL, a search query, or any part of a page title or URL you've visited. The palette fuzzy-matches open tabs and history as you type, and ranks results by match quality and visit frequency.

Once you type something, three action rows appear at the bottom: **Search Google** (or the search engine you set), **Open URL**, and **Ask AI**. Select one and press Enter, or use the shortcuts below.

| Shortcut | Action |
|---|---|
| `↑` / `↓` | Move selection |
| `⌃N` / `⌃P` | Move selection (Emacs-style) |
| `↵` | Confirm selection (open / switch / search) |
| `⌘↵` | Force navigate: open as URL if it looks like one, otherwise search |
| `⌘⇧↵` | Open the selection in a private tab — own cookies/storage, no history |
| `/words` | Search the text of visited pages; results show a matching snippet |
| `⌘W` on a Later item | Remove it from the queue |
| `⌘W` | Close selected tab / remove selected history entry |
| `⌘1` – `⌘9`, `⌘0` | Jump directly to result 1–10 (tabs and history only) |
| `Esc` | Close palette |
| `⌃A` / `Home` | Move cursor to start of input |
| `⌃E` / `End` | Move cursor to end of input |
| `⌃K` | Delete from cursor to end of line |
| `⌃U` | Delete from cursor to start of line |
| `⌘V` | Paste from clipboard |

`⌘⇧↵` opens whatever is selected — an open tab, a history entry, a typed URL, or a search — in a **private tab**. It gets its own in-memory WebKit data store, so cookies, localStorage, and cache are separate from the workspace and vanish when the tab closes. Private tabs never write to history, the session file, the favicon cache, or the `⌘⇧T` reopen list, and popups they open stay private. They show a `Private` pill in the palette and are not restored on restart.

Pages saved with `⌘⇧L` show first, with a `Later` pill, when the query is empty; opening one removes it from the queue. Start the query with `/` to search page text instead of titles and URLs: every word must match as a prefix, results are most recent first, and each shows the passage that matched. The index keeps the first few kilobytes of text of the last 2000 pages in `page_index.json`. Open tabs also show how much memory their page uses, in megabytes, so you can see which tab is eating your RAM.

### AI sidebar (`⌘⇧A`)

The sidebar overlays the page on the right — the page content underneath is not resized.

| Shortcut | Action |
|----------|--------|
| `↵` | Send prompt |
| `⇧↵` | Insert newline |
| `Esc` | Stop the running turn |
| `⌃D` / `⌃U` | Scroll the conversation down / up |
| `⌃T` / `⌃B` | Jump to start / end of the conversation |
| `↵` *(agent field)* | Pick the highlighted agent; with the list closed, create the session |
| `Esc` *(agent field)* | Close the list of agents, then the new-session form |

**Prompt history:**

- `⌃P` / `⌃N` — Older / newer prompts, most recently used first
- `⌃R` — Search back through the history
- `⌃E` — Accept the grey suggestion
- `⌃U` — Clear from the cursor to the start

History persists across sessions (`ai_prompt_history.json`).

**Repeatable tasks.** Octoweb ships with browser workflows: watch a page for changes, compare open tabs, cancel a subscription, fill a form from memory, summarize a thread, digest what you saved for later. Type `/workflow ` and pick one from the dropdown, then give it its input. The assistant can also start them itself with its `tap` tool, so you can put a job on a schedule: `/schedule add when=... every=... message="<workflow and input in plain words>"`. When the message fires, the assistant runs the workflow in the background and tells you the result. Pending routines show as a ⏱ chip in the header (click it to list them). Routines fire only while Octoweb is running, since the assistant session is the scheduler.

### Inline AI edit (`⌘⇧E`)

Select text on any page and press `⌘⇧E` to open the inline edit modal. The AI can rewrite, summarize, translate, or transform the selected text.

| Shortcut | Action |
|----------|--------|
| `↵` | Submit transformation |
| `⇧↵` | Insert newline |
| `Esc` | Close modal |

Prompt history works the same as in the sidebar (`⌃P`, `⌃N`, `⌃R`, `⌃E`, `⌃U`).

### Find-in-page (`⌘F`)

On a page, matches are highlighted (up to 5000) and the page's text is not changed. In the terminal, Find searches only the split in focus, including its scrollback; `Esc` returns the keyboard to that shell.

| Shortcut | Action |
|----------|--------|
| `↵` | Next match |
| `⇧↵` | Previous match |
| `Esc` | Close find bar |

### Page zoom

| Shortcut | Action |
|----------|--------|
| `⌘=` | Zoom in |
| `⌘-` | Zoom out |
| `⌘0` | Reset zoom |

---

## Install

**Homebrew** (recommended):

```bash
brew install --cask muvon/tap/octoweb
```

**Direct download:** the notarized DMG for Apple Silicon from [octoweb.xyz/download](https://octoweb.xyz/download). Open it and drag `Octoweb.app` into `/Applications`.

**Updates:** Octoweb checks for a new version once a day, downloads it in the background and installs it when you quit. Turn either off in Settings → General → Updates. The Homebrew cask installs the same DMG, so it updates the same way. Details: [docs/auto-updates.md](docs/auto-updates.md).

**Build from source** (requires the Rust toolchain, Xcode Command Line Tools and `jq`; a release build also needs `create-dmg`):

```bash
git clone https://github.com/muvon/octoweb
cd octoweb

# Dev build (ad-hoc signed, no cert needed)
./build.sh --dev

# Release build (requires Developer ID cert)
./build.sh

# Publish a release as a Sparkle update (owner only, see docs/auto-updates.md)
./release.sh

# Run
open dist/Octoweb.app
```

Or install to Applications:
```bash
cp -r dist/Octoweb.app /Applications/
```

---

## Configuration

Config lives at `~/Library/Application Support/octoweb/config.toml`. Created on first launch with defaults.

Open Settings with `⌘,` to configure visually, or edit the file directly:

```toml
home_page                = "https://www.google.com"
search_engine            = "https://www.google.com/search?q={}"
max_history              = 1000
window_width             = 1280
window_height            = 800
ai_edit_auto_hide        = false      # auto-hide inline edit after submit
max_prompt_history       = 50         # editor prompt history size
max_ai_prompt_history    = 50         # sidebar prompt history size
max_acp_session_messages = 500        # chat messages kept per AI session (oldest dropped first)
proactive_learning       = false      # enable background learning agent (default: off)
learning_interval_min    = 30         # minutes between learning runs (5 at least)
aggressive_hibernation   = false      # unload idle background tabs sooner (no effect on Macs with 8 GB or less)
max_tabs                 = 500        # max open tabs; above it the least recently used are closed (0 = no limit)
later_days               = 14         # days a "save for later" page stays queued (0 = forever)
```

**Persistence:**

- **Session** — Open tabs and active tab restored on next launch
- **History** — Browsing history up to `max_history` entries
- **Favicons** — Cached as base64 data-URIs, no network on startup
- **Prompt history** — Separate histories for inline edit and sidebar

---

## What it is (and isn't)

Octoweb is an experiment. It works as a browser — WebKit rendering, tab management, session restore, back/forward gestures, progress bar, error pages — and it tries out an idea: the browser itself can be an AI client, not just a container for AI extensions.

It's macOS only, and will stay that way for now, because it is built on macOS APIs: WKWebView via wry, and AppKit for shortcuts, the dock icon and menus.

Don't expect it to replace your main browser.

---

## Tech stack

- **[wry](https://github.com/tauri-apps/wry)** — WebView (WKWebView on macOS)
- **[tao](https://github.com/tauri-apps/tao)** — windowing + event loop
- **[octomind](https://github.com/muvon/octomind)** — runs the AI agents behind the sidebar
- **[tokio-tungstenite](https://github.com/snapview/tokio-tungstenite)** — WebSocket client for the octomind server
- **[rmcp](https://github.com/modelcontextprotocol/rust-sdk)** — MCP server (AI browser control)
- **AppKit `NSEvent` monitor** — keyboard shortcuts inside the app, with no Accessibility permission
- Rust, release profile: LTO + `codegen-units=1` + stripped binary

---

## License

[Apache 2.0](LICENSE)
