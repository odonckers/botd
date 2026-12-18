#!/usr/bin/env python3
"""Checks winget manifests against the JSON schemas in microsoft/winget-cli.

    pip install jsonschema pyyaml
    .github/scripts/winget-validate.py manifests/o/odonckers/botd/0.1.0

The folder holds the version, installer and defaultLocale manifests. Each
names its ManifestType and ManifestVersion, which pick the schema.
"""
import json
import sys
import urllib.request
from pathlib import Path

import jsonschema
import yaml

SCHEMA = (
    "https://raw.githubusercontent.com/microsoft/winget-cli/master/"
    "schemas/JSON/manifests/v{v}/manifest.{kind}.{v}.json"
)


def main(folder: Path) -> int:
    files = sorted(folder.glob("*.yaml"))
    kinds = []
    failed = False
    for path in files:
        doc = yaml.safe_load(path.read_text())
        kind, ver = doc["ManifestType"], doc["ManifestVersion"]
        kinds.append(kind)
        with urllib.request.urlopen(SCHEMA.format(v=ver, kind=kind)) as r:
            schema = json.load(r)
        errors = list(jsonschema.Draft7Validator(schema).iter_errors(doc))
        for e in errors:
            print(f"{path.name}: {'/'.join(map(str, e.path))}: {e.message}")
        failed |= bool(errors)
        print(f"{path.name}: {kind} {ver}: {'FAIL' if errors else 'ok'}")
    if sorted(kinds) != ["defaultLocale", "installer", "version"]:
        print(f"expected one version, installer and defaultLocale manifest, got {kinds}")
        failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(Path(sys.argv[1])))
