#!/usr/bin/env bash
# Turn an existing release tarball into a self-contained, offline first run.
set -euo pipefail
cd "$(dirname "$0")/.."
archive=${1:?Usage: scripts/package-setup.sh dist/capy-vVERSION-aarch64-apple-darwin.tar.gz}
out="${archive%.tar.gz}-setup.zip"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/Capy"
cp "$archive" "$stage/Capy/capy.tar.gz"
cp "$archive.sha256" "$stage/Capy/capy.tar.gz.sha256"
cp scripts/{install.sh,Install.command} docs/quick-start.zh-CN.md "$stage/Capy/"
chmod +x "$stage/Capy/Install.command"
ditto -c -k --keepParent --norsrc "$stage/Capy" "$out"
echo "$out"
