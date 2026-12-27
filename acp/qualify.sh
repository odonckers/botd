#!/usr/bin/env bash
# Optional HEME_LAB points to a staged, trusted TestLLM fixture.
set -euo pipefail
cd "$(dirname "$0")"
export ACP_ROOT="$PWD" ACP_PYTHON="$(command -v python3)" BOTD_TEST_SENTINEL=synthetic
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
cp ./*.blood "$lab/"
cp live.blood.in "$lab/live.blood"
if [[ -n "${HEME_LAB:-}" ]]; then
  test -x "$HEME_LAB/heme-acp"
  cp heme.blood.in "$lab/heme.blood"
fi
cd "$lab"
blood check
blood test --engine vm -k protocol
blood test --engine native --timeout 45
