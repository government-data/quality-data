#!/usr/bin/env bash
# The quality module's package (core decision 0107; quality-sdk decision
# 0080's layout): the manifest, its compose, Dolt's files and the menu's
# icon, from HEAD, the manifest's version set to VERSION. The image is built
# apart (Dockerfile) and named by digest in the release.
#
#   tools/package.sh VERSION     # dist/quality-VERSION.tar.gz
set -euo pipefail
export LC_ALL=C
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

version="${1:-}"
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "usage: tools/package.sh VERSION (x.y.z)" >&2
  exit 2
fi
if [[ "$version" != "$(git show HEAD:version.txt | tr -d '[:space:]')" ]]; then
  echo "VERSION $version is not version.txt's" >&2
  exit 2
fi

out="${OUT_DIR:-dist}"
mkdir -p "$out"
stage="$(mktemp -d)"
trap 'rm -rf -- "${stage:?}"' EXIT
git archive --format=tar HEAD module.yaml compose.yml dolt icon.svg icon-LICENSE.txt | tar -x -C "$stage"
sed -i "s/^version: 0\.0\.0$/version: $version/" "$stage/module.yaml"
grep -qx "version: $version" "$stage/module.yaml" || { echo "module.yaml: no version line" >&2; exit 1; }
chmod -R u=rwX,go=rX "$stage"
chmod 755 "$stage/dolt/entrypoint.sh" "$stage"/dolt/init/*.sh

when="$(git log -1 --format=%cI HEAD)"
package="$out/quality-$version.tar.gz"
tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner --mtime="$when" \
  --format=gnu -cf - . | gzip -n >"$package.partial"
mv -f "$package.partial" "$package"
echo "$package ($(git rev-parse --short HEAD)):"
tar -tzf "$package" | grep -v '/$' | sed 's|^\./|  |'
