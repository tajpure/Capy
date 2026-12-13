# Capy product guide

[Back to Capy](../README.md) · [简体中文](./product-guide.zh-CN.md)

[Install and upgrade](#install-and-upgrade) · [First run](#first-run) · [Find past work](#find-past-work) · [Privacy and access](#privacy-and-access) · [Capture settings](#capture-settings) · [Shuttle reader](#shuttle-reader) · [MCP reference](#mcp-reference) · [Backups and cleanup](#backups-and-cleanup) · [Troubleshooting](#troubleshooting)

## Install and upgrade

Capy runs on Apple Silicon Macs with macOS 14 or later. Choose the method that matches what you have.

- **Offline setup bundle.** Unzip the bundle and open `Capy/Install.command`. The default destination is `~/.local/bin`. If your shell cannot find Capy, run `~/.local/bin/capy` or add that directory to `PATH`.
- **Local release archive.** Keep the matching `.sha256` file next to the archive. From the repository root, run `sh scripts/install.sh --offline ./capy.tar.gz` with the actual filename. Put `--setup` before `--offline` to launch onboarding after installation. Set `CAPY_INSTALL_DIR` to change the destination.
- **Build from source.** Install stable Rust, Xcode Command Line Tools and the macOS 14 SDK or later. Run the following from the repository root. The final step builds the optional Shuttle app and requires Python 3.

```sh
cargo build --release --locked --bins
export PATH="$PWD/target/release:$PATH"
bash macos-shuttle/build_shuttle.sh
```

When the corresponding release is published, you can also use `brew install tajpure/tap/capy`, `npm install -g capy-cli` or the installer below. Set `CAPY_VERSION` to select a specific release for the script.

```sh
curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh | sh
```

**Before upgrading**, stop capture with the old `capy stop` command or the service manager that started it. After replacing the binaries, review the existing policy with `capy privacy` and run `capy start`. If the executable moved, grant access again and restart the affected clients.

## First run

1. Run `capy setup --preview`. New installations use Full mode. Screenshots stay on this Mac for 7 days by default. Text has no expiry by default. To save text without screenshots, run `capy mode balanced` before starting capture. Upgrades retain existing policies. To restrict capture before starting, [set an allowlist](#limit-capture).
2. Run `capy setup` and choose whether to start capture. Vision OCR needs Screen Recording permission even when images are discarded. Accessibility lets Capy read text from supported apps and helps identify windows and URLs.
3. Use Space to select assistants and Enter to confirm. Leave all unchecked for local use. Restart selected clients and open a new conversation.

In an interactive terminal, run `capy` to open Home. Choose Resume and enter an app name or task keyword. Exact app names and bundle IDs take priority. Use `@wechat` to select the app or `?wechat` to look for the topic. Use the arrow keys to navigate, Enter to select and Esc to go back. Run `capy setup` again to revisit onboarding.

## Find past work

Review a task in Claude and run a test in Terminal. Once both records are saved, ask an authorized assistant such as Codex to “Use Capy to pick up where Claude left off. Check the filename and the last failing test first.”

| Goal | Example |
| --- | --- |
| Resume the latest saved WeChat activity | `capy resume wechat` or `capy resume 微信` |
| Find tasks that mention WeChat | `capy resume --topic wechat` |
| Continue from an assistant | `capy resume --from Claude` |
| Narrow by source, topic and time | `capy resume --from "Claude Code" shipping.js --window 10m --lookback-days 14` |
| Find a project by filename alone | `capy resume shipping.js` |
| Search captured text | `capy search "shipping.js" --last 7d --app Terminal --limit 20 --json` |
| Browse a local date and read a session | `capy timeline --date 2026-12-13` then `capy read 42`. Substitute your date and session ID |

Results show whether the app, text, title, URL or context matched. The terminal highlights matching words. Use `capy read 42` with the displayed session ID to read the full record.

When resuming an app, the terminal uses saved text positions to separate a sidebar from the main pane. Each heading gets a preview from its latest readable frame. If the layout is unclear or coordinates are unavailable, the preview uses saved text with consecutive duplicate lines removed. OCR can make mistakes. Use `capy read <ID>` for the original record. JSON and MCP output are unchanged.

Resume looks back 14 days by default and checks 10 minutes on either side of a task. When resuming from an app without an explicit window, it can also retrieve up to 30 minutes of earlier work on the same project.

**Search** on the home menu searches all saved history and shows up to 100 results. The `capy search` command defaults to 20 results from the past 7 days. Use `--last all` for all history. `--app` takes an app name or bundle ID.

When resuming from an app, conflicting results for the same file after the request can belong to different projects. If the project cannot be determined, Capy withholds competing excerpts and lists session IDs for review with `capy read <ID>`. CLI JSON includes `conflicts`. MCP returns `structuredContent.status = "ambiguous"`, `requires_confirmation = true` and a null `recommended_session`. Verify the project before relying on a test result.

Capy can only retrieve saved evidence. Browser assistants depend on recognizable URLs and terminal assistants on recognizable window titles. Try a filename when the source is unclear. OCR and cross-window matches can be wrong. Check the source text, current files and test results before acting.

## Privacy and access

Run `capy` and select **Agent access** on Home. Press Space to toggle access, Enter to save or Esc to cancel.

After setup, open **Privacy** and press P to pause AI queries, R to resume or I to review saved data and recording rules. Pausing queries leaves screen capture and saved history unchanged.

Capy encrypts the history database with SQLCipher and keeps the key in macOS Keychain by default. Saved screenshots are encrypted locally. **Connected clients may forward retrieved content to their model providers.** Pausing access, revoking a client or deleting history cannot recall previously shared material.

**MCP is served by `capyd`.** Starting `capyd` (for example via `capy start`) obtains local database and Keychain access once, and AI clients running `capyd mcp` reuse the same binary identity without a separate unlock step. After upgrading or rebuilding Capy, restart `capyd` and connected clients to retire old MCP processes. Client-side tool approval settings stay unchanged.

| Goal | Command and effect |
| --- | --- |
| Review policy | `capy privacy --json` reports retention, filters and MCP status. `capy privacy inventory` summarizes dates, counts and media usage without showing the text |
| Check client configuration | `capy agents --json` shows detected clients and access settings. It does not track who read a record |
| Change access | Run `capy` and select **Agent access** on Home to connect or disconnect assistants. Restart affected clients |
| Temporarily block AI queries | `capy privacy pause` blocks subsequent MCP queries from this version using the same data directory. Capture continues. Run `capy privacy resume` to reopen access |
| Stop collecting new data | `capy stop` saves the current segment and stops the daemon. Existing history remains searchable. Restart with `capy start`. If Capy is already running, the command shows its PID and exits successfully. |

### Supported MCP clients

Agent access lists configured clients first, followed by detected clients. Use ↑/↓ or Page Up/Down to browse. Press **a** to toggle detected clients together. You can still select an undetected client with Space. Check the macOS user configuration path in `capy agents` before saving, especially if you use a custom profile. Detection checks local files and app bundles. It does not test a live connection.

| Client group | Built-in configurations |
| --- | --- |
| Editors and extensions | Cursor, Windsurf, Antigravity, VS Code, VS Code Insiders, Cline and Roo Code in VS Code, Continue IDE, Zed, JetBrains AI, JetBrains Junie, Amazon Q, Augment Code, Kiro IDE & CLI, Kilo Code |
| CLI and desktop | Claude Code, Claude Desktop, Codex, Gemini CLI, GitHub Copilot CLI, OpenCode, Factory Droid, Cline CLI, Mistral Vibe, Warp, LM Studio, OpenClaw, Hermes Agent, Goose |
| Additional tools | Qwen Code, Kimi Code CLI, Qoder, CodeBuddy IDE, iFlow CLI, TRAE, TRAE CN, TRAE SOLO, TRAE SOLO CN |

For [VS Code’s Copilot harness](https://code.visualstudio.com/docs/agents/reference/mcp-configuration), select **GitHub Copilot CLI** to use the shared Copilot user configuration. The **VS Code** and **VS Code Insiders** entries target each editor’s own profile `mcp.json`. [Kiro IDE and CLI](https://kiro.dev/docs/mcp/configuration/) share one setting.

**Other clients** can use `capy agents --snippet` to print a local stdio configuration without writing files. Merge the `capy` entry into the client’s `mcpServers` object, or enter its command and arguments in the client’s MCP settings. To disconnect a manually configured client, remove the entry there. Clients that accept only remote URLs cannot launch this local server. Restart the client and check for `resume_context` in its tool list.

### Limit capture

An empty allowlist admits any app that passes the exclusions. With a nonempty list, apps must also match an allowed entry. Filters can miss sensitive material. Use `capy stop` before working with confidential information.

| Scope | Commands |
| --- | --- |
| Allow specific apps | `capy config allow list`, `capy config allow add Cursor Terminal`, `capy config allow remove Terminal`. `capy config allow clear` widens capture by clearing the list |
| Exclude apps, titles or URLs | `capy config deny list`, `capy config deny add --kind title '*Confidential*'`, `capy config deny remove --kind title '*Confidential*'` |
| Manage exclusions | `capy config deny clear` clears exclusions. `capy config deny reset` restores built-in defaults. Both affect every category unless you specify `--kind` |

`--kind` accepts `app` (default for add and remove), `title` or `url`. App names, bundle IDs and titles support `*` and `?`. URLs match keywords. With `capy config set`, the options `--allow-apps-json`, `--deny-apps-json`, `--deny-titles-json` and `--deny-urls-json` **replace** the corresponding lists with JSON string arrays.

## Capture settings

Run `capy mode` or choose **Capture Mode** in `capy config`. Use ↑/↓ to choose, Enter to apply or Esc to cancel. Run `capy mode --json` to inspect the current policy without making changes. Switching to Full keeps a positive screenshot retention period or sets it to 7 days if it was zero. MCP sharing stays unchanged.

Run `capy config show --json` to inspect all settings or `capy config edit` to open `$VISUAL` or `$EDITOR`. The running daemon can reload validated changes. The top-level `capture_mode` field in `config.toml` selects `"full"` (the default for new installations), `"balanced"` or `"lite"`. Older files without this field continue to use `"legacy"`.

| Mode | What gets captured | Command |
| --- | --- | --- |
| Lite | Visible text from focused TextEdit via Accessibility only. Skips other apps and never falls back to screenshots | `capy mode lite` |
| Balanced | Tries TextEdit text first, with Vision OCR available for permitted windows. Saves no new screenshots | `capy mode balanced` |
| Full | Saves images for Shuttle replay. Requires positive effective image retention | `capy mode full` |
| Legacy | Uses the original OCR path. Image storage follows retention settings | `capy config set --mode legacy` |

Switching to Balanced or Lite leaves the existing image expiry policy intact. **Shorter retention can remove existing media.** Outside Full mode, check for and remove a positive `image_days` override before setting `--retention-days 0`.

### App-specific OCR rules

Capy reuses Vision text and coordinates after capture checks. The rules apply to new OCR frames, including Balanced mode when OCR is used. Lite never takes a screenshot. A change in the detected anchor starts a separate session even if the window title stays the same.

| Profile | Examples | Evidence |
| --- | --- | --- |
| `assistant` | Codex, Claude, ChatGPT | Explicit labels such as `Project: capy` near the top of the main pane |
| `editor` | Cursor, VS Code | Workspace labels and headers such as `main.rs — capy — Cursor`. Existing Git and window project metadata take priority |
| `terminal` | Terminal, iTerm2, Ghostty, Warp | The last folder in a lower-left prompt, a scrolled test invocation, a pytest `rootdir:` line or a Vitest banner. No filesystem lookup of OCR text |
| `browser` | Safari, Chrome, Arc | The actual URL for GitHub owner and repository. Header project labels only on the HTTPS ChatGPT and Claude sites |
| `chat` | WeChat, DingTalk, Feishu, Slack | When the window title is empty or just the app name, use a separate pane header for a group or channel such as `#release`. This cannot establish project identity or relax chat filtering |

Accurate OCR uses a light grayscale copy of high-contrast dark windows. Saved screenshots are unchanged. When resuming from an app, matching OCR project labels allow Capy to interpret a bullet before a file extension in terminal test results as a period. The excerpt uses the filename from the request. Check the original with `capy read <id>`.

Use `capy config edit` to override a profile by exact application name or bundle ID. Bundle ID overrides take priority.

```toml
[anchors.ocr_profiles]
"com.apple.Terminal" = "terminal"
"My Code Editor" = "editor"
"Slack" = "off"
```

`off` disables only the extra app parser. Exclude the app to prevent capture. 

#### WeChat and DingTalk panes

Edit the existing tables in `~/.config/capy/config.toml` or add them if missing. Omitted fields inherit the app defaults. Inspect the effective rules with `capy config show --json`.

```toml
[anchors.wechat]
enabled = true
apps = ["com.tencent.xinWeChat", "微信", "WeChat"]
sidebar_labels = ["搜索", "Search"]
header_x = [0.18, 0.58]
header_max_y = 0.12
body_right = 1.0
ignore_lines = []

[anchors.dingtalk]
enabled = true
apps = ["com.alibaba.DingTalkMac", "com.alibaba.DingTalk", "com.laiwang.DingTalk", "钉钉", "DingTalk"]
sidebar_labels = ["搜索", "Search", "消息", "Messages"]
header_x = [0.18, 0.58]
header_max_y = 0.12
body_right = 1.0
ignore_lines = ["已读", "未读", "全部已读"]
```

- `apps` matches an exact bundle ID or app name, ignoring ASCII case. The bundle ID takes priority. An explicit `off` in `[anchors.ocr_profiles]` disables pane parsing.
- Coordinates are fractions of the window from the upper left. `header_x` bounds the left edge of the title. `header_max_y` limits how far down the title and sidebar control can start. The divider follows the title. If a right panel occupies 20% of the window, set `body_right` to `0.8`. Restore `1.0` when closing the panel to avoid losing right-aligned replies.
- `sidebar_labels` matches control prefixes. `ignore_lines` matches whole lines. Set it to `[]` to keep standalone read receipts.
- With a confirmed sidebar, title and body, new sessions index the active title and body. A changing member count does not split the room. Ambiguous layouts retain normal OCR. Saved frames and screenshots may still contain sidebars. Use privacy exclusions to block capture.
- Existing indexes stay intact. MCP `view=session` can also filter older sessions with up to 12 complete OCR frames and at most 512 KiB of OCR text. Use `view=raw` for stored text or `view=frame` for retained whole-window OCR.

#### Other app hints

Inspect `context_anchor` with `capy resume --from Claude --json`. An `ocr-project:capy` hint can rule out conflicting candidates. Matching names alone cannot establish a project. Subdirectories, identical folder names, branches and OCR errors can still affect results. If labels are missing or disagree, Capy keeps the original app or URL context.

### Tune sampling and hours

Append these options to `capy config set` as needed. Capture may skip a locked screen, times outside the schedule, obscured windows or windows it cannot verify.

Capy ignores the system pointer. When a verified menu bar or Dock covers a window edge, screenshots keep only the visible rectangle. Capy skips the sample if the remaining area still spans displays, another window obscures it, or the crop cannot be verified. Lite mode never crops Accessibility text.

Capy makes one early retry after a desktop transition, a large fullscreen change or an empty OCR result. Changing text follows the configured sampling interval. Sustained fullscreen motion slows sampling. If the menu says “No text recognized”, Capy checks an unchanged blank image again after about 30 seconds. Content that appears only between samples can still be missed.

| Example options | Effect |
| --- | --- |
| `--schedule on --start 09:00 --end 18:30 --weekdays-only true` | Limit capture to weekday hours. Overnight schedules work too. `--schedule off` removes the time restriction |
| `--capture-interval-ms 3000 --idle-threshold-secs 180` | Periodic samples are at least 2000 ms apart. At the idle threshold, Capy saves the pending segment and pauses OCR |
| `--ocr-level accurate` | Use accurate for Chinese, Japanese or Korean. Try fast for English only |
| `--min-frame-diff-ratio 0.025 --fullscreen-video-diff-ratio 0.60` | Skip small changes and high-motion fullscreen video. Both thresholds range from 0 to 1 |
| `--event-capture on --checkpoint-secs 5` | Combine nearby app and Accessibility events while keeping periodic sampling. Commit pending text every 1–300 seconds, or use 0 for legacy buffering |
| `--capture-diagnostics on` | Read local aggregate timings in `capture_metrics` via `capy status --json`. Event capture and diagnostics are off by default |

### Files and retention

Settings default to `~/.config/capy/config.toml` and data to `~/.local/share/capy`, including `capy.db`. Global options `--config` and `--data-dir` override `CAPY_CONFIG_PATH` and `CAPY_DATA_DIR`. Use matching paths for the CLI, daemon and MCP server.

- `retention_days` sets media retention. Under `[retention]`, omitted `image_days` inherits that value. Zero disables screenshot retention. `text_days = 0` keeps text indefinitely.
- Under `[retention]`, `max_storage_gb` limits media only and `log_days` controls rotated log cleanup. Zero disables the corresponding limit.
- `[work_schedule]` accepts `enabled`, `start_time`, `end_time` and `weekdays_only`. Use `synonym_groups` under `[search]` for equivalent search terms. Under `[anchors]`, `ide_apps`, `meeting_apps` and `im_apps` group apps by type.
- Files in `locales/*.toml` beside the configuration can extend `deny_apps`, `deny_window_titles`, `deny_url_keywords`, app groups and synonyms. See the [example locale](../assets/locales/zh-CN.toml).

## Capture menu bar

Start `capyd` and click the capybara in the menu bar. The top row shows the service status. Expand it to see capture activity, the reason for sleep and the last reported save. The service stays running while capture sleeps during inactivity, privacy filtering or a wait for an eligible window.

The capybara peeks over its paws during startup and balances an orange on its head while recording. A solid face with closed eyes means capture is sleeping. An outline means capture is off. An exclamation mark signals a problem. Expand the top row for details.

When you start capture with `capy start` or start or restart it from the menu, Capy requests missing Screen Recording access once. Lite mode skips this request. If access stays unavailable, the menu bar shows one reminder. Choose **Open Screen Recording Settings** and allow the app macOS identifies. Capy retries automatically. If macOS asks you to reopen an app, follow its instructions and restart capture.

- **Stop Capture** keeps the icon available. Choose **Start Capture** to resume.
- **Restart Capture** stops and starts capture. This option is disabled while the service is stopped.
- **Quit** stops capture and closes the menu. Run `capy start` to reopen it.

The menu runs independently of Shuttle. Set `CAPY_NO_MENU_BAR=1` to skip automatic launch on headless machines.

## Shuttle reader

Run `capy shuttle`. The window opens unpinned. Click the pin in the top right to keep it above other windows. Filter by date, app or keyword. The inspector offers two reading ranges.

| Range | When to use it |
| --- | --- |
| **Current screen** | Inspect one screen after dragging the timeline or stepping through frames. Saved OCR coordinates help reconstruct lines, paragraphs and columns |
| **Full session** | Read the whole session after a search or a jump from the records list. This is also the fallback when screen text is unavailable |

Click the list button to browse records below the text. Choose **··· → View original session text** to check the stored text, which may already have been deduplicated. Click **Return to reading** to restore formatting.

Formatted views highlight search matches. Right-click to copy a block or use the toolbar to copy the displayed text. In Full session, the sparkle button copies the original session with its source, even when viewing the original text. Formatting leaves history unchanged. Verify columns, indentation and numbers against the original text or image.

Use Left and Right to step through frames, Shift with an arrow to change sessions, and Space to play or pause. Speeds are 0.5×, 1×, 2× and 4×. Use ⌘R to refresh, ⌘+, ⌘− and ⌘0 to zoom or reset, Esc to reset zoom or close the window, and ⌘Q to quit the reader.

[Compare OCR reading views](./shuttle-ocr-reading.png)

## MCP reference

Use `capy grant` for supported clients. For manual integration, set the executable to the absolute path of `capy` and the argument list to `["mcp"]`. `capy mcp` uses standard input and output. Queries read saved records only. The current segment may still be pending.

| Tool | Arguments and behavior |
| --- | --- |
| `resume_context` | Supply at least one of `source_app` or `topic`. Optional `lookback_days` and `window_minutes` have the same defaults as CLI resume |
| `search_memory` | Requires `query` and supports short Chinese terms. Optional `app_name`, `time_range` and `limit`. Defaults to 10 snippets from the past 7 days, 30 maximum |
| `get_timeline_overview` | `date` defaults to today in local time. Pass `view: "timeline"` for individual sessions instead of a grouped summary |
| `read_session_detail` | Requires `session_id`. Omitting `view` preserves the original text report for existing clients. See the available views below |

For example, take a session ID from search and pass these arguments to `read_session_detail`, replacing `42` with that ID.

```json
{"session_id": 42, "view": "session"}
```

| `view` | Result |
| --- | --- |
| `session` | Readable `blocks` with `text` and a `style` of `heading`, `prose`, `list` or `code` |
| `raw` | The stored session `text` exactly as saved |
| `timeline` | Ordered `frames` with IDs, times and `has_ocr_boxes`. No body text or images |
| `frame` | OCR blocks for an optional `frame_id`. Defaults to the latest frame with saved OCR. May include UI text omitted from the session. Use `session` if frame OCR is missing |

For explicit views, read `structuredContent`. Clients without structured output support can parse the same JSON from `content[0].text`. Consume only one copy. To inspect a specific frame, select an entry with `has_ocr_boxes` set to true in `timeline` and pass its `frame_id` to the `frame` view.

**Image sharing is off by default.** Detail responses can attach saved images only if the local setting allows it and the request includes `include_screenshots: true`. The `frame` view can attach only its selected image. The `timeline` view never attaches images.

```sh
capy config set --mcp-screenshots on --mcp-max-screenshots 3 --mcp-screenshot-max-dim 1280 --mcp-screenshot-quality 75
```

The limit is 0–10 images. Set the maximum edge to 0 for original size. JPEG quality ranges from 10 to 100. Disable sharing with `capy config set --mcp-screenshots off`.

## Backups and cleanup

### Back up and restore

```sh
capy backup --output ./history.capybak
capy backup --verify ./history.capybak
capy import ./history.capybak --dry-run
```

Full archives include sessions, media, topics and settings. They exclude the database key. Encryption is the default and can also be selected with `--encrypt`. Enter the password when prompted or supply it via `CAPY_BACKUP_PASSWORD`. Keep the password safe. `--plaintext` creates an unencrypted archive that can contain decrypted screenshots.

After previewing, run `capy restore ./history.capybak --merge` to restore. `capy restore` is an alias for `capy import`. The default merge skips duplicates. Use `--allow-duplicates` to keep them or `--skip-images` to omit pictures. On full backups, `--restore-config` **overwrites current settings**, including privacy rules.

To schedule encrypted backups, set an absolute `directory` and `interval_hours` under `[backup]`. Zero disables scheduling. Provide `CAPY_BACKUP_PASSWORD` in the daemon’s environment.

### Export and delete

- `capy export --format json --output ./history.json` exports text. JSON, JSONL and their export directories support re-import. Use `markdown` for reading. `--with-images` also exports decrypted screenshots, so protect the output directory.
- Filter exports by `--date`, `--since`, `--until` (exclusive), `--last`, `--app` or `--query`.
- **Preview before deleting.** Start with `capy clean --older-than 30d --dry-run`. Other selectors include `--before`, `--date`, `--last`, `--app`, `--query` and `--id 12,15`. Use `--media-only` to keep the text. `--all` targets all history. Remove `--dry-run` only after checking the scope. Noninteractive deletion requires `--yes`.
- **`capy burn --last 15m` deletes without confirmation.** It selects sessions by end time and deletes the matching sessions and media. Deletion leaves existing backups intact and does not guarantee physical erasure.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| No new records | Check permissions and capture state with `capy status`. Use `capy start --request-permissions` to request Screen Recording. Review the schedule, filters and mode. For foreground output, stop the daemon first and run `capy start --foreground` |
| An assistant finds nothing | Check saved records with `capy search`, then review `capy privacy`, `capy agents` and the client executable path. Switching windows or stopping capture can flush pending text |
| Text without pictures | Check capture mode and effective image retention. Enabling screenshots only affects future captures |
| High resource use | Check `capy status --json`, enable capture diagnostics, then narrow the app list or schedule, or increase the sampling interval |

Engineering notes in Chinese include [capture tests and rollback](./capture-results.zh-CN.md), [handoff quality](./handoff-quality.zh-CN.md) and [stress tests](./stress-after-2026-12-13.zh-CN.md).
