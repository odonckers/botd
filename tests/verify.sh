#!/usr/bin/env bash
# Pure-Blood verification suite for botd (run from repository root).
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo_root"

if command -v pg_config >/dev/null 2>&1; then
  pg_lib=$(pg_config --libdir)
  if [[ -n "$pg_lib" ]]; then
    export LIBRARY_PATH="$pg_lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
  fi
fi

tmp_base="/tmp"
if [[ $(uname -s) == "Darwin" && -d /private/tmp ]]; then
  tmp_base="/private/tmp"
fi
work=$(mktemp -d "$tmp_base/botd-verify.XXXXXX")
trap 'rm -rf -- "$work"' EXIT

echo "==> blood pkg fetch --frozen"
blood pkg fetch --frozen

echo "==> blood check"
blood check

echo "==> blood test --engine vm"
blood test --engine vm

echo "==> blood build daemon.main + qualification + harness_probe + direct_probe + mcp_probe binaries"
mkdir -p "$work/qualification"
blood build daemon.main -o "$work/botd"
blood build probe.main -o "$work/qualification/probe"
blood build probe.fixture -o "$work/qualification/fixture"
blood build harness_probe.main -o "$work/harness-probe"
blood build direct_probe.main -o "$work/direct-probe"
blood build mcp_probe.main -o "$work/mcp-probe"

echo "==> harness/test_harnesses.py"
HARNESS_PROBE_BIN="$work/harness-probe" python3 -B harness/test_harnesses.py

echo "==> direct/test_direct.py"
DIRECT_PROBE_BIN="$work/direct-probe" python3 -B direct/test_direct.py

echo "==> mcp/test_mcp.py"
MCP_PROBE_BIN="$work/mcp-probe" python3 -B mcp/test_mcp.py

echo "==> memory/test_memory_live.py"
BOTD_BIN="$work/botd" python3 -B memory/test_memory_live.py

echo "==> daemon/test_wire_isolated.py"
(cd daemon && umask 077 && BOTD_BIN="$work/botd" python3 -B test_wire_isolated.py "$repo_root/store/initialize.sql")

echo "==> daemon/test_tasks.py"
(cd daemon && umask 077 && BOTD_BIN="$work/botd" python3 -B test_tasks.py "$repo_root/store/initialize.sql")

echo "==> daemon/test_config.py"
(cd daemon && umask 077 && BOTD_BIN="$work/botd" python3 -B test_config.py "$repo_root/store/initialize.sql")

echo "==> daemon/test_cli.py"
(cd daemon && umask 077 && BOTD_BIN="$work/botd" python3 -B test_cli.py "$repo_root/store/initialize.sql")

echo "==> daemon/test_phase4.py"
(cd daemon && umask 077 && BOTD_BIN="$work/botd" python3 -B test_phase4.py "$repo_root/store/initialize.sql")

echo "==> all botd verification checks passed"
