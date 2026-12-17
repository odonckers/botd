#!/usr/bin/env bash
# Draws the crate map in docs/architecture.md from the spec in .ael/, so the
# picture is the architecture `ael check` enforces and cannot drift from it.
# It keeps each component and the edges it may use. It leaves out the
# forbidden edges, the edges into domain and config, which nearly every part
# uses and the page says so, and ael's colors, which would not follow the
# site's theme.
# With --check it fails when the page is out of date instead of rewriting it.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
cd "$root"
page=docs/architecture.md
begin='<!-- generated from .ael by .github/scripts/ael-diagram.sh -->'
end='<!-- end of generated diagram -->'

diagram="$(mktemp)"
next="$(mktemp)"
trap 'rm -f "$diagram" "$next"' EXIT

AEL_NO_DAEMON=1 ael inspect --mermaid | awk '
  NR == 1 { print "flowchart LR"; next }
  /forbids|linkStyle|classDef/ { next }
  /cmp_docs_5f_site\[|cmp_workspace\[/ { next }
  /--> cmp_(domain|config)$/ { next }
  /:::external/ { sub(/:::external/, ""); sub(/^ */, ""); outside[++n] = $0; next }
  /subgraph group_workspace/ { print "  subgraph botd[\"botd\"]"; next }
  /^  end$/ {
    print
    print "  subgraph outside[\"outside botd\"]"
    for (i = 1; i <= n; i++) print "    " outside[i]
    print "  end"
    next
  }
  { print }
' > "$diagram"

awk -v begin="$begin" -v end="$end" -v diagram="$diagram" '
  $0 == begin {
    print
    print ""
    print "```mermaid"
    while ((getline line < diagram) > 0) print line
    print "```"
    print ""
    skip = 1
    found = 1
    next
  }
  $0 == end { skip = 0 }
  !skip { print }
  END { if (!found) { print "no generated diagram marker in the page" > "/dev/stderr"; exit 1 } }
' "$page" > "$next"

if [ "${1:-}" = --check ]; then
  if ! diff -u "$page" "$next"; then
    echo "$page is out of date with .ael/. Run .github/scripts/ael-diagram.sh and commit the page." >&2
    exit 1
  fi
else
  cp "$next" "$page"
fi
