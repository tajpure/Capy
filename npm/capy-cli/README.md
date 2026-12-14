# capy-cli

**Sync the context you see to your AI.**

Capy connects the chats, web pages and terminal output you’ve seen across your Mac, syncing your real working context to any AI agent on demand. Search original text or replay saved screenshots in Shuttle.

This package includes native builds of `capy`, `capyd` and Capy Shuttle for Apple Silicon Macs running macOS 14 or later.

```sh
npm install -g capy-cli
capy setup
```

Run `capy mode` to choose Full, Balanced or Lite. Run `capy mode balanced` before setup for text without screenshots.

Review retention, decide whether to start capture and choose which assistants can query your history through MCP. Run `capy setup --preview` to inspect settings without making changes.

New installations use Full mode and retain local screenshots for 7 days. MCP image sharing is off by default. The history database is encrypted locally. Connected clients may forward retrieved content to their model providers.

[README](https://github.com/tajpure/Capy/blob/main/README.md) · [简体中文](https://github.com/tajpure/Capy/blob/main/README.zh-CN.md) · [Security & performance](https://github.com/tajpure/Capy/blob/main/docs/security-and-performance.md) · [GPL-3.0-only](https://github.com/tajpure/Capy/blob/main/LICENSE)
