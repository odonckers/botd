#!/usr/bin/env bash
# Publishes every workspace crate at its current version to crates.io, in
# dependency order, skipping crates already there. crates.io limits how fast
# new crates may be published, so on a failure it waits and tries again with
# what is left. Safe to rerun.
#   CARGO_REGISTRY_TOKEN=... .github/scripts/publish-crates.sh
# Run it from the release tag, as `git checkout v0.1.0`.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

agent="botd-release (https://github.com/odonckers/botd)"
wait_seconds="${PUBLISH_WAIT_SECONDS:-660}"

# Name and version of each workspace crate, one per line.
crates() {
  cargo metadata --format-version 1 --no-deps --locked \
    | jq -r '.packages[] | "\(.name) \(.version)"'
}

published() {
  curl -fsS -o /dev/null -A "$agent" "https://crates.io/api/v1/crates/$1/$2" 2> /dev/null
}

for attempt in 1 2 3 4 5 6 7 8 9 10 11 12; do
  exclude=()
  left=0
  while read -r name version; do
    if published "$name" "$version"; then
      exclude+=(--exclude "$name")
    else
      left=$((left + 1))
    fi
  done < <(crates)
  if [ "$left" -eq 0 ]; then
    echo "Every crate is on crates.io."
    exit 0
  fi
  echo "Publishing $left crates (attempt $attempt)."
  if cargo publish --workspace --locked "${exclude[@]}"; then
    exit 0
  fi
  echo "Publishing stopped. Waiting ${wait_seconds}s for crates.io's rate limit."
  sleep "$wait_seconds"
done
echo "Gave up with crates left to publish." >&2
exit 1
