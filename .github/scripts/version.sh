#!/bin/sh
# Prepares a release PR: sets the version in Cargo.toml and Cargo.lock, and
# writes CHANGELOG.md from the commits. With no version, git-cliff picks the
# next one from the commits since the last tag (cliff.toml, [bump]).
#   .github/scripts/version.sh [0.2.0]
# Commit the result as "chore: version 0.2.0". Merging that PR releases it,
# see .github/workflows/release.yml.
set -eu
cd "$(git rev-parse --show-toplevel)"

version="${1:-$(git-cliff --bumped-version)}"
version="${version#v}"
case "$version" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) echo "Not a version: $version" >&2; exit 1 ;;
esac
if git rev-parse -q --verify "refs/tags/v$version" > /dev/null; then
  echo "v$version is already tagged." >&2
  exit 1
fi

# The version line under [workspace.package], and the version each crate
# asks of the others under [workspace.dependencies], which crates.io needs.
sed -i.bak \
  -e "/^\[workspace\.package\]/,/^\[/ s/^version = \".*\"/version = \"$version\"/" \
  -e "/^\[workspace\.dependencies\]/,/^\[/ s/version = \"[^\"]*\" }$/version = \"$version\" }/" \
  Cargo.toml
rm Cargo.toml.bak
cargo update --workspace
git-cliff --tag "v$version" --output CHANGELOG.md
echo "Set botd to $version. Commit it as: chore: version $version"
