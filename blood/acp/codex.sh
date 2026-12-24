#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
rev=17f365649b0fdda2a473268d67d3b62ad8539430
git init -q "$lab/ref"
git -C "$lab/ref" fetch --depth=1 https://github.com/agentclientprotocol/codex-acp "$rev"
git -C "$lab/ref" show "$rev:src/__tests__/scenarios/data/baseline/plain/command-approval.jsonl" >"$lab/command-approval.jsonl"
cp ./*.blood test_codex_peer.py "$lab/"
cp codex.blood.in "$lab/codex.blood"
export ACP_PYTHON="$(command -v python3)" ACP_CASE="$lab"
cd "$lab"
blood test --engine native -k 'native codex-acp' --timeout 15
