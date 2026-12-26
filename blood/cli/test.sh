#!/bin/sh
# Blood 0.0.22. Pass a matching Rust botd binary to compare inspection reports.
set -eu
if [ "$#" -gt 0 ]; then
  case "$1" in /*) ;; *) set -- "$PWD/$1" ;; esac
fi
cd "$(dirname "$0")"
blood pkg fetch
blood check
blood test --engine vm
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/cli" "$work/probe"
cp ./*.blood "$work/cli/"
sed "/toolchain:/d" package.blood > "$work/cli/package.blood"
cp probe.blood.in "$work/probe/main.blood"
echo 'Workspace { toolchain: "0.0.22", members: ["cli", "probe"] }' > "$work/workspace.blood"
cat > "$work/probe/package.blood" <<'MANIFEST'
Package {
    ffi: .Some { value: Ffi {} }
    name: "cli_probe"
    entry: "cli_probe.main"
    deps: [Dep { name: "botd_cli", source: .Path { path: "../cli" }, allow_ffi: true, caps: [.Stdio, .Clock] }]
}
MANIFEST
(cd "$work/probe" && blood pkg lock && blood check && blood build -o ./probe)
python3 -B bridge_test.py "$work/probe/probe"
python3 -B sessions_test.py "$work/probe/probe" "$@"
