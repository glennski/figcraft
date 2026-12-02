#!/usr/bin/env bash
# Package the Docker setup for a release:
#
#   $DIST/reissbrett-server-<version>-docker.zip   docker-compose.yml, .env.example, Caddyfile,
#                                                README.md and the licences, in one folder
#   $DIST/docker-compose.yml                     the same compose file, as a download of its own
#
# The compose file is packaging/server/docker-compose.release.yml with these tokens filled in (it must
# contain @IMAGE@ and @VERSION@; @GIT_URL@ is for the commented build-from-GitHub alternative):
#
#   @VERSION@  the release version, which is also the image tag
#   @IMAGE@    the image name without a tag
#   @GIT_URL@  the repository's clone URL, for `build: context: <url>#v<version>`
#
# Usage: packaging/server/package-compose.sh <version>
# Env:   IMAGE    ghcr.io/storytold/figcraft-server       (a fork passes its own, lower-case)
#        GIT_URL  https://github.com/storytold/figcraft.git
#        DIST     $ROOT/dist/release
#        COMPOSE_TEMPLATE  packaging/server/docker-compose.release.yml (to test another file)
#
# Builds nothing and needs no Docker: it only fills in text and zips it. The release workflow
# builds and pushes the image itself.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"

die() { echo "error: $*" >&2; exit 1; }

case "${1:-}" in
  -h | --help) sed -n '2,22p' "$0"; exit 0 ;;
  "") die "usage: packaging/server/package-compose.sh <version>" ;;
esac
VERSION="$1"
[[ $# -eq 1 ]] || die "unexpected argument: $2"
# MSI-style x.y.z with an optional pre-release suffix, the form `cargo xtask version set` writes.
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || die "not a release version: $VERSION"

IMAGE="${IMAGE:-ghcr.io/storytold/figcraft-server}"
GIT_URL="${GIT_URL:-https://github.com/storytold/figcraft.git}"
DIST="${DIST:-$ROOT/dist/release}"
TEMPLATE="${COMPOSE_TEMPLATE:-$HERE/docker-compose.release.yml}"
# Both go into sed and into a file people run: keep them to the characters an image name and a
# clone URL have. A registry may carry a port (host:5000/name); a tag does not belong here.
[[ "$IMAGE" =~ ^[a-z0-9][a-z0-9._-]*(:[0-9]+)?(/[a-z0-9][a-z0-9._-]*)+$ ]] || die "IMAGE must be a lower-case image name without a tag: $IMAGE"
[[ "$GIT_URL" =~ ^https://[A-Za-z0-9._~-]+(/[A-Za-z0-9._~-]+)+\.git$ ]] || die "GIT_URL must be an https clone URL ending in .git: $GIT_URL"
[[ -f "$TEMPLATE" ]] || die "missing $TEMPLATE"

fill() { # fill <file>: print it with the tokens replaced
  sed -e "s|@VERSION@|$VERSION|g" -e "s|@IMAGE@|$IMAGE|g" -e "s|@GIT_URL@|$GIT_URL|g" "$1"
}

grep -q '@VERSION@' "$TEMPLATE" || die "$TEMPLATE has no @VERSION@ to pin"
grep -q '@IMAGE@' "$TEMPLATE" || die "$TEMPLATE has no @IMAGE@"

NAME="reissbrett-server-$VERSION-docker"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
STAGE="$WORK/$NAME"
mkdir -p "$STAGE" "$DIST"

fill "$TEMPLATE" >"$STAGE/docker-compose.yml"
for f in .env.example Caddyfile README.md; do fill "$HERE/bundle/$f" >"$STAGE/$f"; done
cp "$ROOT/LICENSE-MIT" "$ROOT/LICENSE-APACHE" "$STAGE/"

# Nothing may be left to fill in by hand.
if grep -n '@[A-Z_]*@' "$STAGE"/docker-compose.yml "$STAGE"/.env.example "$STAGE"/Caddyfile "$STAGE"/README.md; then
  die "unfilled @TOKEN@ above"
fi
# The pinned version and image must really be there.
grep -qF "$IMAGE" "$STAGE/docker-compose.yml" || die "the compose file does not name $IMAGE"
grep -qF "$VERSION" "$STAGE/docker-compose.yml" || die "the compose file does not name $VERSION"

# Pin the files' times so the same inputs give the same zip.
find "$STAGE" -exec touch -d '2000-01-01 00:00:00' {} +
ZIP="$DIST/$NAME.zip"
rm -f "$ZIP"
if command -v zip >/dev/null 2>&1; then
  (cd "$WORK" && zip -q -X -r "$ZIP" "$NAME")
elif command -v bsdtar >/dev/null 2>&1; then
  bsdtar -a -c -f "$ZIP" -C "$WORK" "$NAME"
else
  die "needs zip (apt install zip) or bsdtar"
fi
cp "$STAGE/docker-compose.yml" "$DIST/docker-compose.yml"
echo "==> $ZIP"
echo "==> $DIST/docker-compose.yml"
