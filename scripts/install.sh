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

  command -v curl >/dev/null 2>&1 || err "curl is required."
  command -v tar >/dev/null 2>&1 || err "tar is required."
  command -v shasum >/dev/null 2>&1 || err "shasum is required."

  tag="$(resolve_version)"
  archive="capy-${tag}-${TARGET}.tar.gz"
  base_url="https://github.com/${REPO}/releases/download/${tag}"

  tmp_dir="$(mktemp -d)"
  trap 'rm -rf "$tmp_dir"' EXIT INT TERM

  say "🦫 Installing Capy ${tag} (${TARGET})..."
  curl -fsSL "${base_url}/${archive}" -o "${tmp_dir}/${archive}"
  curl -fsSL "${base_url}/${archive}.sha256" -o "${tmp_dir}/${archive}.sha256"

  expected_sha="$(awk '{print $1}' "${tmp_dir}/${archive}.sha256")"
  actual_sha="$(shasum -a 256 "${tmp_dir}/${archive}" | awk '{print $1}')"
  if [ "$expected_sha" != "$actual_sha" ]; then
    err "SHA256 checksum mismatch! expected=${expected_sha}, actual=${actual_sha}"
  fi

  tar -xzf "${tmp_dir}/${archive}" -C "${tmp_dir}"
  mkdir -p "$INSTALL_DIR"
  install -m 755 "${tmp_dir}/capy" "${INSTALL_DIR}/capy"
  install -m 755 "${tmp_dir}/capyd" "${INSTALL_DIR}/capyd"

  # Clear quarantine attribute if set by macOS
  xattr -d com.apple.quarantine "${INSTALL_DIR}/capy" 2>/dev/null || true
  xattr -d com.apple.quarantine "${INSTALL_DIR}/capyd" 2>/dev/null || true

  say "✅ Installed capy and capyd to ${INSTALL_DIR}"

  case ":$PATH:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
      say ""
      say "⚠️  ${INSTALL_DIR} is not in your PATH. Add it to ~/.zshrc:"
      say "   export PATH=\"${INSTALL_DIR}:\$PATH\""
      ;;
  esac

  say ""
  say "Next steps:"
  say "  capy init"
  say "  capy start --request-permissions"
  say "  capy status"
}

main "$@"
