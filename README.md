<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>Sync the context you see to your AI.</strong></p>
<p align="center">
  <a href="./README.zh-CN.md">简体中文</a>
</p>

Capy connects the chats, web pages, terminal output and other apps you’ve seen across your Mac, syncing your human-perspective working context to any AI agent on demand:

- Finish a requirement discussion in chat, switch to Claude Code and pick it up without copy-pasting
- Check an error in the browser and a test run in Terminal, then let Codex pull both clues on its own
- Forget where you saw a config value days ago—search and scrub straight to the frame in Shuttle

![Capy Shuttle timeline playback and OCR inspector](./assets/shuttle-preview.png)

## Features

- **Recall human-perspective context.** One-step MCP setup for 30+ clients (Claude Code, Codex, Cursor, Antigravity, Gemini CLI, Copilot, OpenCode, Hermes Agent, OpenClaw and more—see full list below; run `capy agents --snippet` for others), giving any agent fast cross-window context lookup.
- **Verify sources and replay.** Inspect original text by time, app or keyword, and scrub through saved snapshots on a timeline in the native Shuttle viewer.
- **Native and lightweight.** Built with Rust and Apple Vision OCR (~**4.3 MB** release archive, zero cloud backend or telemetry); ~**9 MiB** idle RSS and **0.6–3.2 ms** P50 search across 50k encrypted records, with change detection, working hours, Full / Balanced / Lite modes and storage caps ([benchmarks](./docs/security-and-performance.md)).
- **Local encrypted storage.** History stays on your Mac, encrypted with SQLCipher (AES-256) using keys in macOS Keychain, with local screenshots encrypted as well.
- **Privacy filtering and access control.** Filters out password managers, sensitive window titles and URLs by default, with customizable allowlist and denylist rules; MCP image sharing is off by default, and agent access can be paused at any time.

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

<details>
<summary>Offline setup bundle and building from source</summary>

- **Offline setup bundle:** Unzip the bundle and open `Capy/Install.command` (installs to `~/.local/bin` by default).
- **Build from source** (requires stable Rust, Xcode Command Line Tools and macOS 14+ SDK):

```sh
cargo build --release --locked --bins
export PATH="$PWD/target/release:$PATH"
bash macos-shuttle/build_shuttle.sh
```

</details>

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

![Codex showing the Capy MCP configuration and a prompt to find the Shuttle guide in Chrome](./assets/demo-ai-assistant.png)

**Optional Agent Skill** ([skills/capy/SKILL.md](./skills/capy/SKILL.md)): install it so your agent proactively recalls cross-window context, uses two-stage lookup, and verifies OCR evidence against local files:

```sh
npx skills add tajpure/Capy
```

You can also copy [skills/capy/SKILL.md](./skills/capy/SKILL.md) into your client’s skills folder manually, or paste its rules into `CLAUDE.md` / `AGENTS.md`.

#### Interactive Home (`capy`)

Run `capy` with no arguments to open the interactive Home menu. Start or stop capture, manage AI agent access, search history, launch Shuttle, inspect status and adjust privacy or retention settings (navigate with arrow keys or press `1–9`):

```sh
capy
```

![Capy interactive Home](./assets/demo-home.png)

#### Resume recent context (`capy resume`)

Gather the latest matching session by app name or topic along with related cross-window records, then inspect the full text with `capy read <id>`:

```sh
capy resume --from "Google Chrome" Shuttle
```

![Capy resuming the Shuttle guide in Chrome with a related terminal command](./assets/demo-resume.png)

#### Search across apps (`capy search`)

Search saved local history by keyword, app or time range with highlighted snippets, window titles and URLs:

```sh
capy search "Shuttle"
```

![Capy search results for Shuttle in Chrome and Alacritty](./assets/demo-search.png)

#### Replay and inspect in Shuttle (`capy shuttle`)

Run `capy shuttle` to scrub saved snapshots across apps by date, color-coded app ribbon or keyword, and copy reflowed OCR text from the inspector panel (shown at the top):

```sh
capy shuttle
```

#### Privacy and access control (`capy privacy`)

Review connected agents, capture mode and exclusion rules at any time. Run `capy privacy pause` to block agent queries immediately (`capy privacy resume` to re-enable, `capy stop` to stop capture):

```sh
capy privacy pause
```

![capy privacy pause demo](./assets/demo-privacy.png)

---

<details>
<summary>Supported MCP clients (30+) and MCP tools</summary>

**Built-in one-step setup** (open **Agent access** in `capy`; for other local stdio clients run `capy agents --snippet`):
- **Editors & extensions:** Cursor, Windsurf, Antigravity, VS Code, VS Code Insiders, Cline / Roo Code, Continue IDE, Zed, JetBrains AI, JetBrains Junie, Amazon Q, Augment Code, Kiro IDE & CLI, Kilo Code
- **CLI & desktop assistants:** Claude Code, Claude Desktop, Codex, Gemini CLI, GitHub Copilot CLI, OpenCode, Factory Droid, Cline CLI, Mistral Vibe, Warp, LM Studio, OpenClaw, Hermes Agent, Goose
- **Additional tools:** Qwen Code, Kimi Code CLI, Qoder, CodeBuddy IDE, iFlow CLI, TRAE / TRAE CN / TRAE SOLO / TRAE SOLO CN

**Read-only MCP tools:**
- `resume_context`: Continue a task by source app or topic with related cross-window clues
- `search_memory`: Search saved OCR text by keyword, app and time range
- `get_timeline_overview`: Browse chronological activity for a date
- `read_session_detail`: Read full text for one `session_id` (paginated; screenshot sharing off by default)

</details>

[Security and performance](./docs/security-and-performance.md) · [Agent Skill](./skills/capy/SKILL.md) · [GPL-3.0-only](./LICENSE)
