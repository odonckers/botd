"""Run python3 test_cli.py STORE_SCHEMA after building the integrated daemon and fixture."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid

import test_wire as wire
import test_wire_isolated


def run_cli(env, *args, check=True):
    return subprocess.run(
        [str(wire.BIN), *args],
        env=env,
        capture_output=True,
        text=True,
        check=check,
        timeout=10,
    )


def exercise(home, db):
    xdg_config = home / "c"
    botd_config = xdg_config / "botd"
    botd_config.mkdir(parents=True, mode=0o700)
    (botd_config / "bots").mkdir(mode=0o700)

    bot_id = wire.uid()
    standing = wire.uid()

    (botd_config / "config.toml").write_text(
        f"""
[server]
name = "cli-test-botd"

[store]
database_url = "{db}"

[bots]
default = "chief"
"""
    )
    (botd_config / "bots" / "chief.toml").write_text(
        f"""
id = "{bot_id}"
description = "Chief coordinator"
"""
    )

    env = dict(
        HOME=str(home),
        USER="tester",
        XDG_CONFIG_HOME=str(xdg_config),
        XDG_DATA_HOME=str(home / "d"),
        XDG_STATE_HOME=str(home / "s"),
        XDG_RUNTIME_DIR=str(home / "r"),
        BOTD_DATABASE_URL=db,
    )
    path = home / "r/botd/server.sock"

    # Offline CLI checks (no daemon running)
    paths_res = run_cli(env, "paths", "--json")
    paths_data = json.loads(paths_res.stdout)
    assert paths_data == dict(
        config=str(xdg_config / "botd"),
        data=str(home / "d/botd"),
        state=str(home / "s/botd"),
        runtime=str(home / "r/botd"),
        socket=str(path),
    ), paths_data

    cfg_path_res = run_cli(env, "config", "path")
    assert cfg_path_res.stdout.strip() == str(botd_config / "config.toml"), cfg_path_res.stdout

    cfg_check_res = run_cli(env, "config", "check")
    assert "1 bot(s)" in cfg_check_res.stdout, cfg_check_res.stdout

    # Register bot chief in PostgreSQL event log via fixture
    def commit(version, *events):
        subprocess.run(
            [wire.BIN.parent / "qualification/fixture", "bot:" + bot_id,
             str(version), wire.uid(), *map(json.dumps, events)],
            env=dict(env, BOTD_FIXTURE_DATABASE=db),
            check=True,
            timeout=8,
        )

    commit(
        0,
        dict(type="bot_registered", name="chief"),
        dict(type="standing_thread_opened", thread=standing, profile="local"),
    )

    proc = wire.start(env, path)
    try:
        # botd status
        status_res = run_cli(env, "status")
        assert f"botd running at {path}" in status_res.stdout, status_res.stdout

        # botd bots --json
        bots_res = run_cli(env, "bots", "--json")
        bots_data = json.loads(bots_res.stdout)
        assert len(bots_data) == 1, bots_data
        assert bots_data[0]["name"] == "chief", bots_data
        assert bots_data[0]["id"] == bot_id, bots_data
        assert bots_data[0]["standing_thread"] == standing, bots_data

        # botd run
        run_res = run_cli(env, "run", "--bot", "chief", "--title", "Phase 1 check", "Verify CLI task submission")
        task_id = run_res.stdout.strip()
        uuid.UUID(task_id)

        # botd tasks --json
        tasks_res = run_cli(env, "tasks", "--json")
        tasks_data = json.loads(tasks_res.stdout)
        assert len(tasks_data) == 1, tasks_data
        assert tasks_data[0]["id"] == task_id, tasks_data
        assert tasks_data[0]["title"] == "Phase 1 check", tasks_data
        assert tasks_data[0]["phase"] == "queued", tasks_data

        # botd task show <task-id> --json
        show_res = run_cli(env, "task", "show", task_id, "--json")
        detail = json.loads(show_res.stdout)
        assert detail["summary"]["id"] == task_id, detail
        assert detail["summary"]["title"] == "Phase 1 check", detail
        assert detail["brief"] == "Verify CLI task submission", detail

        # botd task cancel <bot-id> <task-id>
        cancel_res = run_cli(env, "task", "cancel", bot_id, task_id)
        assert cancel_res.stdout.strip() == "accepted", cancel_res.stdout

        show_after = run_cli(env, "task", "show", task_id, "--json")
        detail_after = json.loads(show_after.stdout)
        assert detail_after["outcome"] == dict(result="cancelled"), detail_after

        # botd capture --bot chief
        cap_res = run_cli(env, "capture", "--bot", "chief", "Remember to check logs")
        cap_id = cap_res.stdout.strip()
        uuid.UUID(cap_id)
    finally:
        wire.stop(proc)


if __name__ == "__main__":
    if len(sys.argv) == 2:
        schema = str(Path(sys.argv[1]).resolve(strict=True))
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "test_wire.py").symlink_to(Path(__file__).resolve())
            os.chdir(tmp)
            sys.argv[1] = schema
            status = test_wire_isolated.main()
        sys.exit(status)
    os.chdir(Path(__file__).resolve().parent)
    wire.BIN = Path(os.environ.get("BOTD_BIN", "botd")).resolve()
    wire.exercise = exercise
    wire.qualify(sys.argv[1])
    print("CLI checks passed")
    os.write(int(sys.argv[2]), b"+")
