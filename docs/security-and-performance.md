# Security and Performance

This document details Capy’s local encryption, privacy boundaries, AI authorization controls, and measured CPU, memory, latency, and storage overhead.

[简体中文](./security-and-performance.zh-CN.md) · [Back to README](../README.md)

---

## 1. Security and Privacy

### Local-first, no cloud backend

- Screen capture, change detection, Apple Vision OCR, full-text and CJK indexing, and Shuttle playback all run locally on your Mac with no cloud backend and no telemetry.
- **AI client access.** An assistant connected over MCP can initiate queries against saved records. The Agent Skill can trigger retrieval even when you don’t mention Capy. Clients can read search summaries and full session text and may forward results to their model providers. Run `capy audit` to review recent reads.

### Encryption at rest

- **History database:** Encrypted with SQLCipher (AES-256). The encryption key is managed by macOS Keychain rather than stored in plaintext config files.
- **Screenshots and backups:** Saved screenshots in Full mode are encrypted locally on disk. Encrypted backups are created with `0600` permissions.
- **Plaintext checks:** In hardening tests, sentinel markers did not appear in plaintext across the main database, interrupted WAL files, or encrypted backups.

### Access control and capture scope

- **Screenshot sharing is off by default.** MCP can return an image only if local sharing is enabled, the client requests `include_screenshots: true`, and the screenshot is still available locally.
- **Instant pause and cleanup:**
  - `capy privacy pause` blocks all connected AI assistants from querying your history immediately.
  - `capy stop` stops background capture while keeping saved history intact.
  - `capy clean --last 15m --dry-run` previews matching records from the last 15 minutes without deleting anything.
- **Exclusions and allowlists:** Built-in rules exclude sensitive apps, window titles, and URLs by default (17 app, 10 title, and 19 URL rules), and you can restrict capture to an explicit allowlist of apps. Rule-based filters cannot catch every sensitive string on screen; pause capture or exclude apps when handling highly confidential material.

---

## 2. Performance and Resource Overhead

### Footprint and disk usage

| Metric | Measured value | Notes |
| --- | --- | --- |
| Release archive | ~6.6 MB | Local build of `capy-v0.2.0-aarch64-apple-darwin.tar.gz`, 6,561,096 bytes |
| 50,000 encrypted text sessions | ~47.3 MiB | Main DB including full-text and short-term indexes (text only) |
| 80,000 encrypted text sessions | ~79.6 MiB | Synthetic short sessions, text only |
| Screenshot retention | 7 days (default) | Full mode only; Balanced and Lite modes do not save new screenshots |
| Media storage cap | Configurable `max_storage_gb` | Set under `[retention]` to automatically prune oldest screenshots |

### CPU, memory, and query latency

Measured on Apple M1 (8-core, 8 GiB RAM, macOS 14.6) using Release builds:

| Scenario | Result | Scope |
| --- | --- | --- |
| Idle / off-hours daemon | Avg CPU **~0.021%**, RSS P95 **~9.1 MiB** | Standalone `capyd` (single-core 100% scale); capture and OCR skipped |
| MCP query process | RSS **~10.8–11.0 MiB** per process | Sampled at the end of a 32-client concurrent run |
| Single-client search (50k sessions) | P50 **~0.6–3.2 ms** | Keyword hits, misses, high-frequency CJK terms, and context resume |
| Concurrent search (50k sessions) | **~1,950 QPS** at 8 readers (P99 **~9–11 ms**) | Mixed 8 readers + 1 writer sustained **~1,300+ QPS** (P99 **~17.4 ms**) |
| Newly visible text to first MCP hit | **~5.2 s** | Standalone daemon with default 5 s incremental checkpoint |

### Keeping background overhead low

- **Change detection:** Local grayscale diffing skips static screens so Vision OCR does not re-run unnecessarily.
- **Working hours and idle pausing:** Capture and OCR pause automatically outside configured working hours, while locked, or when idle.
- **Three capture modes:**
  - `Full` (default): Saves encrypted screenshots for Shuttle replay (7 days by default). In TextEdit, visible Accessibility text takes precedence over duplicate Vision OCR lines from the same window. Other apps use OCR.
  - `Balanced`: Uses visible Accessibility text in TextEdit when available and otherwise falls back to OCR. Saves text and indexes only, without new screenshots.
  - `Lite`: Reads only visible TextEdit text via Accessibility, without screenshots or OCR.

In Balanced mode, `capy config set --balanced-region-ocr on` enables experimental regional OCR in TextEdit. Capy samples the window in memory even when Accessibility returns text, so it can read embedded images. It falls back to whole-window OCR when needed and saves no new screenshots. This option is off by default. Use `capy config set --balanced-region-ocr off` to disable it.

### Measurement boundaries

Idle CPU and RSS figures come from off-hours paused runs and synthetic database benchmarks; they do **not** represent continuous high-frequency window switching, active Vision OCR load, or whole-system battery drain. Actual resource usage varies with screen activity, display resolution, and capture mode.
