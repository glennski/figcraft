#!/usr/bin/env bash
# Build Reissbrett for macOS on this Mac, for a local test. A thin wrapper around package.sh and
# verify.sh: it checks the toolchain first, tells you what is missing and how to get it (it
# installs nothing itself), builds, verifies and prints where the .dmg is.
#
# The official, signed and notarized artifacts come from the release workflow
# (docs/releasing.md, "Building on a Mac"); use this for test builds or to sign locally.
#
# Usage: packaging/macos/local-build.sh [--universal] [--web] [--server-image] [--check-only]
#
#   (default)        this Mac's architecture only (aarch64 or x86_64): the quickest build
#   --universal      both Apple architectures, as the release ships
#   --web            also check for trunk and build the browser client (packaging/web/package.sh)
#   --server-image   also build the Linux server image for this Mac's architecture with
#                    docker buildx, tagged reissbrett-server:local
#   --check-only     check the toolchain and stop
#
# Signing (env), exactly as package.sh reads them:
#   MACOS_SIGN_IDENTITY  a Developer ID identity from your keychain; unset = ad-hoc signature, which
#                        runs on this Mac but Gatekeeper rejects on others
#   APPLE_ID, APPLE_PASSWORD (app-specific password), APPLE_TEAM_ID
#                        notarize when all three are set with a real identity. Keep them in your
#                        shell or keychain; they never go in the repository.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"

UNIVERSAL=0
WEB=0
SERVER_IMAGE=0
CHECK_ONLY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --universal) UNIVERSAL=1 ;;
    --web) WEB=1 ;;
    --server-image) SERVER_IMAGE=1 ;;
    --check-only) CHECK_ONLY=1 ;;
    -h | --help) sed -n '2,23p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

if [[ "$(uname -s)" != Darwin ]]; then
  echo "error: this builds the macOS app and runs on a Mac (macOS cannot be built on $(uname -s))." >&2
  echo "       The release workflow builds it on a GitHub macOS runner." >&2
  exit 1
fi

case "$(uname -m)" in
  arm64) HOST_ARCH=aarch64 ;;
  x86_64) HOST_ARCH=x86_64 ;;
  *) echo "error: unsupported Mac architecture $(uname -m)" >&2; exit 1 ;;
esac
if [[ "$UNIVERSAL" = 1 ]]; then ARCH=universal; else ARCH="$HOST_ARCH"; fi

# ---- toolchain ---------------------------------------------------------------------------------
missing=()
need() { # need <what> <how to get it>
  echo "  missing: $1"
  echo "           -> $2"
  missing+=("$1")
}

echo "==> Checking the toolchain for $ARCH"
if ! xcode-select -p >/dev/null 2>&1; then
  need "Xcode command line tools" "xcode-select --install"
fi
for tool in lipo codesign hdiutil iconutil; do
  command -v "$tool" >/dev/null 2>&1 || need "$tool (part of the Xcode command line tools)" "xcode-select --install"
done

if ! command -v rustup >/dev/null 2>&1; then
  need "rustup" "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   (https://rustup.rs)"
else
  targets=()
  case "$ARCH" in
    universal) targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
    aarch64) targets=(aarch64-apple-darwin) ;;
    x86_64) targets=(x86_64-apple-darwin) ;;
  esac
  [[ "$WEB" = 1 ]] && targets+=(wasm32-unknown-unknown)
  installed="$(rustup target list --installed 2>/dev/null || true)"
  for t in "${targets[@]}"; do
    grep -qx "$t" <<<"$installed" || need "Rust target $t" "rustup target add $t"
  done
fi

if [[ "$WEB" = 1 ]] && ! command -v trunk >/dev/null 2>&1; then
  need "trunk (browser client)" "cargo install trunk --locked   (or: brew install trunk)"
fi
if [[ "$SERVER_IMAGE" = 1 ]]; then
  if ! command -v docker >/dev/null 2>&1; then
    need "docker" "install Docker Desktop (https://www.docker.com/products/docker-desktop/) or: brew install --cask docker"
  elif ! docker buildx version >/dev/null 2>&1; then
    need "docker buildx" "update Docker Desktop (buildx ships with it)"
  elif ! docker info >/dev/null 2>&1; then
    need "a running Docker daemon" "start Docker Desktop"
  fi
fi

if [[ ${#missing[@]} -gt 0 ]]; then
  echo "==> ${#missing[@]} thing(s) missing; install them and run this again."
  exit 1
fi
echo "    everything needed is installed."
[[ "$CHECK_ONLY" = 1 ]] && exit 0

# ---- build -------------------------------------------------------------------------------------
if [[ -z "${MACOS_SIGN_IDENTITY:-}" ]]; then
  echo "==> No MACOS_SIGN_IDENTITY: ad-hoc signature (fine here, rejected by Gatekeeper on other Macs)."
fi

"$HERE/package.sh" --arch "$ARCH"
"$HERE/verify.sh" --arch "$ARCH"

# env.sh names the version and output directory the way package.sh does; read them in a subshell.
paths="$(
  # shellcheck source=../env.sh
  . "$REPO/packaging/env.sh" && echo "$VERSION|$DIST"
)"
VERSION="${paths%%|*}"
DIST="${paths#*|}"
DMG="$DIST/reissbrett-$VERSION-macos-$ARCH.dmg"

if [[ "$WEB" = 1 ]]; then
  "$REPO/packaging/web/package.sh"
fi

if [[ "$SERVER_IMAGE" = 1 ]]; then
  # No --platform: buildx builds for this Mac's architecture, so the image runs here natively.
  echo "==> reissbrett-server image for $HOST_ARCH"
  docker buildx build --load -f "$REPO/packaging/server/Dockerfile" -t reissbrett-server:local "$REPO"
fi

# ---- result ------------------------------------------------------------------------------------
echo
echo "==> Done."
echo "    DMG:  $DMG"
echo "    Open: open \"$DMG\"   then drag Reissbrett to Applications."
if [[ -z "${MACOS_SIGN_IDENTITY:-}" ]]; then
  echo "    Ad-hoc signed: if macOS blocks it, right-click Reissbrett, Open (or: xattr -dr com.apple.quarantine /Applications/Reissbrett.app)."
fi
if [[ "$SERVER_IMAGE" = 1 ]]; then
  echo "    Server: docker run --rm -p 47900:47900 -v reissbrett-data:/data reissbrett-server:local"
fi
