#!/bin/sh
# Fills the winget manifest templates in packaging/winget/ for a release, from
# the zips' checksums, and writes them in the layout of microsoft/winget-pkgs:
#   manifests/o/odonckers/botd/<version>/
# in the current folder. The release workflow runs it to check the manifests
# before it submits an update, and the maintainer runs it for the first
# submission, which is made by hand.
#   .github/scripts/winget.sh 0.1.0 release/
# The folder holds botd-windows-<arch>.zip.sha256 files.
set -eu

if [ $# -ne 2 ]; then
  echo "Usage: winget.sh <version> <folder>" >&2
  exit 1
fi
version="$1"
folder="$2"
templates="$(cd "$(dirname "$0")/../../packaging/winget" && pwd)"

# The checksum in a .sha256 file, in the upper case winget-pkgs uses.
sha() {
  cut -d ' ' -f 1 < "$folder/botd-windows-$1.zip.sha256" | tr 'a-f' 'A-F'
}

x64="$(sha x64)"
arm64="$(sha arm64)"
out="manifests/o/odonckers/botd/$version"
mkdir -p "$out"
for template in "$templates"/*.yaml; do
  sed -e "s/@VERSION@/$version/g" \
    -e "s/@X64_SHA256@/$x64/g" \
    -e "s/@ARM64_SHA256@/$arm64/g" \
    "$template" > "$out/$(basename "$template")"
done
echo "Wrote $out for $version"
