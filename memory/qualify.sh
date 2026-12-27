#!/usr/bin/env bash
# Build pinned participants and exercise only disposable stores.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
rev=6177432d261918addc4fb81d694042693af026f4

# A cold Blood 0.0.22 cache needs a provenance receipt before frozen verification.
cp package.lock "$work/locked"
blood pkg fetch
cmp "$work/locked" package.lock
blood pkg fetch --frozen
blood check
blood test --engine vm
blood build -o "$work/preview"

git init -q "$work/service"
git -C "$work/service" fetch --depth=1 https://github.com/odonckers/memd.git "$rev"
git -C "$work/service" checkout --quiet --detach "$rev"
test "$(git -C "$work/service" rev-parse HEAD)" = "$rev"
(cd "$work/service/blood" && blood build -o "$work/memd")
cargo build --locked --manifest-path "$work/service/Cargo.toml" --bin botd-mem \
  --target-dir "$work/reference"
cargo build --locked -p botd --bin botd
target=$(cargo metadata --no-deps --locked --format-version 1 | jq -r .target_directory)
python3 -B test_attachment.py "$work/preview" "$work/memd" \
  "$work/reference/debug/botd-mem" "$target/debug/botd"
