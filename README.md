<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>Sync the context you see to your AI.</strong></p>
<p align="center">
  <a href="./README.zh-CN.md">简体中文</a>
</p>

Capy connects the chats, web pages, terminal output and other app content you’ve seen across your Mac, syncing your real working context to any AI agent on demand.

## Features

- **Recall human-perspective context.** Gives AI agents fast, on-demand search over your human-perspective working context.
- **Check the source.** Search original text by time, app or keyword, and replay saved snapshots in Shuttle.
- **Native and lightweight.** Built with Rust and Apple Vision OCR with a small native footprint and no cloud backend. Change detection, working hours, Full / Balanced / Lite modes and configurable storage caps keep background and disk overhead low.
- **Encrypted and under your control.** The history database uses SQLCipher with keys stored in macOS Keychain, and saved screenshots are encrypted locally. New installs use Full mode with 7-day screenshot retention, and MCP image sharing is off by default. Limit capture to selected apps or pause agent access at any time.

## Get started

Requires an Apple Silicon Mac running macOS 14 or later.

### 1. Install

**Option 1: Homebrew**

```sh
brew install tajpure/tap/capy
```

**Option 2: Install script**

```sh
curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh | sh
```

Offline setup bundles and building from source are also available in [Install and upgrade](./docs/product-guide.md#install-and-upgrade).

### 2. First-time setup

```sh
capy setup
```

The wizard walks through three steps:
1. **Review mode and retention.** New installs use Full mode (7-day local screenshot retention). To keep text without screenshots, run `capy mode balanced` before setup, or use `capy mode` to switch between Full, Balanced and Lite. Run `capy setup --preview` to inspect settings without making changes.
2. **Grant permissions and start capture.** Allow Screen Recording and Accessibility when prompted by macOS.
3. **Authorize AI assistants.** Toggle clients with Space, press Enter to save, then restart the selected clients and open a new conversation. Connected clients may send retrieved content to their model providers.

### 3. Quick usage

#### Call Capy from your AI assistant

In any authorized client (such as Claude Code, Codex or Cursor), ask it to pull recent context from chats, web pages or terminal output through Capy instead of copying and pasting:

![Calling Capy MCP from an AI assistant](./assets/demo-ai-assistant.png)

#### Interactive Home (`capy`)

Run `capy` with no arguments to open the interactive Home menu. Start or stop capture, manage AI agent access, search history, launch Shuttle, inspect status and adjust privacy or retention settings (navigate with arrow keys or press `1–9`):

```sh
capy
```

![Capy interactive Home](./assets/demo-home.png)

#### Resume recent context (`capy resume`)

Gather the latest matching session by app name or topic along with related cross-window records, then inspect the full text with `capy read <id>`:

```sh
capy resume Claude
```

![capy resume demo](./assets/demo-resume.png)

#### Search across apps (`capy search`)

Search saved local history by keyword, app or time range with highlighted snippets, window titles and URLs:

```sh
capy search "shipping"
```

![capy search demo](./assets/demo-search.png)

#### Replay and inspect in Shuttle (`capy shuttle`)

Run `capy shuttle` to scrub saved snapshots across apps by date, color-coded app ribbon or keyword, and copy reflowed OCR text from the inspector panel:

```sh
capy shuttle
```

![Capy Shuttle timeline playback and OCR inspector](./assets/shuttle-preview.png)

#### Privacy and access control (`capy privacy`)

Review connected agents, capture mode and exclusion rules at any time. Run `capy privacy pause` to block agent queries immediately (`capy privacy resume` to re-enable, `capy stop` to stop capture):

```sh
capy privacy pause
```

![capy privacy pause demo](./assets/demo-privacy.png)

---

[Product guide](./docs/product-guide.md) · [Security and performance](./docs/security-and-performance.md) · [Privacy and access](./docs/product-guide.md#privacy-and-access) · [MCP reference](./docs/product-guide.md#mcp-reference) · [GPL-3.0-only](./LICENSE)
