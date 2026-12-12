#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="$ROOT_DIR/target/release/CapyShuttle.app"
MACOS_DIR="$APP_DIR/Contents/MacOS"
RES_DIR="$APP_DIR/Contents/Resources"

mkdir -p "$MACOS_DIR" "$RES_DIR"

ARCH="$(uname -m)"
SWIFT_TARGET="${ARCH}-apple-macosx14.0"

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
  -lsqlite3 \
  "$ROOT_DIR/macos-shuttle/Sources/DatabaseReader.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/ShuttleStore.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/TimelineRibbonView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/FrameViewerView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/InspectorPanelView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/SettingsSheetView.swift" \
  "$ROOT_DIR/macos-shuttle/Sources/CapyShuttleApp.swift" \
  -o "$MACOS_DIR/CapyShuttle"

if [ -f "$ROOT_DIR/assets/AppIcon.icns" ]; then
  cp "$ROOT_DIR/assets/AppIcon.icns" "$RES_DIR/AppIcon.icns"
fi

cat > "$APP_DIR/Contents/Info.plist" << 'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>CapyShuttle</string>
    <key>CFBundleDisplayName</key>
    <string>Capy 时空梭</string>
    <key>CFBundleIdentifier</key>
    <string>com.capy.shuttle</string>
    <key>CFBundleVersion</key>
    <string>0.1.0</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>CFBundleExecutable</key>
    <string>CapyShuttle</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

echo "Built $APP_DIR successfully."
ls -lh "$MACOS_DIR/CapyShuttle"
