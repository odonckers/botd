"""Run with python3 site/test-reference.py /path/to/botd from a source build."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

docs = Path(__file__).resolve().parents[1] / "docs"
binary = Path(sys.argv[1]).resolve(strict=True)
commands = (docs / "commands.md").read_text()
configuration = (docs / "configuration.md").read_text()
souls = (docs / "souls.md").read_text()


def run(*args, status=0, text=""):
    result = subprocess.run(
        [binary, *args], cwd=home, env={"HOME": home}, text=True,
        input=text, capture_output=True, timeout=10,
    )
    assert result.returncode == status, (args, result.returncode, result.stderr)
    return (result.stderr if status else result.stdout).strip()


with tempfile.TemporaryDirectory() as home:
    # Test the actual diagnostics before accepting the examples.
    error = run("-c", "schedule.missed=never", "config", "get", "schedule.missed", status=2)
    assert error and error in configuration
    output = run("-c", "schedule.missed=skip", "config", "get", "schedule.missed")
    assert output and output in commands
    assert run("config", "get", "schedule.missed").endswith("# default")

    bots = Path(run("config", "path", "config")) / "bots"
    bots.mkdir(parents=True, exist_ok=True)
    (bots / "writer.toml").write_text('instructions = "Draft articles."\n')
    assert "writer has no soul yet" in run("soul", "show", "writer", status=1)
    sample = souls.split("```markdown\n", 1)[1].split("```", 1)[0]
    run("soul", "edit", "writer", text=sample)
    error = run("soul", "edit", "writer", text="a" * 16001, status=3)
    assert error and error in souls
    assert run("soul", "show", "writer") == sample.strip()

    # Read the command tree without starting services or sending requests.
    agent = run("help", "--agent").split("## `botd`", 1)[1]
    paths = re.findall(r"^## `(botd .+?)`$", agent, re.M)
    paths.append("botd help")  # Help omits itself from the agent reference.
    assert "botd config get" in paths
    for path in paths:
        _, parent, *children = path.split()
        if f"`{path} " in commands or f"`{path}`" in commands:
            continue
        section = commands.split(f"## `botd {parent}`\n", 1)[-1].split("\n## ", 1)[0]
        assert children and re.search(r"`" + re.escape(" ".join(children)) + r"[ `]", section), path

    flags = set(re.findall(r"--[a-z][a-z-]*", agent + run("help", "--help")))
    shown = set(re.findall(r"--[a-z][a-z-]*", commands))
    assert flags == shown, flags ^ shown
    print(f"Checked {len(paths)} commands, {len(flags)} flags and local examples")
