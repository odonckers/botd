#!/usr/bin/env bash
# Exercise Docker's own ignore semantics on synthetic files only.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/input"
cp .dockerignore "$tmp/input/"
allowed=(Cargo.toml Cargo.lock rust-toolchain.toml crates/botd/Cargo.toml
  crates/botd/src/main.rs crates/botd/src/runtime/worker.rs crates/botd-store/benches/commit.rs
  crates/botd-harness-pi/src/tools_extension.mjs docker/entrypoint.sh
  dist/amd64/botd dist/arm64/botd man/man1/botd.1)
excluded=(.env .codex/auth.json .git/config docker/.env docker/data/db
  docker/projects/local.rs docker/home/.codex/auth.json .ssh/id_ed25519
  crates/botd/.env crates/botd/src/auth.json dist/amd64/auth.json)
for file in "${allowed[@]}" "${excluded[@]}"; do
    mkdir -p "$tmp/input/$(dirname "$file")"
    printf 'fixture\n' > "$tmp/input/$file"
done
docker build --network none --output "type=local,dest=$tmp/output" -f - "$tmp/input" <<'DOCKER'
FROM scratch
COPY . /
DOCKER
for file in "${allowed[@]}"; do
    [[ -f "$tmp/output/$file" ]] || { echo "missing build input $file" >&2; exit 1; }
done
for file in "${excluded[@]}"; do
    [[ ! -e "$tmp/output/$file" ]] || { echo "unexpected build input $file" >&2; exit 1; }
done
