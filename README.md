<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>Sync the context you see to your AI.</strong></p>
<p align="center">
  <a href="https://github.com/tajpure/capy/releases"><img src="./assets/badges/releases.svg" alt="GitHub Releases" /></a>
  <img src="./assets/badges/macos.svg" alt="macOS 14 or later" />
  <img src="./assets/badges/chip.svg" alt="Apple Silicon" />
  <a href="./LICENSE"><img src="./assets/badges/license.svg" alt="GPL-3.0-only" /></a>
</p>
<p align="center">
  <a href="./README.zh-CN.md">简体中文</a>
</p>

Capy saves **visible text** from allowed foreground windows locally on your Mac. Connected agents like Codex, Claude Code, and Cursor can query that history across chats, browsers, and terminals, or pick up a task from another assistant without copy-pasting.

## Use cases

Expand a scenario to see what the assistant finds from a single prompt. The animations use sample data.

<details open>
<summary><strong>An interrupted Claude Code session</strong> · “Pick up where Claude Code left off.”</summary>

![Codex uses Capy to find Claude Code’s notes and a failing test in Terminal. It checks the code, fixes pagination and verifies offsets of 0 and 10.](./assets/demo-handoff-en.gif)

</details>

<details>
<summary><strong>Shipping rules in Slack and Linear</strong> · “Apply the shipping rules from Slack and Linear.”</summary>

![Claude Code uses Capy to pull shipping rules from Slack and Linear, update shipping.js, and verify that shipping costs $5 below $50 and is free at $50 or more](./assets/demo-chat-to-claude-en.gif)

</details>

<details>
<summary><strong>An upload error and a failing test</strong> · “Why did that upload fail? Fix it.”</summary>

![Codex compares the browser error with the failed test, changes the upload limit check from less than to less than or equal to, and tests both file sizes](./assets/demo-debug-codex-en.gif)

</details>

<details>
<summary><strong>A permissions decision in ChatGPT</strong> · “Implement the plan we picked in ChatGPT.”</summary>

![Codex retrieves the final ChatGPT decision, changes the permission check to use the client ID and verifies that approving A leaves B blocked.](./assets/demo-permissions-en.gif)

</details>

<details>
<summary><strong>A monthly report deadline in Slack</strong> · “Draft a reminder for the report due date.”</summary>

![Codex looks up yesterday’s Slack thread with Capy, finds the Thursday 4 PM deadline and drafts a reminder for the team.](./assets/demo-report-en.gif)

</details>

<details>
<summary><strong>A browser article about plant growth</strong> · “How much daily light worked best?”</summary>

![Codex uses Capy to retrieve a sample article and compare three groups of seedlings. Those given 9 hours of light per day grew the most, gaining 5 cm in one week.](./assets/demo-article-en.gif)

</details>

Capy only shares **saved records** with assistants. It can’t stream your screen, fill in passages it never captured, or read unopened attachments. Capy needs a recognizable page URL to identify ChatGPT conversations in a browser. When several tasks could match, the assistant asks you to choose.

## Before you install

- **Chats may be recorded.** Capy captures eligible foreground windows. Limit capture to selected work apps during setup or with `capy config allow`. Allowing a browser can include personal tabs. Filters affect new captures only.
- **History is encrypted locally.** Capy sends no telemetry. Full keeps screenshots for seven days by default. Balanced saves no new screenshots and still needs Screen Recording. Text has no automatic expiry by default. Older long records may be shortened.
- **Connected assistants can query history.** Results may include full session text. Clients may forward results to model providers. MCP screenshot sharing is off by default. Automatic recall attempts to filter unrelated chats. Authorized clients can still search or read specific saved sessions.
- **Stay in control.** From the menu bar you can **pause/resume AI queries**, inspect **Recent AI Activity**, **clean the last 5 or 15 minutes**, or press `⌥⌘S` anytime to open Shuttle. CLI equivalents remain available: `capy privacy pause`, `capy stop`, `capy audit --details`, and `capy clean --last 15m --dry-run`.
- **Start small.** During `capy setup`, you can pick **Balanced mode** (text only, no screenshots) and allow only two or three work apps. Run `capy uninstall --purge` later to remove the daemon, MCP links, local data, and Keychain key.

## Quick start

Requires an Apple Silicon Mac running macOS 14 or later.

```sh
brew install tajpure/tap/capy
capy setup
```

1. Choose a capture mode and which apps to record. Review the settings, confirm capture, then grant Screen Recording and Accessibility when prompted.
2. Select AI clients with Space and save with Enter; confirm the optional Agent Skill prompt for supported clients if you want automatic recall. Keep the `CapyCheck` code visible until setup confirms it has been saved.
3. Restart a connected client, open a new chat and ask “Use Capy to find the number after CapyCheck on my latest setup screen.” Compare the answer with the code.

