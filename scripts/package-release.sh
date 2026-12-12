#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(awk -F '"' '/^version = "/ { print $2; exit }' Cargo.toml)"
if [ -z "$VERSION" ]; then
  echo "Failed to read version from Cargo.toml" >&2
  exit 1
fi

TAG="v${VERSION}"
TARGET="aarch64-apple-darwin"
DIST_DIR="$ROOT_DIR/dist"
STAGE_DIR="$DIST_DIR/stage"
ARCHIVE_NAME="capy-${TAG}-${TARGET}.tar.gz"
ARCHIVE_PATH="$DIST_DIR/$ARCHIVE_NAME"
NPM_DIR="$ROOT_DIR/npm/capy-cli"

echo "Building Capy ${TAG} (${TARGET})..."
cargo build --release --bins

BIN_DIR="$ROOT_DIR/target/release"
if [ ! -x "$BIN_DIR/capy" ] || [ ! -x "$BIN_DIR/capyd" ]; then
  echo "Release binaries not found in $BIN_DIR" >&2
  exit 1
fi

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR" "$DIST_DIR"

cp "$BIN_DIR/capy" "$STAGE_DIR/capy"
cp "$BIN_DIR/capyd" "$STAGE_DIR/capyd"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/LICENSE"
cp "$ROOT_DIR/README.md" "$STAGE_DIR/README.md"
chmod 755 "$STAGE_DIR/capy" "$STAGE_DIR/capyd"

tar -C "$STAGE_DIR" -czf "$ARCHIVE_PATH" capy capyd LICENSE README.md
rm -rf "$STAGE_DIR"

SHA256="$(shasum -a 256 "$ARCHIVE_PATH" | awk '{print $1}')"
printf '%s  %s\n' "$SHA256" "$ARCHIVE_NAME" > "${ARCHIVE_PATH}.sha256"
cp "${ARCHIVE_PATH}.sha256" "$DIST_DIR/checksums.txt"

# Stage npm package binaries & sync version/license
mkdir -p "$NPM_DIR/bin"
cp "$BIN_DIR/capy" "$NPM_DIR/bin/capy"
cp "$BIN_DIR/capyd" "$NPM_DIR/bin/capyd"
chmod 755 "$NPM_DIR/bin/capy" "$NPM_DIR/bin/capyd"
cp "$ROOT_DIR/LICENSE" "$NPM_DIR/LICENSE"

node -e "
const fs = require('fs');
const pkgPath = process.argv[1];
const version = process.argv[2];
const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
pkg.version = version;
fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + '\n');
" "$NPM_DIR/package.json" "$VERSION"

# Render Homebrew formula with exact version & sha256
sed \
  -e "s/version \"[^\"]*\"/version \"${VERSION}\"/" \
  -e "s/sha256 \"[^\"]*\"/sha256 \"${SHA256}\"/" \
  "$ROOT_DIR/contrib/Formula/capy.rb" > "$DIST_DIR/capy.rb"

echo ""
echo "Packaged release artifacts in $DIST_DIR:"
ls -lh "$ARCHIVE_PATH" "${ARCHIVE_PATH}.sha256" "$DIST_DIR/capy.rb"
echo "SHA256: $SHA256"
echo "Staged npm package in $NPM_DIR (version ${VERSION})"
