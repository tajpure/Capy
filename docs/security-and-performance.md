# Security and Performance

This document details Capy’s local encryption, privacy boundaries, AI authorization controls, and measured CPU, memory, latency, and storage overhead.

[简体中文](./security-and-performance.zh-CN.md) · [Back to README](../README.md) · [Product guide](./product-guide.md)

---

## 1. Security and Privacy

### Local-first, no cloud backend

- Screen capture, change detection, Apple Vision OCR, full-text and CJK indexing, and Shuttle playback all run locally on your Mac with no cloud backend and no telemetry.
- **External boundary:** Data leaves Capy only when you explicitly authorize an AI client in **Agent access** and ask it to query Capy over MCP. Connected clients may forward retrieved snippets to their model providers.

### Encryption at rest

- **History database:** Encrypted with SQLCipher (AES-256). The encryption key is managed by macOS Keychain rather than stored in plaintext config files.
- **Screenshots and backups:** Saved screenshots in Full mode are encrypted locally on disk. Encrypted backups are created with `0600` permissions.
- **Plaintext checks:** In hardening tests, sentinel markers did not appear in plaintext across the main database, interrupted WAL files, or encrypted backups (see [qa-hardening-2026-12-13.zh-CN.md](./qa-hardening-2026-12-13.zh-CN.md)).

### Access control and capture scope

- **Screenshots not shared by default:** MCP screenshot sharing is off by default (`include_screenshots = false`), so AI assistants receive text context only unless you opt in.
- **Instant pause and cleanup:**
  - `capy privacy pause` blocks all connected AI assistants from querying your history immediately.
  - `capy stop` stops background capture while keeping saved history intact.
  - `capy clean --last 15m --dry-run` previews and deletes recent records by time range.
- **Exclusions and allowlists:** Built-in rules exclude sensitive apps, window titles, and URLs by default (17 app, 10 title, and 19 URL rules), and you can restrict capture to an explicit allowlist of apps. Rule-based filters cannot catch every sensitive string on screen; pause capture or exclude apps when handling highly confidential material.

---

## 2. Performance and Resource Overhead

### Footprint and disk usage

| Metric | Measured value | Notes |
| --- | --- | --- |
| Release archive | ~4.3 MB | `Capy-macOS-arm64.tar.gz` (`capy`, `capyd`, and `CapyShuttle.app`) |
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
  - `Full` (default): Vision OCR + encrypted screenshots (7-day default retention) for Shuttle visual playback.
  - `Balanced`: Text and indexes only, no new screenshots saved.
  - `Lite`: Accessibility-only text pilot mode without screenshot/OCR fallback.

### Measurement boundaries and full reports

Idle CPU and RSS figures come from off-hours paused runs and synthetic database benchmarks; they do **not** represent continuous high-frequency window switching, active Vision OCR load, or whole-system battery drain. Actual resource usage varies with screen activity, display resolution, and capture mode.

Full benchmark reports (in Chinese):
- [Capture optimization results](./capture-results.zh-CN.md)
- [Search and concurrency stress report](./stress-after-2026-12-13.zh-CN.md)
- [Security and hardening report](./qa-hardening-2026-12-13.zh-CN.md)
