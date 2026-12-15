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
cargo build --release --locked --bins
bash "$ROOT_DIR/macos-shuttle/build_shuttle.sh"

BIN_DIR="$ROOT_DIR/target/release"
SHUTTLE_APP="$BIN_DIR/CapyShuttle.app"
MENU_APP="$BIN_DIR/CapydMenu.app"
DAEMON_APP="$BIN_DIR/Capy.app"
if [ ! -x "$BIN_DIR/capy" ] || [ ! -x "$BIN_DIR/capyd" ] || [ ! -d "$SHUTTLE_APP" ] || [ ! -d "$MENU_APP" ] || [ ! -d "$DAEMON_APP" ]; then
  echo "Release artifacts not found in $BIN_DIR" >&2
  exit 1
fi

if [ -n "${CODESIGN_IDENTITY:-}" ]; then
  echo "Signing binaries with identity: $CODESIGN_IDENTITY"
  codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$BIN_DIR/capy"
  codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$BIN_DIR/capyd"
  codesign --force --deep --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$DAEMON_APP"
  codesign --force --deep --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$SHUTTLE_APP"
  codesign --force --deep --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$MENU_APP"
fi

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR" "$DIST_DIR"

cp "$BIN_DIR/capy" "$STAGE_DIR/capy"
cp "$BIN_DIR/capyd" "$STAGE_DIR/capyd"
cp -R "$DAEMON_APP" "$STAGE_DIR/Capy.app"
cp -R "$SHUTTLE_APP" "$STAGE_DIR/CapyShuttle.app"
cp -R "$MENU_APP" "$STAGE_DIR/CapydMenu.app"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/LICENSE"
cp "$ROOT_DIR/README.md" "$STAGE_DIR/README.md"
if [ -d "$ROOT_DIR/skills" ]; then
  cp -R "$ROOT_DIR/skills" "$STAGE_DIR/skills"
fi
chmod 755 "$STAGE_DIR/capy" "$STAGE_DIR/capyd"

TAR_ITEMS=(capy capyd Capy.app CapydMenu.app CapyShuttle.app LICENSE README.md)
if [ -d "$STAGE_DIR/skills" ]; then
  TAR_ITEMS+=(skills)
fi
tar -C "$STAGE_DIR" -czf "$ARCHIVE_PATH" "${TAR_ITEMS[@]}"
rm -rf "$STAGE_DIR"

SHA256="$(shasum -a 256 "$ARCHIVE_PATH" | awk '{print $1}')"
printf '%s  %s\n' "$SHA256" "$ARCHIVE_NAME" > "${ARCHIVE_PATH}.sha256"
cp "${ARCHIVE_PATH}.sha256" "$DIST_DIR/checksums.txt"
cp "$ROOT_DIR/scripts/install.sh" "$DIST_DIR/install.sh"
chmod 755 "$DIST_DIR/install.sh"
bash "$ROOT_DIR/scripts/package-setup.sh" "$ARCHIVE_PATH"

# Stage npm package binaries & sync version/license
rm -rf "$NPM_DIR/bin"
mkdir -p "$NPM_DIR/bin"
cp "$BIN_DIR/capy" "$NPM_DIR/bin/capy"
cp "$BIN_DIR/capyd" "$NPM_DIR/bin/capyd"
cp -R "$DAEMON_APP" "$NPM_DIR/bin/Capy.app"
cp -R "$SHUTTLE_APP" "$NPM_DIR/bin/CapyShuttle.app"
cp -R "$MENU_APP" "$NPM_DIR/bin/CapydMenu.app"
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

# Render and validate Homebrew formula with exact version & sha256
sed \
  -e "s/version \"[^\"]*\"/version \"${VERSION}\"/" \
  -e "s/sha256 \"[^\"]*\"/sha256 \"${SHA256}\"/" \
  "$ROOT_DIR/contrib/Formula/capy.rb" > "$DIST_DIR/capy.rb"

if grep -q "REPLACE_WITH_RELEASE_SHA256" "$DIST_DIR/capy.rb"; then
  echo "Failed to inject SHA256 into $DIST_DIR/capy.rb" >&2
  exit 1
fi
if command -v ruby >/dev/null 2>&1; then
  ruby -c "$DIST_DIR/capy.rb" >/dev/null
fi

# Smoke-test offline install script into a disposable directory
SMOKE_DIR="$(mktemp -d)"
trap 'rm -rf "$SMOKE_DIR"' EXIT
CAPY_SKIP_LSREGISTER=1 sh "$DIST_DIR/install.sh" --offline "$ARCHIVE_PATH" --dir "$SMOKE_DIR" >/dev/null
INSTALLED_VER="$("$SMOKE_DIR/capy" --version)"
case "$INSTALLED_VER" in
  *"$VERSION"*) ;;
  *)
    echo "install.sh smoke test failed: expected version ${VERSION}, got '${INSTALLED_VER}'" >&2
    exit 1
    ;;
esac

echo ""
echo "Packaged and verified release artifacts in $DIST_DIR:"
ls -lh "$ARCHIVE_PATH" "${ARCHIVE_PATH}.sha256" "$DIST_DIR/capy.rb" "$DIST_DIR/install.sh"
echo "SHA256: $SHA256"
echo "Staged npm package in $NPM_DIR (version ${VERSION})"
