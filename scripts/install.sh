#!/usr/bin/env sh
set -eu

REPO="tajpure/Capy"
TARGET="aarch64-apple-darwin"
INSTALL_DIR="${CAPY_INSTALL_DIR:-$HOME/.local/bin}"

say() {
  printf '%s\n' "$*"
}

err() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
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

resolve_version() {
  if [ -n "${CAPY_VERSION:-}" ]; then
    case "$CAPY_VERSION" in
      v*) printf '%s\n' "$CAPY_VERSION" ;;
      *)  printf 'v%s\n' "$CAPY_VERSION" ;;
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

main() {
  check_platform

  command -v tar >/dev/null 2>&1 || err "tar is required."
  command -v shasum >/dev/null 2>&1 || err "shasum is required."
  tmp_dir="$(mktemp -d)"
  trap 'rm -rf "$tmp_dir"' EXIT INT TERM

  setup=no
  if [ "${1:-}" = "--setup" ]; then
    setup=yes
    shift
  fi
  if [ "${1:-}" = "--offline" ] && [ "$#" -eq 2 ]; then
    archive=capy.tar.gz
    cp "$2" "$tmp_dir/$archive"
    cp "$2.sha256" "$tmp_dir/$archive.sha256"
  elif [ "$#" -eq 0 ]; then
    command -v curl >/dev/null 2>&1 || err "curl is required."
    tag="$(resolve_version)"
    archive="capy-${tag}-${TARGET}.tar.gz"
    base_url="https://github.com/${REPO}/releases/download/${tag}"
    say "Installing Capy ${tag} (${TARGET})..."
    curl -fsSL "${base_url}/${archive}" -o "${tmp_dir}/${archive}"
    curl -fsSL "${base_url}/${archive}.sha256" -o "${tmp_dir}/${archive}.sha256"
  else
    err "Usage: install.sh [--setup] [--offline ARCHIVE]"
  fi

  expected_sha="$(awk '{print $1}' "${tmp_dir}/${archive}.sha256")"
  actual_sha="$(shasum -a 256 "${tmp_dir}/${archive}" | awk '{print $1}')"
  if [ "$expected_sha" != "$actual_sha" ]; then
    err "SHA256 checksum mismatch! expected=${expected_sha}, actual=${actual_sha}"
  fi

  tar -xzf "${tmp_dir}/${archive}" -C "${tmp_dir}"
  mkdir -p "$INSTALL_DIR"
  install -m 755 "${tmp_dir}/capy" "${INSTALL_DIR}/capy"
  install -m 755 "${tmp_dir}/capyd" "${INSTALL_DIR}/capyd"
  for app in Capy.app CapydMenu.app CapyShuttle.app; do
    if [ -d "${tmp_dir}/${app}" ]; then
      rm -rf "${INSTALL_DIR}/${app}"
      cp -R "${tmp_dir}/${app}" "${INSTALL_DIR}/${app}"
    fi
  done

  say "✅ Installed Capy to ${INSTALL_DIR}"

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
      "$INSTALL_DIR/capy" setup
    elif [ -t 1 ] && ( : </dev/tty ) 2>/dev/null; then
      "$INSTALL_DIR/capy" setup </dev/tty
    else
      "$INSTALL_DIR/capy" setup --preview
    fi
  else
    say "Preview settings: \"$INSTALL_DIR/capy\" setup --preview"
    say "Get started: \"$INSTALL_DIR/capy\" setup"
  fi
}

main "$@"
