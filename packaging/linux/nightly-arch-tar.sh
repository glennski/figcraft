#!/usr/bin/env bash
# Stage the Reissbrett Nightly-only handoff for the Arch packager.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
source_tree="$1"
work="$2"
destination="$3"
basename="$4"
stage="$work/$basename"

mkdir -p "$work"
cp -R "$source_tree" "$stage"
# package.sh stages bin/reissbrett-nightly alongside bin/reissbrett for tar/AppImage; remove it from
# the Arch handoff so arch-package.sh can rename bin/reissbrett -> bin/reissbrett-nightly cleanly.
rm -f "$stage/bin/reissbrett-nightly"
mkdir "$stage/bin/.reissbrett-nightly"
mv "$stage/bin/reissbrett" "$stage/bin/.reissbrett-nightly/reissbrett"
awk -v real='"$(dirname "$0")/.reissbrett-nightly/reissbrett"' '{ gsub(/@REAL_BIN@/, real); print }' \
  "$here/nightly-package-launch.sh" >"$stage/bin/reissbrett"
chmod 755 "$stage/bin/reissbrett"
tar -C "$work" -czf "$destination/$basename.tar.gz" "$basename"
echo "wrote $destination/$basename.tar.gz"
