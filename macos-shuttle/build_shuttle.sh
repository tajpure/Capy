#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="${CAPY_SHUTTLE_OUT:-$ROOT_DIR/target/release/CapyShuttle.app}"
OUT_DIR="$(dirname "$APP_DIR")"
MENU_DIR="$OUT_DIR/CapydMenu.app"
DAEMON_APP_DIR="$OUT_DIR/Capy.app"

VERSION="$(awk -F '"' '/^version = "/ { print $2; exit }' "$ROOT_DIR/Cargo.toml")"
if [ -z "$VERSION" ]; then
  echo "Failed to read version from Cargo.toml" >&2
  exit 1
fi

ARCH="$(uname -m)"
SWIFT_TARGET="${ARCH}-apple-macosx14.0"

if [ "${1:-}" = "--test-status" ]; then
  mkdir -p "$ROOT_DIR/target"
  swiftc -swift-version 5 -parse-as-library -D MENU_TESTS -target "$SWIFT_TARGET" \
    "$ROOT_DIR/macos-capyd/CapydMenu.swift" \
    "$ROOT_DIR/macos-capyd/CaptureStatus.swift" \
    "$ROOT_DIR/macos-capyd/CaptureMenuIcon.swift" \
    "$ROOT_DIR/tests/CaptureStatusChecks.swift" -o "$ROOT_DIR/target/capture-status-checks"
  exec "$ROOT_DIR/target/capture-status-checks"
fi

# Resolve the exact Cargo artifact instead of looking for Homebrew on users' Macs.
cd "$ROOT_DIR"
ZSTD_LIB="$(MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release -p zstd-sys --message-format=json | python3 -c '
import json, os, sys
for event in map(json.loads, sys.stdin):
    if event.get("reason") == "build-script-executed" and "static=zstd" in event.get("linked_libs", []):
        print(os.path.join(event["out_dir"], "libzstd.a"))
')"
test -f "$ZSTD_LIB" || { echo "Missing bundled zstd archive" >&2; exit 1; }
OCR_SOURCES=(-import-objc-header "$ROOT_DIR/macos-shuttle/Zstd.h" "$ZSTD_LIB"
    "$ROOT_DIR/macos-shuttle/Sources/DatabaseReader.swift"
    "$ROOT_DIR/macos-shuttle/Sources/OCRReading.swift")

if [ "${1:-}" = "--test-playback" ]; then
  cargo build --locked --bin capy
  swiftc -O -swift-version 5 -parse-as-library -target "$SWIFT_TARGET" "${OCR_SOURCES[@]}" \
    "$ROOT_DIR/macos-shuttle/Sources/ShuttleStore.swift" \
    "$ROOT_DIR/tests/ShuttleChecks.swift" -o "$ROOT_DIR/target/shuttle-checks"
  scratch="$(mktemp -d "${TMPDIR:-/tmp}/capy-shuttle-test.XXXXXXXX")"
  trap 'rm -rf "$scratch"' EXIT
  CAPY_DATA_DIR="$scratch" CAPY_BIN="$ROOT_DIR/target/debug/capy" \
    CAPY_DB_KEY="$(printf 'ab%.0s' {1..32})" "$ROOT_DIR/target/shuttle-checks"
  exit
fi

if [ "${1:-}" = "--test-reading" ]; then
  mkdir -p "$ROOT_DIR/target"
  swiftc -swift-version 5 -parse-as-library -target "$SWIFT_TARGET" "${OCR_SOURCES[@]}" \
    "$ROOT_DIR/tests/OCRReadingChecks.swift" -o "$ROOT_DIR/target/ocr-reading"
  exec "$ROOT_DIR/target/ocr-reading"
fi

finish_bundle() {
  local SIGN_ID bundle="$1" executable="$2" display="$3" identifier="$4" register_url="${5:-no}"
  local url_types=""
  if [ "$register_url" = "yes" ]; then
    url_types='    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key>
            <string>com.capy.shuttle.deeplink</string>
            <key>CFBundleURLSchemes</key>
            <array>
                <string>capy</string>
            </array>
        </dict>
    </array>
'
  fi
  if [ -f "$ROOT_DIR/assets/AppIcon.icns" ]; then
    cp "$ROOT_DIR/assets/AppIcon.icns" "$bundle/Contents/Resources/AppIcon.icns"
  fi

  cat > "$bundle/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>${executable}</string>
    <key>CFBundleDisplayName</key>
    <string>${display}</string>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleIdentifier</key>
    <string>${identifier}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleExecutable</key>
    <string>${executable}</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
${url_types}    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAppleEventsUsageDescription</key>
    <string>Capy reads the active browser tab URL and private-window status to filter private pages and organize local context.</string>
</dict>
</plist>
EOF

  if command -v codesign >/dev/null 2>&1; then
    SIGN_ID="${CODESIGN_IDENTITY:--}"
    if [ "$SIGN_ID" = "-" ]; then
      codesign --force --deep --sign - "$bundle"
    else
      codesign --force --deep --options runtime --timestamp --sign "$SIGN_ID" "$bundle"
    fi
  fi

  echo "Built $bundle (v${VERSION}) successfully."
  ls -lh "$bundle/Contents/MacOS/${executable}"
}

rm -rf "$MENU_DIR"
mkdir -p "$MENU_DIR/Contents/"{MacOS,Resources}

echo "Compiling CapydMenu.app ($SWIFT_TARGET)..."
swiftc -O -whole-module-optimization -swift-version 5 -parse-as-library -target "$SWIFT_TARGET" \
  "$ROOT_DIR/macos-capyd/CaptureStatus.swift" \
  "$ROOT_DIR/macos-capyd/CaptureMenuIcon.swift" \
  "$ROOT_DIR/macos-capyd/CapydMenu.swift" \
  -o "$MENU_DIR/Contents/MacOS/CapydMenu"
finish_bundle "$MENU_DIR" CapydMenu "Capy" com.capy.daemon.menu

if [ -x "$OUT_DIR/capyd" ]; then
  rm -rf "$DAEMON_APP_DIR"
  mkdir -p "$DAEMON_APP_DIR/Contents/"{MacOS,Resources}
  cp "$OUT_DIR/capyd" "$DAEMON_APP_DIR/Contents/MacOS/capyd"
  chmod 755 "$DAEMON_APP_DIR/Contents/MacOS/capyd"
  finish_bundle "$DAEMON_APP_DIR" capyd "Capy" com.capy.daemon
fi

if [ "${1:-}" = "--menu-only" ]; then exit 0; fi

rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/"{MacOS,Resources}
mkdir -p "$APP_DIR/Contents/Resources/en.lproj"
cp -R "$ROOT_DIR/macos-shuttle/Resources/zh-Hans.lproj" "$APP_DIR/Contents/Resources/"
echo "Compiling CapyShuttle.app ($SWIFT_TARGET)..."
swiftc \
  -O \
  -whole-module-optimization \
  -swift-version 5 \
  -parse-as-library \
  -target "$SWIFT_TARGET" \
  -framework SwiftUI \
  -framework AppKit \
  -framework Foundation \
  "${OCR_SOURCES[@]}" \
  "$ROOT_DIR/macos-shuttle/Sources/ShuttleStore.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/DatePickerControlView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/TimelineRibbonView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/FrameViewerView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/InspectorPanelView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/CapyShuttleApp.swift" \
  -o "$APP_DIR/Contents/MacOS/CapyShuttle"

finish_bundle "$APP_DIR" CapyShuttle "Capy Shuttle" com.capy.shuttle yes
