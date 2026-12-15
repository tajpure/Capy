#!/usr/bin/env sh
set -eu

REPO="tajpure/Capy"
TARGET="aarch64-apple-darwin"
INSTALL_DIR="${CAPY_INSTALL_DIR:-$HOME/.local/bin}"
REQUESTED_VERSION="${CAPY_VERSION:-}"

say() {
  printf '%s\n' "$*"
}

warn() {
  printf 'Warning: %s\n' "$*" >&2
}

err() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
Usage: install.sh [OPTIONS]

Install or upgrade Capy (macOS Apple Silicon, macOS 14+).

Options:
  --setup              Run `capy setup` automatically after install
  --version <VERSION>  Install a specific release tag (e.g. v0.2.1 or 0.2.1)
  --dir <DIR>          Install directory (default: $HOME/.local/bin)
  --offline <ARCHIVE>  Install from a local .tar.gz archive (requires <ARCHIVE>.sha256)
  -h, --help           Show this help message

Environment variables:
  CAPY_INSTALL_DIR     Override default install directory
  CAPY_VERSION         Override release version (same as --version)
EOF
}

check_platform() {
  os="$(uname -s)"
  arch="$(uname -m)"

  if [ "$os" != "Darwin" ]; then
    err "Capy currently supports macOS only (detected: $os)."
  fi

  if [ "$arch" != "arm64" ]; then
    err "Capy prebuilt binaries currently support Apple Silicon (arm64) only (detected: $arch)."
  fi

  if command -v sw_vers >/dev/null 2>&1; then
    macos_ver="$(sw_vers -productVersion)"
    macos_major="$(printf '%s' "$macos_ver" | awk -F '.' '{print $1}')"
    if [ -n "$macos_major" ] && [ "$macos_major" -lt 14 ] 2>/dev/null; then
      err "Capy requires macOS 14.0 (Sonoma) or newer (detected: macOS ${macos_ver})."
    fi
  fi
}

check_homebrew_conflict() {
  if command -v brew >/dev/null 2>&1 && brew list --formula capy >/dev/null 2>&1; then
    brew_prefix="$(brew --prefix 2>/dev/null || true)"
    if [ -n "$brew_prefix" ] && [ "$INSTALL_DIR" != "${brew_prefix}/bin" ]; then
      warn "Capy is already installed via Homebrew (${brew_prefix}/bin/capy)."
      warn "To avoid PATH conflicts, consider upgrading via: brew upgrade capy"
    fi
  fi
}

resolve_version() {
  if [ -n "$REQUESTED_VERSION" ]; then
    case "$REQUESTED_VERSION" in
      v*) printf '%s\n' "$REQUESTED_VERSION" ;;
      *)  printf 'v%s\n' "$REQUESTED_VERSION" ;;
    esac
    return
  fi

  # Follow /releases/latest redirect to avoid GitHub API rate limits
  latest_url="$(curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest")"
  tag="$(printf '%s' "$latest_url" | sed -n 's#.*/releases/tag/\([^/?]*\).*#\1#p')"
  if [ -z "$tag" ]; then
    err "Failed to determine latest Capy release from GitHub (${latest_url})."
  fi
  printf '%s\n' "$tag"
}

stop_running_daemon() {
  pid_file="${XDG_DATA_HOME:-$HOME/.local/share}/capy/capyd.pid"
  if [ -f "$pid_file" ] && [ -x "${INSTALL_DIR}/capy" ]; then
    pid="$(head -n 1 "$pid_file" 2>/dev/null || true)"
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
      say "Stopping running capyd (PID ${pid}) before replacing binaries..."
      "${INSTALL_DIR}/capy" stop >/dev/null 2>&1 || true
      return 0
    fi
  fi
  return 1
}

atomic_install_bin() {
  src="$1"
  dst="$2"
  tmp_dst="${dst}.install.$$"
  cp "$src" "$tmp_dst"
  chmod 755 "$tmp_dst"
  mv -f "$tmp_dst" "$dst"
}

clear_quarantine() {
  target="$1"
  if command -v xattr >/dev/null 2>&1; then
    xattr -dr com.apple.quarantine "$target" >/dev/null 2>&1 || true
  fi
}

