"""Phase 4 qualification: paired TCP Wire, device revocation, and service units."""
import json
import os
from pathlib import Path
import socket
import stat
import struct
import subprocess
import sys
import tempfile

import test_wire as wire
import test_wire_isolated


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class WireClient:
    def __init__(self, family, addr):
        self.sock = socket.socket(family, socket.SOCK_STREAM)
        self.sock.settimeout(5.0)
        self.sock.connect(addr)

    def send(self, obj):
        raw = json.dumps(obj, separators=(",", ":")).encode("utf-8")
        self.sock.sendall(struct.pack("!I", len(raw)) + raw)

    def recv_exact(self, n):
        buf = bytearray()
        while len(buf) < n:
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise EOFError("socket closed")
            buf.extend(chunk)
        return bytes(buf)

    def recv(self):
        size = struct.unpack("!I", self.recv_exact(4))[0]
        return json.loads(self.recv_exact(size).decode("utf-8"))

    def exchange(self, obj):
        self.send(obj)
        return self.recv()

    def close(self):
        self.sock.close()


def TcpWireClient(host, port):
    return WireClient(socket.AF_INET, (host, port))


def UnixWireClient(path):
    return WireClient(socket.AF_UNIX, str(path))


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
    port = free_port()

    (botd_config / "config.toml").write_text(
        f"""
[server]
name = "phase4-botd"

[store]
database_url = "{db}"

[bots]
default = "chief"

[[routines]]
name = "daily-check"
bot = "chief"
prompt = "Check status"
interval_seconds = 3600
enabled = true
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
        BOTD_LISTEN_ADDR=f"127.0.0.1:{port}",
    )
    sock_path = home / "r/botd/server.sock"

    # Verify config check accepts [[routines]]
    cfg_check = run_cli(env, "config", "check")
    assert cfg_check.returncode == 0, cfg_check.stderr

    # Verify service render / install / uninstall in disposable $HOME
    mac_render = run_cli(env, "service", "render", "--platform", "macos", "--binary", str(wire.BIN))
    assert "com.odonckers.botd" in mac_render.stdout
    assert str(wire.BIN) in mac_render.stdout

    lin_render = run_cli(env, "service", "render", "--platform", "linux", "--binary", str(wire.BIN))
    assert "[Unit]" in lin_render.stdout
    assert f"ExecStart={wire.BIN} serve" in lin_render.stdout

    svc_env = dict(env, BOTD_SERVICE_NO_RELOAD="1")
    run_cli(svc_env, "service", "install", "--platform", "macos", "--binary", str(wire.BIN))
    mac_unit = home / "Library/LaunchAgents/com.odonckers.botd.plist"
    assert mac_unit.is_file(), f"missing {mac_unit}"
    assert stat.S_IMODE(mac_unit.stat().st_mode) == 0o600
    assert "com.odonckers.botd" in mac_unit.read_text()

    run_cli(svc_env, "service", "install", "--platform", "linux", "--binary", str(wire.BIN))
    lin_unit = xdg_config / "systemd/user/botd.service"
    assert lin_unit.is_file(), f"missing {lin_unit}"
    assert stat.S_IMODE(lin_unit.stat().st_mode) == 0o600
    assert f"ExecStart={wire.BIN} serve" in lin_unit.read_text()

    run_cli(svc_env, "service", "uninstall", "--platform", "macos")
    assert not mac_unit.exists()
    run_cli(svc_env, "service", "uninstall", "--platform", "linux")
    assert not lin_unit.exists()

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

    proc = wire.start(env, sock_path)
    try:
        # 1. Unauthenticated TCP hello must be rejected with unauthenticated
        unauth = TcpWireClient("127.0.0.1", port)
        try:
            unauth.send({"type": "hello", "protocol": 1, "client": "rogue"})
            err = unauth.recv()
            assert err["type"] == "error" and err["code"] == "unauthenticated", err
        finally:
            unauth.close()

        # 2. Local Unix operator creates a pairing code
        local = UnixWireClient(sock_path)
        try:
            local_hello = local.exchange({"type": "hello", "protocol": 1, "client": "local-op"})
            assert local_hello["type"] == "hello" and local_hello["role"] == "operator", local_hello
            local_log_id = local_hello["log_id"]

            pair_resp = local.exchange({
                "type": "request",
                "id": 1,
                "body": {"method": "create_pairing_code", "label": "laptop", "role": "observer"},
            })
            assert pair_resp["type"] == "response", pair_resp
            code_body = pair_resp["body"]
            assert code_body["kind"] == "pairing_code", code_body
            assert code_body["role"] == "observer", code_body
            assert code_body["addresses"] == [f"127.0.0.1:{port}"], code_body
            pairing_code = code_body["code"]

            # 3. Remote TCP client pairs with the one-time code
            pairing_client = TcpWireClient("127.0.0.1", port)
            try:
                pairing_client.send({
                    "type": "hello",
                    "protocol": 1,
                    "client": "remote-laptop",
                    "pair": {"proof": pairing_code, "name": "laptop"},
                })
                paired_hello = pairing_client.recv()
                assert paired_hello["type"] == "hello", paired_hello
                assert paired_hello["role"] == "observer", paired_hello
                assert paired_hello["log_id"] == local_log_id, paired_hello
                paired = paired_hello["paired"]
                device_name = paired["device"]
                device_token = paired["token"]
                assert device_token.startswith("bdt_") and len(device_token) == 68, paired
            finally:
                pairing_client.close()

            # 4. Reusing consumed pairing code fails
            replay_pair = TcpWireClient("127.0.0.1", port)
            try:
                replay_pair.send({
                    "type": "hello",
                    "protocol": 1,
                    "client": "replay-laptop",
                    "pair": {"proof": pairing_code, "name": "laptop-2"},
                })
                replay_err = replay_pair.recv()
                assert replay_err["type"] == "error" and replay_err["code"] == "invalid_code", replay_err
            finally:
                replay_pair.close()

            # 5. Local operator submits a task via `botd run`
            run_res = run_cli(env, "run", "--bot", "chief", "--title", "Phase 4 check", "--json", "Verify remote TCP read")
            run_data = json.loads(run_res.stdout)
            task_id = run_data["task"]

            # 6. Remote TCP client authenticates with issued device token and reads the task
            remote = TcpWireClient("127.0.0.1", port)
            try:
                remote.send({
                    "type": "hello",
                    "protocol": 1,
                    "client": "remote-laptop",
                    "token": device_token,
                })
                remote_hello = remote.recv()
                assert remote_hello["type"] == "hello", remote_hello
                assert remote_hello["log_id"] == local_log_id, remote_hello
                assert remote_hello["role"] == "observer", remote_hello

                remote.send({
                    "type": "request",
                    "id": 10,
                    "body": {"method": "read_task", "task": task_id},
                })
                task_resp = remote.recv()
                assert task_resp["type"] == "response", task_resp
                assert task_resp["body"]["task"]["summary"]["id"] == task_id, task_resp
            finally:
                remote.close()

            # 7. Local operator lists devices and sees the paired device
            list_resp = local.exchange({"type": "request", "id": 2, "body": {"method": "list_devices"}})
            assert list_resp["type"] == "response", list_resp
            devs = list_resp["body"]["devices"]
            assert len(devs) == 1 and devs[0]["device"] == device_name and not devs[0]["revoked"], list_resp

            # 8. Local operator revokes the device
            rev_resp = local.exchange({
                "type": "request",
                "id": 3,
                "body": {"method": "revoke_device", "device": device_name},
            })
            assert rev_resp["type"] == "response" and rev_resp["body"]["kind"] == "device_revoked", rev_resp

            # 9. Revoked TCP client reconnects with old token -> rejected with unauthenticated
            revoked = TcpWireClient("127.0.0.1", port)
            try:
                revoked.send({
                    "type": "hello",
                    "protocol": 1,
                    "client": "remote-laptop",
                    "token": device_token,
                })
                revoked_err = revoked.recv()
                assert revoked_err["type"] == "error" and revoked_err["code"] == "unauthenticated", revoked_err
            finally:
                revoked.close()
        finally:
            local.close()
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
    print("Phase 4 checks passed")
    os.write(int(sys.argv[2]), b"+")