If Terminal is excluded, type the test line in an allowed app. Lite requires TextEdit. Press Esc to skip. If your installed version has no test code, use the manual check below. The optional [Agent Skill](./skills/capy/SKILL.md) is offered during `capy setup` and guides assistants to look up references to other windows.

<details>
<summary>Install script</summary>

```sh
curl -fsSL https://raw.githubusercontent.com/tajpure/capy/main/scripts/install.sh | sh
```

The package includes the `capy` CLI, background capture and MCP services, a menu bar app and the Shuttle viewer. The script installs to `~/.local/bin` by default. If your shell cannot find `capy`, run `export PATH="$HOME/.local/bin:$PATH"`.

</details>

<details>
<summary>Offline setup bundle and building from source</summary>

- **Offline setup bundle.** Download the file ending in `-setup.zip` from [GitHub Releases](https://github.com/tajpure/capy/releases), unzip it and open `Capy/Install.command`. The setup wizard starts automatically after installation.
- **Build from source** (requires stable Rust, Xcode Command Line Tools and macOS 14+ SDK):

```sh
cargo build --release --locked --bins
export PATH="$PWD/target/release:$PATH"
bash macos-shuttle/build_shuttle.sh
```

</details>

<details>
<summary>Manual verification and troubleshooting</summary>

`verified` means the client successfully called a tool. “Test record returned” means Capy returned this setup code to the client. Check the assistant’s answer separately.

1. Run `capy status` to confirm the daemon is running and check the capture mode and macOS permissions.
2. In a new TextEdit document, type `CapyCheck` followed by a harmless word of your choice. Keep the window in front for a few seconds. Switch to Terminal and run `capy search "CapyCheck" --last 15m`. Look for the TextEdit document in the results.
3. Start a new chat in a connected client and ask “Use Capy to find the word I typed after CapyCheck in TextEdit.” Check the answer, then run `capy agents` and look for `verified` next to the client. Run `capy audit --limit 5` to inspect recent tool calls.

If local search works but the assistant cannot find the document, run `capy doctor` (or `capy doctor --json`). It checks for multiple installations, compares enabled MCP commands, versions and data directories with the daemon, and checks whether AI queries are paused. It never runs commands from client configs or prompts for a password. The silent database check runs as the CLI. A separate MCP executable can have different Keychain access, so the report also shows any recorded MCP denial until a tool succeeds.

MCP ships with Capy. If a client points to a development build or a version-specific Homebrew path, run `capy agents --snippet` from the installation you intend to keep. Include the same `--data-dir` and `--config` overrides if applicable. Update the client's Capy command and arguments, keeping your tool permissions. New Homebrew connections use the stable `opt` link when it points to the same executable. Reconnect the client after upgrades to load the new server. Doctor leaves client configurations unchanged.

</details>

## Features

- **Recall human-perspective context.** One-step MCP setup for 30+ clients (Claude Code, Codex, Cursor, Antigravity, Gemini CLI, Copilot, OpenCode, Hermes Agent, OpenClaw and more—see full list below; run `capy agents --snippet` for others), giving any agent fast cross-window context lookup.
- **Verify sources and replay.** Inspect original text by time, app or keyword, and scrub through saved snapshots on a timeline in the native Shuttle viewer.
- **Native macOS app.** Capy uses Rust and Apple Vision OCR, runs locally and sends no telemetry. In everyday use, we estimate the background process averages **50 MiB of memory** and **7% CPU**. In [search benchmarks](./docs/security-and-performance.md) with 50,000 encrypted records, median latency ranged from **0.6 to 3.2 ms**.
- **Local encrypted storage.** History stays on your Mac, encrypted with SQLCipher (AES-256) using keys in macOS Keychain, with local screenshots encrypted as well.
- **Privacy filtering and access control.** Filters out password managers, sensitive window titles and URLs by default, with customizable allowlist and denylist rules; MCP image sharing is off by default, and agent access can be paused at any time.

<details>
<summary><strong>Local architecture and data flow</strong> · What can an AI assistant read?</summary>

```mermaid
flowchart LR
  subgraph Mac["Your Mac"]
    A["capyd<br/>Capture and filter"] --> C[("Encrypted history")]
    C --> D["CLI and Shuttle"]
    C -->|Read-only MCP| F["AI client"]
  end
  F -.->|May forward results| G["Model provider"]
  style Mac fill:#f5f8fb,stroke:#95a9bd,color:#243e54
  classDef local fill:#e5f4ee,stroke:#47846e,color:#164535
  class A,C,D,F local
  style G fill:#fff1e5,stroke:#b26b42,color:#763a18
```

Capy queries saved records only. Full supports screenshot replay. In TextEdit, it keeps visible text from Accessibility and uses OCR to fill in missing text, including words in images. Other apps use OCR. Balanced saves text only. Lite reads visible TextEdit text through Accessibility only. MCP screenshot sharing is off by default.

</details>

## Usage

### Call Capy from your AI assistant

You just read the [Shuttle playback guide](./assets/demo-shuttle-guide-en.png). By the time you switch to a new Codex chat, you’ve forgotten how to step through frames.

> What were those shortcuts I just saw?

**You didn’t even type “Shuttle.”** Codex retrieved the guide through Capy and listed all three shortcuts, saving you a trip back to find the page and copy the text.

![Actual Codex CLI session showing the short question, the capy.resume_context call, and the Shuttle shortcuts for playback, stepping through frames, and switching sessions.](./assets/demo-codex-result-en.png)

<details>
<summary>See the imported sample guide and test setup</summary>

![Sample Shuttle guide showing the shortcuts for playback, stepping through frames, and switching sessions](./assets/demo-shuttle-guide-en.png)

For this test, we imported the guide text as a single sample record into an isolated Capy database. Codex CLI had the Capy MCP server connected and the [Agent Skill](./skills/capy/SKILL.md) installed. The question above was the only input in the new chat.

Run `codex mcp get capy` to check your connection settings.

</details>

<details>
<summary>Install the optional Agent Skill</summary>

`capy setup` offers to install the built-in [Agent Skill](./skills/capy/SKILL.md) for selected clients with a standard skills directory (such as Claude Code, Codex, Cursor, Antigravity, Gemini CLI and OpenCode), and `capy uninstall` removes it automatically.

If you skipped that step or want to install it separately for another client, run:

```sh
npx skills add tajpure/capy
```

You can also copy [skills/capy/SKILL.md](./skills/capy/SKILL.md) into your client’s skills folder manually, or paste its rules into `CLAUDE.md` / `AGENTS.md`.

</details>

### Interactive Home (`capy`)

Run `capy` with no arguments to open the interactive Home menu. Start or stop capture, manage AI agent access, search history, launch Shuttle, inspect status and adjust privacy or retention settings (navigate with arrow keys or press `1–9`):

```sh
capy
```

![Capy interactive Home](./assets/demo-home.png)

### Resume recent context (`capy resume`)

Gather the latest matching session by app name or topic along with related cross-window records, then inspect the full text with `capy read <id>`:

```sh
capy resume --from "Google Chrome" Shuttle
```

![Capy resuming the Shuttle guide in Chrome with a related terminal command](./assets/demo-resume.png)

### Search across apps (`capy search`)

Search saved local history by keyword, app or time range with highlighted snippets, window titles and URLs:

```sh
capy search "Shuttle"
```

![Capy search results for Shuttle in Chrome and Alacritty](./assets/demo-search.png)

### Replay and inspect in Shuttle (`capy shuttle`)

Run `capy shuttle` to scrub saved snapshots across apps by date, color-coded app ribbon or keyword, and copy reflowed OCR text from the inspector panel:

```sh
capy shuttle
```

![Capy Shuttle timeline playback and OCR inspector](./assets/shuttle-preview.png)

<details>
<summary><strong>Replay in Shuttle</strong> · What was the staging timeout two days ago?</summary>

Select the date in Shuttle and search for `timeout`. Scrub back from `local.toml` to `staging.toml`. The saved screen and the OCR text both show `timeout_ms = 15000`, a 15-second timeout.

![Shuttle filters the timeline by date and keyword, then shows the 15-second timeout in staging.toml alongside the extracted text](./assets/demo-shuttle-search-en.gif)

</details>

### Privacy and access control (`capy privacy`)

Run `capy privacy` to check the current state. **Optional actions** lists commands you can run separately. **Read-only commands** shows how to inspect settings, count records or preview cleanup.

- **AI queries.** Use `capy privacy pause` to block new queries and `capy privacy resume` to allow them again. Capture stays in its current state.
- **Local capture.** Use `capy stop` to stop capture and `capy start` to start it. Saved history and AI access stay unchanged.

![With capture already stopped, pausing AI queries leaves separate options to resume access or start capture](./assets/demo-privacy.png)

---

<details>
<summary>Supported MCP clients (30+) and MCP tools</summary>

**Built-in one-step setup** (open **Agent access** in `capy`; for other local stdio clients run `capy agents --snippet`):
- **Editors & extensions:** Cursor, Windsurf, Antigravity, VS Code, VS Code Insiders, Cline / Roo Code, Continue IDE, Zed, JetBrains AI, JetBrains Junie, Amazon Q, Augment Code, Kiro IDE & CLI, Kilo Code
- **CLI & desktop assistants:** Claude Code, Claude Desktop, Codex, Gemini CLI, GitHub Copilot CLI, OpenCode, Factory Droid, Cline CLI, Mistral Vibe, Warp, LM Studio, OpenClaw, Hermes Agent, Goose
- **Additional tools:** Qwen Code, Kimi Code CLI, Qoder, CodeBuddy IDE, iFlow CLI, TRAE / TRAE CN / TRAE SOLO / TRAE SOLO CN

**Read-only MCP tools**

| Tool | What it does |
| --- | --- |
| `resume_context` | Recalls recent work. Pass an app or topic, or use `target_kind` for a decision, error, article or work group chat |
| `query_sessions` | Searches by keyword, app or time range. Omit the keyword to browse the timeline |
| `read_session` | Reads session text, a timeline or a specific frame by ID. Supports pagination and batches of up to five sessions |

</details>

<details>
<summary>Upgrade and uninstall</summary>

**Upgrade**
- Installed via Homebrew: `brew upgrade capy`
- Installed via install script or offline bundle: `capy upgrade`

**Uninstall**

1. Preview changes with `capy uninstall --dry-run`. Run `capy uninstall` to stop capture and disconnect clients while keeping your history. To **permanently delete history, settings and the Keychain key** as well, use `capy uninstall --purge` instead.
2. For Homebrew, run `brew uninstall capy`. For script or offline installs, check the paths printed by the uninstaller and follow its instructions to remove the program files. Keep any unrelated tools in the default install directory, `~/.local/bin`.
3. If you installed the Agent Skill, remove its `capy` folder from your client’s skills directory. You can revoke Capy’s permissions in macOS **Privacy & Security**.

</details>

<details>
<summary>FAQ</summary>

- **Does connecting an AI client send all of my screen history to the cloud?**<br>
  Capture, OCR and indexing run on your Mac. Connecting a client does not automatically upload your history. An assistant can initiate queries, and the Agent Skill can trigger a lookup even when you don’t mention Capy. Results can include full session text, which the client may forward to its model provider. Screenshot sharing is off by default. Run `capy privacy pause` to block future MCP queries while local capture continues.
- **What if macOS Screen Recording or Accessibility permissions stop working after an upgrade?**<br>
  macOS occasionally requires re-toggling permissions after binary updates. Open **System Settings → Privacy & Security → Screen Recording / Accessibility**, toggle Capy off and back on, then run `capy stop && capy start`.
- **How do I keep text only without saving screenshots?**<br>
  Run `capy mode balanced` to stop saving new screenshots, or configure screenshot retention days and `max_storage_gb` to cap media storage.
- **Will running it in the background drain battery or wear out my SSD?**<br>
  Capy skips unchanged screens and pauses capture and OCR outside working hours, while locked, or when idle. CPU usage varies with screen activity. The [off-hours benchmark](./docs/security-and-performance.md) measured the daemon with capture and OCR paused.

  With screenshots enabled, a rough storage estimate is **300 MiB**, including **30 MiB** for the database and **270 MiB** for screenshots. Actual usage depends on the number of records and how long you keep screenshots. To reduce writes, use `capy mode balanced` to stop saving new screenshots. Full mode keeps screenshots for 7 days by default.
- **How does Capy differ from Screenpipe or Rewind?**<br>
  Capy runs locally on macOS with no cloud backend and does not record audio or video. The [v0.4.8 download](https://github.com/tajpure/Capy/releases/tag/v0.4.8) is about **9.7 MB**. Capy gives coding agents like Claude Code, Codex, and Cursor read-only MCP access to saved foreground text, with Shuttle for visual replay.
- **Are Intel Macs supported?**<br>
  Capy currently requires an Apple Silicon Mac running macOS 14 or later.

</details>

## Feedback and contributions

Report bugs or suggest improvements in [GitHub Issues](https://github.com/tajpure/capy/issues). For bugs, include your macOS version, the output of `capy --version`, steps to reproduce and the expected result. Remove private messages, secrets and sensitive paths from screenshots and logs.

[Pull requests](https://github.com/tajpure/capy/pulls) are welcome. Describe the change and how you verified it. For Rust changes, run `cargo fmt --all -- --check` and `cargo test --locked`. See the [CI workflow](./.github/workflows/ci.yml) for native UI checks.

[Security and performance](./docs/security-and-performance.md) · [Agent Skill](./skills/capy/SKILL.md) · [GPL-3.0-only](./LICENSE)
