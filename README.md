<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>Sync the context you see to your AI.</strong></p>
<p align="center">
  <a href="./README.zh-CN.md">简体中文</a> ·
  <a href="./assets/Capy-Demo.mp4">Watch the demo (中文)</a> ·
  <a href="./docs/product-guide.md">Product guide</a>
</p>

Capy connects the chats, web pages, terminal output and other app content you’ve seen across your Mac, syncing your real working context to any AI agent on demand.

- **Continue across apps.** Open [Agent access](./docs/product-guide.md#supported-mcp-clients) to connect Claude Code, Codex, Cursor, Antigravity, Gemini CLI, Copilot, OpenCode, Hermes Agent, OpenClaw and more. Run `capy agents --snippet` for other local MCP clients.
- **Check the source.** Search original text by time, app or keyword, and replay saved snapshots in Shuttle.
- **Native and lightweight.** Built with Rust and Apple Vision OCR with no cloud backend (~4.3 MB release archive). On Apple M1, the background daemon averages ~0.02% CPU and ~9.1 MiB RSS while idle/off-hours (~11 MiB per MCP query process), and 50,000 encrypted text sessions take ~47 MiB on disk. Change detection, working hours, Full / Balanced / Lite modes and a configurable `max_storage_gb` media cap keep background and storage overhead low.
- **Encrypted and under your control.** The history database uses SQLCipher with keys stored in macOS Keychain, and saved screenshots are encrypted locally. New installs use Full mode with 7-day screenshot retention, and MCP image sharing is off by default. Limit capture to selected apps or pause agent access at any time.

## Get started

Requires an Apple Silicon Mac running macOS 14 or later.

### 1. Install

```sh
brew install tajpure/tap/capy
# or via npm:
npm install -g capy-cli
# or via install script:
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

- **Ask your AI assistant:** In any authorized client, ask it to use Capy to pull in context from recent chats, web pages or terminal output instead of copying and pasting.
- **Use from the terminal:**

```sh
capy                                          # Open interactive Home (search, agents, privacy)
capy resume wechat                            # Resume recent context by app or keyword
capy search "keyword"                         # Search saved history
capy shuttle                                  # Open Shuttle timeline playback
capy privacy pause                            # Pause agent queries (capy stop to stop capture)
```

- **Replay in Shuttle:** Run `capy shuttle` to scrub saved snapshots across apps by time or keyword and inspect reflowed OCR text side by side.

![Capy Shuttle timeline playback and OCR inspector](./assets/shuttle-preview.png)

[Product guide](./docs/product-guide.md) · [Privacy and access](./docs/product-guide.md#privacy-and-access) · [MCP reference](./docs/product-guide.md#mcp-reference) · [GPL-3.0-only](./LICENSE)
