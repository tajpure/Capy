#!/usr/bin/env bash
set -euo pipefail

# Maintainer helper to cut a Capy release:
#   ./scripts/release.sh 0.3.0          # bump version, verify, commit & tag locally
#   ./scripts/release.sh 0.3.0 --push   # also push branch + tag to trigger GitHub Release + Homebrew Tap sync

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

usage() {
  cat <<'EOF'
Usage: ./scripts/release.sh <VERSION> [--push]

Examples:
  ./scripts/release.sh 0.3.0
  ./scripts/release.sh 0.3.0 --push

Steps performed:
  1. Validates clean git working tree and semver format (X.Y.Z)
  2. Updates version in Cargo.toml, contrib/Formula/capy.rb, and npm/capy-cli/package.json
  3. Validates shell scripts (sh -n / bash -n), Homebrew formula (ruby -c), and Cargo.lock
  4. Commits `chore: release vX.Y.Z` and creates annotated tag `vX.Y.Z`
  5. With --push, pushes current branch and tag `vX.Y.Z` to origin (triggering release.yml)
EOF
}

if [ "${1:-}" = "" ] || [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
  usage
  exit 0
fi

RAW_VER="$1"
VERSION="${RAW_VER#v}"
PUSH=no
if [ "${2:-}" = "--push" ]; then
  PUSH=yes
elif [ -n "${2:-}" ]; then
  echo "Unknown option: $2" >&2
  usage
  exit 1
fi

if ! printf '%s' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$'; then
  echo "Error: invalid semver version '${RAW_VER}' (expected e.g. 0.3.0)" >&2
  exit 1
fi

TAG="v${VERSION}"

if [ -n "$(git status --porcelain)" ]; then
  echo "Error: git working tree is not clean. Commit or stash changes first." >&2
  exit 1
fi

if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "Error: git tag '${TAG}' already exists." >&2
  exit 1
fi

echo "Preparing Capy release ${TAG}..."

# 1. Update Cargo.toml
perl -0777 -i -pe "s/^version = \"[^\"]+\"/version = \"${VERSION}\"/m" Cargo.toml

# 2. Update contrib/Formula/capy.rb version (SHA256 is injected at build time by package-release.sh)
perl -i -pe "s/^  version \"[^\"]+\"/  version \"${VERSION}\"/" contrib/Formula/capy.rb

# 3. Update npm/capy-cli/package.json if present
if [ -f npm/capy-cli/package.json ]; then
  perl -0777 -i -pe "s/\"version\": \"[^\"]+\"/\"version\": \"${VERSION}\"/" npm/capy-cli/package.json
fi

# 4. Refresh Cargo.lock & validate syntax
cargo update --workspace --offline >/dev/null 2>&1 || cargo check --quiet
sh -n scripts/install.sh
bash -n scripts/package-release.sh
if command -v ruby >/dev/null 2>&1; then
  ruby -c contrib/Formula/capy.rb >/dev/null
fi

git add Cargo.toml Cargo.lock contrib/Formula/capy.rb
if [ -f npm/capy-cli/package.json ]; then
  git add npm/capy-cli/package.json
fi

git commit -m "chore: release ${TAG}"
git tag -a "$TAG" -m "Capy ${TAG}"

echo ""
echo "✅ Created commit and tag ${TAG}."
if [ "$PUSH" = yes ]; then
  BRANCH="$(git rev-parse --abbrev-ref HEAD)"
  echo "Pushing ${BRANCH} and ${TAG} to origin..."
  git push origin "$BRANCH"
  git push origin "$TAG"
  echo "🚀 Pushed ${TAG}. GitHub Actions (.github/workflows/release.yml) will build artifacts, publish the GitHub Release, and update tajpure/homebrew-tap."
else
  echo "Next step to publish:"
  echo "  git push origin HEAD && git push origin ${TAG}"
fi
