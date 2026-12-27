#!/bin/sh
set -eu
cd "$(dirname "$0")"
blood check
blood test --engine vm
blood test --engine native
work=$(mktemp -d "$PWD/.blood/probe.XXXXXX")
trap 'rm -rf "$work"' EXIT
cp ./*.blood "$work/"
cp tests/probe.blood.in "$work/probe.blood"
cp tests/diagnose.blood.in "$work/diagnose.blood"
(cd "$work" && blood build probe.main --release -o probe)
if [ "${1:-}" = --python-probe ]; then
    python3 tests/python_probe.py "$work/probe"
    exit 0
fi
python3 tests/live.py "$work/probe"
if [ "$(uname -s)" = Darwin ]; then
    python3 tests/darwin.py "$work/probe"
fi
