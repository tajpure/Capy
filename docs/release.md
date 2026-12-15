# Capy Release & Distribution Guide (Install Script + Homebrew)

This guide covers how Capy builds, verifies, and publishes releases for both the **shell install script** (`scripts/install.sh` + `capy upgrade`) and **Homebrew** (`brew install tajpure/tap/capy`).

---

## 1. Distribution Channels

| Channel | User Install Command | Upgrade Command | Source of Truth |
| --- | --- | --- | --- |
| **Homebrew Tap** | `brew install tajpure/tap/capy` | `brew upgrade capy` | `tajpure/homebrew-tap` (`Formula/capy.rb`) |
| **Install Script** | `curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh \| sh` | `capy upgrade` (or re-run `install.sh`) | GitHub Releases (`capy-vX.Y.Z-aarch64-apple-darwin.tar.gz` + `.sha256`) |
| **Pinned Script** | `curl -fsSL https://github.com/tajpure/Capy/releases/download/vX.Y.Z/install.sh \| sh -s -- --version vX.Y.Z` | `capy upgrade` | Exact GitHub Release assets |
| **Offline Bundle** | Unzip `capy-vX.Y.Z-aarch64-apple-darwin-setup.zip` → open `Install.command` | `capy upgrade` | GitHub Release `.zip` |

---

## 2. One-Time GitHub Repository Setup (for Homebrew Tap Sync)

1. Create the public tap repository: `https://github.com/tajpure/homebrew-tap` (with an initial `main` branch).
2. Create a Fine-Grained Personal Access Token (PAT) with **Contents: Read and write** scoped only to `tajpure/homebrew-tap`.
3. Add it to `tajpure/Capy` → **Settings → Secrets and variables → Actions** as `HOMEBREW_TAP_TOKEN`.
4. (Optional) Add `NPM_TOKEN` if publishing `npm/capy-cli` to npm.

> If `HOMEBREW_TAP_TOKEN` is not configured, `.github/workflows/release.yml` still publishes `capy.rb` directly to the GitHub Release assets so you can copy it into `tajpure/homebrew-tap/Formula/capy.rb` manually.

---

## 3. Cutting a Release (Maintainer Workflow)

From a clean `main` branch:

```sh
# 1. Bump Cargo.toml, Cargo.lock, contrib/Formula/capy.rb, npm/capy-cli/package.json,
#    validate scripts & Ruby formula syntax, commit, and create annotated tag v0.3.0:
./scripts/release.sh 0.3.0

# 2. Push branch + tag to trigger GitHub Actions (.github/workflows/release.yml):
git push origin main && git push origin v0.3.0

# Or do both in one step:
./scripts/release.sh 0.3.0 --push
```

### What `.github/workflows/release.yml` Does Automatically

1. Verifies the pushed tag `vX.Y.Z` matches `Cargo.toml`.
2. Runs the full `cargo test` suite on `macos-15` (Apple Silicon).
3. Runs `scripts/package-release.sh`:
   - Builds `capy`, `capyd`, `Capy.app`, `CapydMenu.app`, and `CapyShuttle.app` (`--release --locked`).
   - Packages `capy-vX.Y.Z-aarch64-apple-darwin.tar.gz` (including `skills/capy/SKILL.md`), `.sha256`, `checksums.txt`, offline `-setup.zip`, pinned `install.sh`, and rendered `capy.rb`.
   - Validates `dist/capy.rb` with `ruby -c` and verifies no `REPLACE_WITH_RELEASE_SHA256` placeholder remains.
   - Runs a real offline smoke test: `sh dist/install.sh --offline <archive> --dir <tmp>` and verifies `capy --version`.
4. Publishes all assets to the GitHub Release `vX.Y.Z`.
5. Clones `tajpure/homebrew-tap`, updates `Formula/capy.rb`, and pushes to its default branch.

---

## 4. Install Script Behavior (`scripts/install.sh`)

- Supports `--setup`, `--version <vX.Y.Z>`, `--dir <DIR>`, `--offline <ARCHIVE>`, and `--help`.
- Detects existing Homebrew installations (`brew list --formula capy`) and warns to avoid dual-install PATH conflicts.
- Gracefully stops a running `capyd` before atomically replacing `capy`, `capyd`, and `.app` bundles.
- Clears macOS `com.apple.quarantine` attributes on installed binaries and `.app` bundles.
- Automatically restarts `capyd` if it was running before the upgrade.
