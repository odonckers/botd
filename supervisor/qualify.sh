#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export INHERITED=synthetic
work=$(mktemp -d)
export START_MARKER="$work/started"
export SUPERVISOR_ROOT="$work" PEER="$work/peer"
trap 'rm -rf -- "$work"' EXIT
(cd fixture && blood build -o "$PEER")
export SUPERVISOR_GATE="$work/botd-gate"
(cd gate && blood build -o "$SUPERVISOR_GATE")
cp ./*.blood package.lock "$work/"
cp live.blood.in "$work/live.blood"
cp continuation.blood.in "$work/continuation.blood"
if [[ -n "${HEME_CORRELATED:-}" ]]; then
  test -x "$HEME_CORRELATED"
  printf 'one\n' > "$work/note.txt"
fi
if [[ -n "${HEME_LAB:-}" ]]; then
  test -x "$HEME_LAB/heme-acp"
  echo 'const WITH_HEME: bool = true' >> "$work/live.blood"
  echo "Including Heme TestLLM"
else
  echo 'const WITH_HEME: bool = false' >> "$work/live.blood"
fi
cd "$work"
blood pkg fetch
blood pkg fetch --frozen
printf "namespace supervisor\nconst WITH_RUNTIME: bool = false\n" >runtime.blood
blood test --engine native --timeout 60
if [[ -n "${HEME_SOURCE:-}" ]]; then
  test "$(git -C "$HEME_SOURCE" rev-parse HEAD)" = 88c3327acb1970b90339f2b7a55e708227a4c246
  test -z "$(git -C "$HEME_SOURCE" status --porcelain)"
  if [[ -z "${HEME_WORKER:-}" ]]; then
    bash "$HEME_SOURCE/runner/runtime/build.sh" "$work/heme"
    export HEME_WORKER="$work/heme"
  fi
  printf 'namespace supervisor\nconst WITH_RUNTIME: bool = true\n' >runtime.blood
  python3 -B - <<'PY'
import os
from pathlib import Path
import sys
import tempfile
import threading

sys.path.insert(0, os.path.join(os.environ["HEME_SOURCE"], "runner/runtime"))
from http_test import Handler, ThreadingHTTPServer, check

with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    note = Path(root, "note.txt")
    note.write_bytes(b"one\n")
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        for mode in ("cancel", "once", "reject"):
            check(os.environ["HEME_WORKER"], root, server, mode, os.getcwd())
            assert note.read_bytes() == b"one\n"
    finally:
        server.shutdown()
PY
fi
