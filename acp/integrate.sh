#!/usr/bin/env bash
# Exercise the published engine API with synthetic schema-4 envelopes.
set -euo pipefail
cd "$(dirname "$0")"
test -x "$HEME_LAB/heme-acp"
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
rev=9cbe5f9f2fabab13f33b2648c4f8094edd4768ba
if ! git cat-file -e "$rev^{commit}" 2>/dev/null; then
  git init -q "$lab/ref"
  git -C "$lab/ref" fetch --depth=1 https://github.com/odonckers/botd "$rev"
  git -C "$lab/ref" archive "$rev" blood/engine | tar -x -C "$lab"
else
  git -C ../.. archive "$rev" blood/engine | tar -x -C "$lab"
fi
mkdir "$lab/blood/acp"
cp ./*.blood "$lab/blood/acp/"
cp engine.blood.in "$lab/blood/acp/engine_test.blood"
cd "$lab/blood"
echo 'Workspace { toolchain: "0.0.22", members: ["engine", "acp"] }' >workspace.blood
for file in engine/package.blood acp/package.blood; do sed "/toolchain:/d" "$file" >stripped; mv stripped "$file"; done
sed '$d' acp/package.blood >manifest
echo '  deps: [Dep { name: "engine", source: .Path { path: "../engine" } }]
}' >>manifest
mv manifest acp/package.blood
blood test --engine native -k 'Heme rows' --timeout 45