main() {
  setup=no
  offline_archive=""

  while [ "$#" -gt 0 ]; do
    case "$1" in
      --setup)
        setup=yes
        shift
        ;;
      --version)
        [ "$#" -ge 2 ] || err "--version requires an argument"
        REQUESTED_VERSION="$2"
        shift 2
        ;;
      --dir)
        [ "$#" -ge 2 ] || err "--dir requires an argument"
        INSTALL_DIR="$2"
        shift 2
        ;;
      --offline)
        [ "$#" -ge 2 ] || err "--offline requires an archive path"
        offline_archive="$2"
        shift 2
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        err "Unknown option: $1 (run with --help for usage)"
        ;;
    esac
  done

  check_platform
  check_homebrew_conflict

  command -v tar >/dev/null 2>&1 || err "tar is required."
  command -v shasum >/dev/null 2>&1 || err "shasum is required."

  tmp_dir="$(mktemp -d)"
  trap 'rm -rf "$tmp_dir"' EXIT INT TERM

  if [ -n "$offline_archive" ]; then
    [ -f "$offline_archive" ] || err "Offline archive not found: ${offline_archive}"
    [ -f "${offline_archive}.sha256" ] || err "Checksum file not found: ${offline_archive}.sha256"
    archive="capy.tar.gz"
    cp "$offline_archive" "$tmp_dir/$archive"
    cp "${offline_archive}.sha256" "$tmp_dir/${archive}.sha256"
  else
    command -v curl >/dev/null 2>&1 || err "curl is required."
    tag="$(resolve_version)"
    archive="capy-${tag}-${TARGET}.tar.gz"
    base_url="https://github.com/${REPO}/releases/download/${tag}"
    say "Installing Capy ${tag} (${TARGET})..."
    curl -fsSL "${base_url}/${archive}" -o "${tmp_dir}/${archive}"
    curl -fsSL "${base_url}/${archive}.sha256" -o "${tmp_dir}/${archive}.sha256"
  fi

  expected_sha="$(awk '{print $1}' "${tmp_dir}/${archive}.sha256")"
  actual_sha="$(shasum -a 256 "${tmp_dir}/${archive}" | awk '{print $1}')"
  if [ "$expected_sha" != "$actual_sha" ]; then
    err "SHA256 checksum mismatch! expected=${expected_sha}, actual=${actual_sha}"
  fi

  tar -xzf "${tmp_dir}/${archive}" -C "${tmp_dir}"
  mkdir -p "$INSTALL_DIR"

  was_running=no
  if stop_running_daemon; then
    was_running=yes
  fi
  # Quit stale menu bar helper so it reloads with fresh binaries & CAPY_BIN on restart
  pkill -x CapydMenu >/dev/null 2>&1 || true

  atomic_install_bin "${tmp_dir}/capy" "${INSTALL_DIR}/capy"
  atomic_install_bin "${tmp_dir}/capyd" "${INSTALL_DIR}/capyd"
  clear_quarantine "${INSTALL_DIR}/capy"
  clear_quarantine "${INSTALL_DIR}/capyd"

  for app in Capy.app CapydMenu.app CapyShuttle.app; do
    if [ -d "${tmp_dir}/${app}" ]; then
      stage_app="${INSTALL_DIR}/.${app}.install.$$"
      rm -rf "$stage_app"
      cp -R "${tmp_dir}/${app}" "$stage_app"
      clear_quarantine "$stage_app"
      rm -rf "${INSTALL_DIR}/${app}"
      mv "$stage_app" "${INSTALL_DIR}/${app}"
    fi
  done

  if [ "${CAPY_SKIP_LSREGISTER:-0}" != "1" ]; then
    lsregister="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    if [ -x "$lsregister" ]; then
      for app in Capy.app CapydMenu.app CapyShuttle.app; do
        if [ -d "${INSTALL_DIR}/${app}" ]; then
          "$lsregister" -f "${INSTALL_DIR}/${app}" >/dev/null 2>&1 || true
        fi
      done
    fi
  fi

  installed_ver="$("${INSTALL_DIR}/capy" --version 2>/dev/null || printf 'capy')"
  say "✅ Installed ${installed_ver} to ${INSTALL_DIR}"

  if [ "$was_running" = yes ]; then
    say "Restarting capyd..."
    if ! "${INSTALL_DIR}/capy" start >/dev/null 2>&1; then
      warn "Could not auto-restart capyd. Run: ${INSTALL_DIR}/capy start --request-permissions"
    fi
  fi

  case ":$PATH:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
      say ""
      say "⚠️  ${INSTALL_DIR} is not in your PATH. Add it to ~/.zshrc:"
      say "   export PATH=\"${INSTALL_DIR}:\$PATH\""
      ;;
  esac

  say ""
  if [ "$setup" = yes ]; then
    if [ -t 0 ]; then
      "${INSTALL_DIR}/capy" setup
    elif [ -t 1 ] && ( : </dev/tty ) 2>/dev/null; then
      "${INSTALL_DIR}/capy" setup </dev/tty
    else
      "${INSTALL_DIR}/capy" setup --preview
    fi
  else
    say "Get started:      \"${INSTALL_DIR}/capy\" setup"
    say "Upgrade later:    \"${INSTALL_DIR}/capy\" update"
    say "Clean uninstall:  \"${INSTALL_DIR}/capy\" uninstall"
  fi
}

main "$@"
