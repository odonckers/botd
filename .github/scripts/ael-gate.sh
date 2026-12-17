#!/usr/bin/env bash
# The AEL gate. Usage: ael-gate.sh [BASE]
#
# With BASE, the spec change since BASE is accepted so the code is checked
# against the new spec, and the change must not weaken the spec. Without BASE
# the commit is checked against itself.
#
# Every error fails. Every warning fails except an unverified invariant listed
# in unverified-invariants.txt. Remove a line there when a phase binds the
# verifier; a line for an invariant that is now verified also fails.
#
# With BASE, a breaking spec change fails unless accepted-breaking.txt lists it.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
base="${1:-}"
args=()
if [ -n "$base" ]; then
  args=(--allow-spec-edit --base "$base")
fi

report="$(mktemp)"
status=0
AEL_NO_DAEMON=1 ael check ${args[@]+"${args[@]}"} --json > "$report" || status=$?

jq -r '.diagnostics[] | select(.severity == "error") | "error \(.rule): \(.message)"' "$report"
errors="$(jq '[.diagnostics[] | select(.severity == "error")] | length' "$report")"

allowed="$(grep -v '^#' "$here/unverified-invariants.txt" | sort -u)"
unverified="$(jq -r '.diagnostics[] | select(.rule == "lint/unverified-invariant") | .entity.id' "$report" | sort -u)"
new="$(comm -13 <(echo "$allowed") <(echo "$unverified"))"
stale="$(comm -23 <(echo "$allowed") <(echo "$unverified"))"
other="$(jq -r '.diagnostics[] | select(.severity == "warning" and .rule != "lint/unverified-invariant") | "warning \(.rule): \(.message)"' "$report")"
rm -f "$report"

fail=0
if [ "$errors" != 0 ] || { [ "$status" != 0 ] && [ "$status" != 1 ]; }; then fail=1; fi
if [ -n "$other" ]; then echo "$other"; fail=1; fi
if [ -n "$new" ]; then echo "invariants with no verifier that are not in unverified-invariants.txt:"; echo "$new"; fail=1; fi
if [ -n "$stale" ]; then echo "remove from unverified-invariants.txt (now verified or gone):"; echo "$stale"; fail=1; fi

# A base with no spec has nothing to weaken, and ael would report every file
# deleted since then as unowned.
#
# A breaking change passes only when accepted-breaking.txt lists it, which
# puts the owner's approval in the review. A line there for a change this
# range does not make also fails, so the list cannot approve a later change:
# the next pull request empties it.
if [ -n "$base" ] && git cat-file -e "$base:.ael/kcl.mod" 2>/dev/null; then
  ael diff --base "$base" HEAD || true
  diff="$(mktemp)"
  diff_status=0
  ael diff --fail-on-breaking --json --base "$base" HEAD > "$diff" || diff_status=$?
  accepted="$(grep -v '^#' "$here/accepted-breaking.txt" | grep -v '^$' | sort -u || true)"
  breaking="$(jq -r '.breaking_changes // [] | .[] | [.kind, "\(.key.kind).\(.key.id)", (.field // empty)] | join(" ")' "$diff" | sort -u)"
  blocking="$(jq -r '.drift_findings // [] | .[] | select(.severity == "error") | "error \(.rule): \(.message)"' "$diff")"
  rm -f "$diff"
  unaccepted="$(comm -13 <(echo "$accepted") <(echo "$breaking"))"
  unmade="$(comm -23 <(echo "$accepted") <(echo "$breaking"))"
  if [ "$diff_status" != 0 ] && [ "$diff_status" != 1 ]; then echo "ael diff failed with status $diff_status"; fail=1; fi
  if [ "$diff_status" = 1 ] && [ -z "$breaking" ] && [ -z "$blocking" ]; then echo "ael diff failed the gate for a reason this script does not read"; fail=1; fi
  if [ -n "$blocking" ]; then echo "$blocking"; fail=1; fi
  if [ -n "$unaccepted" ]; then echo "breaking changes that are not in accepted-breaking.txt:"; echo "$unaccepted"; fail=1; fi
  if [ -n "$unmade" ]; then echo "remove from accepted-breaking.txt (this range does not make these changes):"; echo "$unmade"; fail=1; fi
fi
exit "$fail"
