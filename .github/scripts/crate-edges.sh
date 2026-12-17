#!/usr/bin/env bash
# Fails when a workspace crate depends on another workspace crate (normal, dev
# or build, renamed or not) that its component does not list under `uses` in
# .ael/. `ael check` reads imports, not manifests, so this covers what links.
# A crate's dev-dependency on itself, to turn on its own test feature, is not
# an edge.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
cd "$root"
spec="$(mktemp)"
out="$(mktemp)"
trap 'rm -f "$spec" "$out"' EXIT
AEL_NO_DAEMON=1 ael inspect --all --json > "$spec"

cargo metadata --format-version 1 --no-deps | jq -r --arg root "$root/" --slurpfile specs "$spec" '
  $specs[0] as $spec |
  ($spec.matches
    | map(select(.impl_binding.owns) | {dir: (.impl_binding.owns[0] | sub("/\\*\\*$"; "")), id: .entity.key.id})
  ) as $owners
  | ($spec.matches
    | map(select(.entity.body.Component) | {key: .entity.key.id, value: [.entity.body.Component.uses[]?.target.id]})
    | from_entries
  ) as $uses
  | def component($dir): ($owners | map(select(.dir == $dir)) | first | .id) // "unbound";
  .packages[] as $p
  | ($p.manifest_path | ltrimstr($root) | sub("/Cargo.toml$"; "")) as $from
  | $p.dependencies[] | select(.path)
  | (.path | ltrimstr($root)) as $to
  | component($from) as $fc | component($to) as $tc
  | select($from != $to)
  | select(($uses[$fc] // []) | index($tc) | not)
  | "undeclared crate edge: \($from) (\($fc)) -> \($to) (\($tc)) [\(.kind // "normal")]"
' > "$out"

if [ -s "$out" ]; then
  cat "$out"
  exit 1
fi
