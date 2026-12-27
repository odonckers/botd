"""Run python3 test_config.py STORE_SCHEMA after building the integrated daemon."""
import os
from pathlib import Path
import sys
import tempfile
import uuid

import test_wire as wire
import test_wire_isolated


def exercise(home, db):
    xdg_config = home / "c"
    botd_config = xdg_config / "botd"
    path = home / "r/botd/server.sock"

    # 1. Verify bootstrap creates starter chief.toml and chief.soul.md when bots/ is absent.
    env_boot = dict(
        HOME=str(home),
        USER="tester",
        XDG_CONFIG_HOME=str(xdg_config),
        XDG_STATE_HOME=str(home / "s1"),
        XDG_DATA_HOME=str(home / "d1"),
        XDG_RUNTIME_DIR=str(home / "r"),
        BOTD_DATABASE_URL=db,
    )
    proc = wire.start(env_boot, path)
    try:
        bots_dir = botd_config / "bots"
        assert bots_dir.is_dir()
        assert (bots_dir.stat().st_mode & 0o777) == 0o700
        chief_toml = bots_dir / "chief.toml"
        chief_soul = bots_dir / "chief.soul.md"
        assert chief_toml.is_file() and chief_soul.is_file()
        assert (chief_toml.stat().st_mode & 0o777) == 0o600
        assert (chief_soul.stat().st_mode & 0o777) == 0o600

        client = wire.Client(path)
        greeting = client.hello()
        assert "high_water" not in greeting, greeting
        client.request(1, "describe_server")
        info = client.result(1)
        assert info["kind"] == "server"
        assert info["profiles"] == []
        assert info["defaults"] == dict(model=dict(model=""), permission_mode="approval_required")
        client.close()
    finally:
        wire.stop(proc)

    # 2. Write config.toml (including [store] database_url) and a second bot, then restart WITHOUT BOTD_DATABASE_URL.
    scout_id = wire.uid()
    (botd_config / "config.toml").write_text(
        f"""
[server]
name = "home-botd"

[store]
database_url = "{db}"

[threads]
profile = "local"
model = "test-model"
permission_mode = "auto_accept_edits"

[bots]
default = "chief"

[profiles.local]
harness = "acp"
model = "test-model"
"""
    )
    (botd_config / "bots" / "scout.toml").write_text(
        f"""
id = "{scout_id}"
description = "Scout bot"
model = "local/test-model"
permission_mode = "approval_required"
soul = "bots/scout.soul.md"
"""
    )
    (botd_config / "bots" / "scout.soul.md").write_text("# Scout\n")

    env_cfg = dict(
        HOME=str(home),
        USER="tester",
        XDG_CONFIG_HOME=str(xdg_config),
        XDG_STATE_HOME=str(home / "s2"),
        XDG_DATA_HOME=str(home / "d2"),
        XDG_RUNTIME_DIR=str(home / "r"),
    )
    proc = wire.start(env_cfg, path)
    try:
        client = wire.Client(path)
        client.hello()

        # describe_server reflects config.toml
        client.request(1, "describe_server")
        info = client.result(1)
        assert info["kind"] == "server"
        assert info["name"] == "home-botd", info
        assert info["default_bot"] == "chief", info
        assert info["defaults"] == dict(
            profile="local",
            model=dict(model="test-model"),
            permission_mode="auto_accept_edits",
        ), info
        assert len(info["profiles"]) == 1, info
        assert info["profiles"][0]["profile"] == "local", info
        assert info["profiles"][0]["capabilities"]["enforcement"] == "client_boundary", info

        # read_bot_settings for configured scout bot (case-insensitive UUID)
        client.request(2, "read_bot_settings", bot=scout_id.upper())
        settings_resp = client.result(2)
        assert settings_resp["kind"] == "bot_settings", settings_resp
        settings = settings_resp["settings"]
        assert settings["bot"] == scout_id, settings
        assert settings["description"] == "Scout bot", settings
        assert isinstance(settings["revision"], str) and len(settings["revision"]) > 0, settings

        # read_bot_settings for unknown bot
        client.request(3, "read_bot_settings", bot=wire.uid())
        err = client.read()
        assert (err["type"], err["id"], err["code"]) == ("error", 3, "no_such_bot"), err

        # capture for scout by name, idempotent retry
        cmd_id = wire.uid()
        client.request(4, "capture", command_id=cmd_id, text="Remember the milk", bot="scout")
        cap1 = client.result(4)
        assert cap1["kind"] == "capture_stored" and cap1["bot"] == scout_id, cap1
        uuid.UUID(cap1["capture"])
        client.request(5, "capture", command_id=cmd_id, text="Remember the milk", bot="scout")
        assert client.result(5) == cap1

        # capture without bot uses default_bot (chief)
        client.request(6, "capture", command_id=wire.uid(), text="Check budget")
        cap_default = client.result(6)
        assert cap_default["kind"] == "capture_stored" and cap_default["bot"] != scout_id, cap_default
        uuid.UUID(cap_default["capture"])

        # capture rejects unknown bot and v5 command_id
        client.request(7, "capture", command_id=wire.uid(), text="Lost", bot="missing")
        err = client.read()
        assert (err["type"], err["id"], err["code"]) == ("error", 7, "no_such_bot"), err

        client.request(8, "capture", command_id=str(uuid.uuid5(uuid.NAMESPACE_URL, "bad")), text="Bad")
        err = client.read()
        assert (err["type"], err["id"], err["code"]) == ("error", 8, "reserved_command_id"), err

        client.close()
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
    print("Config Wire checks passed")
    os.write(int(sys.argv[2]), b"+")
