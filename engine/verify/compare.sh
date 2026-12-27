#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cargo test --locked -p botd-engine --test replay replay_history -- --nocapture > "$work/test"
sed -n 's/^REPLAY //p' "$work/test" > "$work/rows"
mkdir "$work/engine" "$work/trace"
cp blood/engine/*.blood "$work/engine/"
sed -i.bak "/toolchain:/d" "$work/engine/package.blood"
cp blood/engine/verify/main.blood.in "$work/trace/main.blood"
printf '%s\n' 'Workspace { members: ["engine", "trace"], toolchain: "0.0.22" }' > "$work/workspace.blood"
cat > "$work/trace/package.blood" <<'MANIFEST'
Package {
    name: "trace"
    entry: "trace.main"
    deps: [Dep { name: "engine" }]
}
MANIFEST
(cd "$work" && blood build trace.main -o "$work/check")
python3 blood/engine/verify/test_compare.py "$work"
