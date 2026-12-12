<p align="center">
  <img src="./assets/logo.png" width="128" height="128" alt="Capy Logo" />
</p>

<h1 align="center">Capy — The Dashcam for Your Mac</h1>

<p align="center">
  <strong>Loop-recorded locally, 7-day auto-wipe, ready for any AI.</strong><br/>
  Pure local loop recording, automatic 7-day visual expiry, and permanent high-density text memory — ready to feed into Claude, Codex, Antigravity, or Cursor via MCP.
</p>

<p align="center">
  <strong>English</strong> | <a href="./README.zh-CN.md">简体中文</a>
</p>

---

## Why Capy?

Your AI assistants (Claude, Cursor, Antigravity, etc.) know your codebase, but have zero visibility into everything else you do on your Mac — requirements discussed in Slack/WeChat, docs and error logs read in the browser, or terminal sessions across tabs.

- **Cross-App Context Blindspot**: You constantly screenshot, copy-paste, and re-explain background to AI; after an interruption or context switch, even you lose track of where you left off.
- **Privacy Anxiety with Screen Recorders**: Always-on screen capture is deeply sensitive. Cloud uploads, closed-source binaries, and permanent screenshot archives make most people reluctant to keep them running.
- **Noise, Resource & Token Bloat**: Raw OCR is packed with static UI chrome and scroll duplicates that blow up LLM context windows, while running background LLMs to clean it burns API credits and battery.
- **Walled-Garden Workflows**: Existing memory tools lock your history inside yet another standalone app instead of feeding the AI tools you already use every day.

Capy turns your screen history from heavy, high-risk recordings into **lightweight, 100% local, privacy-first working memory that any AI can query on demand via MCP**.

---

## Core Highlights (Phase 1 MVP)

- **Zero-Cloud & Zero-Network Guarantee**: Core Rust binaries (`capy` & `capyd`) contain **zero HTTP/networking dependencies**. All screen OCR and memory indexing run 100% offline on your Mac.
- **0 Background LLM / 0 Extra API Cost**: Uses Apple Silicon hardware-accelerated `ScreenCaptureKit` + `Vision` OCR and a deterministic **L1–L4 cleaning pipeline** (~20x noise compression, < 40 MB resident RAM).
- **Dashcam Loop Storage**:
  - **Within 7 Days**: Retains lightweight compressed visual frame snapshots (`.heic`) + `zstd`-compressed OCR bounding boxes in `frames`.
  - **After 7 Days**: Automatically unlinks expired visual/audio files while keeping purified text, timestamps, URLs, and context anchors permanently in SQLite + FTS5 (`< 100 MB/year`).
- **Paranoid Privacy Circuit Breakers**:
  - Auto-suspends before capturing a single pixel when **1Password, Bitwarden, Apple Passwords, Keychain Access**, browser **Incognito / Private** windows, or **banking/payment URLs** are active, or when the screen is locked.
- **Two-Stage Flow-Controlled MCP Server**:
  - Prevents context window bloat via `search_memory` (< 2k tokens), `get_timeline_overview`, `read_session_detail`, and `resume_context` (multi-threaded **Context Resume** across apps).

---

## Installation (macOS Apple Silicon)

### Quick Install (Recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh | sh
```

### Homebrew

```bash
brew tap tajpure/tap
brew install capy
```

### npm

```bash
npm install -g capy-cli
```

### Build from Source

```bash
cargo build --release
```

## Quick Start

```bash
# 1. Auto-discover Claude Code, Claude Desktop, Codex, Antigravity & Cursor and wire up MCP
capy init

# 2. Start background dashcam daemon (`capyd`)
capy start --request-permissions

# 3. Inspect resident RAM, permissions, and today's cleaned token stats
capy status
```

## CLI Reference

```bash
# Daemon lifecycle
capy start                      # Start background capyd daemon
capy stop                       # Flush buffered session & stop capyd cleanly
capy status [--json]            # Show daemon PID, RSS memory, permissions & cache stats

# Memory retrieval & Context Resume
capy search "pricing" --last 7d --app Slack [--json]
capy timeline [--date 2026-12-11] [--json]
capy read <session_id> [--json]
capy resume "gateway refactor" --window 10m [--json]

# Configure visual retention days & monitoring schedule (hot-reloads running `capyd`)
capy config                     # Show current retention days & monitoring schedule
capy config set --retention-days 3 --schedule on --start 09:00 --end 18:30 --weekdays-only true
capy config set --retention-days 0   # Pure-text mode (no visual snapshots saved)
capy config set --schedule off       # Disable schedule restriction (24/7 monitoring)

# Privacy & Burn-after-reading
capy burn --last 15m            # Physically wipe text + visual snapshots from the last 15m

# Opt-in meeting marker & transcript stitching (never records in background)
capy rec start "Project Review"
capy rec stop --note "[Client] Confirm contract terms before Tuesday / [Me] Update project schedule"

# Standard stdio MCP Server (invoked automatically by Claude / Codex / Antigravity / Cursor)
capy mcp

# Native macOS SwiftUI Time Shuttle (7-day HEIC visual rewind + OCR click-to-copy)
bash macos-shuttle/build_shuttle.sh
capy shuttle
```

## Configuration (`~/.config/capy/config.toml`)

Generated automatically on first run (`capy init` or `capy start`):
- `retention_days = 7` (set to `0` for pure-text mode with zero visual snapshots)
- `capture_interval_ms = 3000` (L1 adaptive backoff stretches to 9–12s on noisy windows)
- `ocr_level = "accurate"` (supports CJK + English; set `"fast"` for English-only ultra-low CPU)
- `allow_apps`, `deny_apps`, `deny_window_titles`, `deny_url_keywords`
- `[work_schedule]` (`enabled`, `weekdays_only`, `start_time = "09:00"`, `end_time = "18:00"`)

## License

Licensed under the [GNU General Public License v3.0 (GPL-3.0-only)](./LICENSE).
