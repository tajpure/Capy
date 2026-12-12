# capy-cli

**Capy — The dashcam for your Mac.** Loop-recorded locally, 7-day auto-wipe, ready for any AI via MCP.

This npm package ships prebuilt native macOS Apple Silicon (`arm64`) binaries for `capy` and `capyd` with zero postinstall downloads.

## Install

```bash
npm install -g capy-cli
```

## Quick Start

```bash
# Auto-discover Claude Code, Claude Desktop, Codex, Antigravity & Cursor and wire up MCP
capy init

# Start background dashcam daemon (`capyd`)
capy start --request-permissions

# Check status
capy status
```

## Documentation

See the main repository for full documentation, privacy controls, and CLI reference:
https://github.com/tajpure/Capy

## License

GPL-3.0-only
