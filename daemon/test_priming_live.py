#!/usr/bin/env python3
"""Live E2E integration test for automatic turn priming in botd with real memd + Postgres."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time
import uuid

REPO_ROOT = Path(__file__).resolve().parent.parent
STORE_INIT = REPO_ROOT / "store" / "initialize.sql"

BOTD_BIN = Path(os.environ.get("BOTD_BIN", "/tmp/botd-275"))
FIXTURE_BIN = Path(os.environ.get("BOTD_FIXTURE_BIN", "/tmp/botd-fixture-275"))
MEMD_BIN = Path(os.environ.get("MEMD_BIN", "/tmp/memd-live-bin"))

TOK_ALPHA = hashlib.sha256(b"botd-275-alpha-token").hexdigest()
TOK_BETA = hashlib.sha256(b"botd-275-beta-token").hexdigest()

ALPHA_SECRET = "Alpha launch code is ORION-774 for orbital telemetry"
BETA_SECRET = "Beta vault key is NEBULA-992 for orbital telemetry"


def uid() -> str:
    return str(uuid.uuid4())


def pg_libdir() -> str:
    try:
        out = subprocess.check_output(["pg_config", "--libdir"], text=True).strip()
        if out:
            return out
    except (OSError, subprocess.CalledProcessError):
        pass
    return "/opt/homebrew/lib"


def ensure_binaries():
    if not BOTD_BIN.is_file():
        env = dict(os.environ)
        env["LIBRARY_PATH"] = env.get("LIBRARY_PATH") or pg_libdir()
        subprocess.run(
            ["blood", "build", "daemon.main", "-o", str(BOTD_BIN)],
            cwd=REPO_ROOT,
            env=env,
            check=True,
        )
    if not FIXTURE_BIN.is_file():
        env = dict(os.environ)
        env["LIBRARY_PATH"] = env.get("LIBRARY_PATH") or pg_libdir()
        subprocess.run(
            ["blood", "build", "probe.fixture.main", "-o", str(FIXTURE_BIN)],
            cwd=REPO_ROOT,
            env=env,
            check=True,
        )
    if not MEMD_BIN.is_file():
        memd_dir = REPO_ROOT.parent / "memd"
        if not memd_dir.is_dir():
            memd_dir = Path("/Users/odonckers/dev/projects/botd/memd")
        subprocess.run(
            ["blood", "build", "memd.main", "-o", str(MEMD_BIN)],
            cwd=memd_dir,
            check=True,
        )


class WireClient:
    def __init__(self, sock_path: Path):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(10.0)
        self.sock.connect(str(sock_path))
        self.buf = b""

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass

    def send_frame(self, obj: dict):
        data = json.dumps(obj).encode("utf-8")
        self.sock.sendall(len(data).to_bytes(4, "big") + data)

    def recv_frame(self) -> dict:
        while len(self.buf) < 4:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError("wire closed")
            self.buf += chunk
        n = int.from_bytes(self.buf[:4], "big")
        while len(self.buf) < 4 + n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError("wire closed mid-frame")
            self.buf += chunk
        raw = self.buf[4 : 4 + n]
        self.buf = self.buf[4 + n :]
        return json.loads(raw.decode("utf-8"))

    def hello(self):
        self.send_frame({
            "type": "hello",
            "protocol": 1,
            "client": "test_priming_live",
        })
        frame = self.recv_frame()
        if frame.get("role") != "operator":
            raise RuntimeError(f"hello failed: {frame}")
        return frame

    def request(self, req_id: int, method: str, **fields) -> dict:
        self.send_frame({"type": "request", "id": req_id, "body": {"method": method, **fields}})
        while True:
            frame = self.recv_frame()
            if frame.get("type") == "response" and frame.get("id") == req_id:
                return frame["body"]
            if frame.get("type") == "error":
                raise RuntimeError(f"wire error: {frame}")


def write_fake_claude(script_path: Path, capture_file: Path):
    script = f"""#!{sys.executable}
import json, os, sys

args = sys.argv[1:]
system_prompt = ""
i = 0
while i < len(args):
    if args[i] == "--append-system-prompt" and i + 1 < len(args):
        system_prompt = args[i + 1]
        i += 2
    else:
        i += 1

line = sys.stdin.readline().strip()
record = {{"system_prompt": system_prompt, "prompt_frame": line, "args": args}}
with open({str(capture_file)!r}, "a", encoding="utf-8") as fh:
    fh.write(json.dumps(record) + "\\n")

print(json.dumps({{"type": "system", "subtype": "init", "session_id": "fake-claude-ses"}}), flush=True)
print(json.dumps({{"type": "stream_event", "event": {{"type": "content_block_delta", "delta": {{"type": "text_delta", "text": "Primed turn acknowledged."}}}}}}), flush=True)
print(json.dumps({{"type": "result", "subtype": "success", "is_error": False, "result": "Primed turn acknowledged.", "usage": {{"input_tokens": 12, "output_tokens": 6}}}}), flush=True)
"""
    script_path.write_text(script, encoding="utf-8")
    os.chmod(script_path, 0o700)


def start_postgres(pg_dir: Path, pg_sock: Path):
    pg_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    pg_sock.mkdir(mode=0o700, parents=True, exist_ok=True)
    subprocess.run(
        ["initdb", "-D", str(pg_dir), "-U", "tester", "--encoding=UTF8", "--no-locale"],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    subprocess.run(
        [
            "pg_ctl",
            "-D",
            str(pg_dir),
            "-o",
            f"-h '' -k {pg_sock}",
            "-l",
            str(pg_dir / "pg.log"),
            "start",
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    db_url = f"postgresql://tester@/botd?host={pg_sock}"
    subprocess.run(
        ["createdb", "-h", str(pg_sock), "-U", "tester", "botd"],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    subprocess.run(
        ["psql", "-X", "-v", "ON_ERROR_STOP=1", db_url, "-f", str(STORE_INIT)],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    return db_url


def stop_postgres(pg_dir: Path):
    subprocess.run(
        ["pg_ctl", "-D", str(pg_dir), "-m", "immediate", "stop"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def wait_for_socket(path: Path, proc: subprocess.Popen, label: str, timeout: float = 10.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            out, err = proc.communicate(timeout=2)
            raise RuntimeError(f"{label} exited early (rc={proc.returncode}): stdout={out!r} stderr={err!r}")
        if path.exists():
            try:
                mode = os.lstat(path).st_mode
                if stat.S_ISSOCK(mode):
                    return
            except OSError:
                pass
        time.sleep(0.05)
    raise TimeoutError(f"timed out waiting for {label} socket at {path}")


def main():
    ensure_binaries()
    # Keep tmp path short so Unix socket paths stay well under macOS 104-byte sun_path limit.
    tmp = Path(tempfile.mkdtemp(prefix="b275-", dir="/tmp")).resolve()
    pg_dir = tmp / "pg"
    pg_sock = tmp / "pgs"
    memd_proc = None
    botd_proc = None
    try:
        db_url = start_postgres(pg_dir, pg_sock)

        home = tmp / "h"
        cfg_dir = home / "cfg"
        data_dir = home / "data"
        state_dir = home / "state"
        run_dir = home / "run"
        cache_dir = home / "cache"
        project_dir = home / "proj"
        for d in (
            home,
            cfg_dir,
            data_dir,
            data_dir / "botd",
            state_dir,
            state_dir / "botd",
            state_dir / "botd" / "processes",
            run_dir,
            run_dir / "botd",
            cache_dir,
            project_dir,
        ):
            d.mkdir(mode=0o700, parents=True, exist_ok=True)
            os.chmod(d, 0o700)

        # 1. Start real memd with access policy granting alpha & beta distinct minds.
        memd_sock = run_dir / "botd-mem" / "memory.sock"
        memd_data = data_dir / "memd"
        access_file = cfg_dir / "memd-access.json"
        expires_ms = int((time.time() + 3600) * 1000)
        access_doc = {
            "version": 1,
            "grants": [
                {
                    "agent": "alpha",
                    "token_sha256": hashlib.sha256(TOK_ALPHA.encode("ascii")).hexdigest(),
                    "expires": expires_ms,
                    "calls": ["list", "read", "remember", "edit", "pin", "prime"],
                },
                {
                    "agent": "beta",
                    "token_sha256": hashlib.sha256(TOK_BETA.encode("ascii")).hexdigest(),
                    "expires": expires_ms,
                    "calls": ["list", "read", "remember", "edit", "pin", "prime"],
                },
            ],
        }
        access_file.write_text(json.dumps(access_doc), encoding="utf-8")
        os.chmod(access_file, 0o600)

        env = dict(os.environ)
        env.update({
            "HOME": str(home),
            "USER": "tester",
            "XDG_CONFIG_HOME": str(cfg_dir),
            "XDG_DATA_HOME": str(data_dir),
            "XDG_STATE_HOME": str(state_dir),
            "XDG_RUNTIME_DIR": str(run_dir),
            "XDG_CACHE_HOME": str(cache_dir),
            "BOTD_DATABASE_URL": db_url,
            "BETA_MEM_TOKEN": TOK_BETA,
        })

        memd_proc = subprocess.Popen(
            [
                str(MEMD_BIN),
                "serve",
                "--socket",
                str(memd_sock),
                "--access-file",
                str(access_file),
                "--data-dir",
                str(memd_data),
            ],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        wait_for_socket(memd_sock, memd_proc, "memd")

        # Verify `botd memory status` discovers the canonical socket automatically.
        st = subprocess.run(
            [str(BOTD_BIN), "memory", "status", "--agent", "alpha", "--json"],
            env=env,
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        )
        st_doc = json.loads(st.stdout)
        assert st_doc["reachable"] is True and st_doc["server"] == "memd", st_doc

        # Seed distinct memories into real memd for alpha and beta minds.
        r_a = subprocess.run(
            [str(BOTD_BIN), "memory", "remember", "--agent", "alpha", "--token", TOK_ALPHA, ALPHA_SECRET],
            env=env,
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        )
        uuid.UUID(r_a.stdout.strip())

        r_b = subprocess.run(
            [str(BOTD_BIN), "memory", "remember", "--agent", "beta", "--token", TOK_BETA, BETA_SECRET],
            env=env,
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        )
        uuid.UUID(r_b.stdout.strip())

        # 2. Configure botd with fake Claude harness probe + [memory] + alpha & beta bots.
        capture_file = tmp / "harness_captures.jsonl"
        fake_claude = tmp / "fake-claude"
        write_fake_claude(fake_claude, capture_file)

        botd_cfg_dir = cfg_dir / "botd"
        bots_dir = botd_cfg_dir / "bots"
        bots_dir.mkdir(mode=0o700, parents=True, exist_ok=True)

        alpha_id = uid()
        beta_id = uid()
        project_id = uid()
        alpha_thread = uid()
        beta_thread = uid()

        (botd_cfg_dir / "config.toml").write_text(
            f"""[threads]
profile = "probe"
model = "claude-sonnet-4"
permission_mode = "auto"

[memory]
socket = "{memd_sock}"
auto_prime = true
timeout_ms = 1000
standing_budget = 1500
cued_budget = 1500

[profiles.probe]
harness = "claude"
model = "claude-sonnet-4"

[profiles.probe.options]
command = "{fake_claude}"
""",
            encoding="utf-8",
        )

        (bots_dir / "alpha.toml").write_text(
            f"""id = "{alpha_id}"
description = "Alpha telemetry bot"
instructions = "Keep responses factual."
profile = "probe"
soul = "bots/alpha.soul.md"

[memory]
mind = "alpha"
token = "{TOK_ALPHA}"
""",
            encoding="utf-8",
        )
        (bots_dir / "alpha.soul.md").write_text("You are Alpha, the telemetry specialist.", encoding="utf-8")

        (bots_dir / "beta.toml").write_text(
            f"""id = "{beta_id}"
description = "Beta vault bot"
instructions = "Guard vault credentials."
profile = "probe"
soul = "bots/beta.soul.md"

[memory]
mind = "beta"
token_env = "BETA_MEM_TOKEN"
""",
            encoding="utf-8",
        )
        (bots_dir / "beta.soul.md").write_text("You are Beta, the vault custodian.", encoding="utf-8")

        # Seed trusted project + standing bot threads for alpha and beta via botd_store.commit fixture.
        def commit_stream(stream: str, expected: int, *events):
            subprocess.run(
                [str(FIXTURE_BIN), stream, str(expected), uid(), *[json.dumps(e) for e in events]],
                env=dict(env, BOTD_FIXTURE_DATABASE=db_url),
                check=True,
                timeout=10,
            )

        commit_stream(
            f"project:{project_id}",
            0,
            {"type": "project_created", "title": "Orbital", "root": str(project_dir)},
            {"type": "project_trusted"},
        )
        commit_stream(
            f"bot:{alpha_id}",
            0,
            {"type": "bot_registered", "name": "alpha"},
            {"type": "standing_thread_opened", "thread": alpha_thread, "profile": "probe"},
        )
        commit_stream(
            f"thread:{alpha_thread}",
            0,
            {
                "type": "thread_created",
                "project": project_id,
                "title": "Alpha Standing",
                "profile": "probe",
                "model": {"model": "claude-sonnet-4"},
                "permission_mode": "auto",
                "role": {"type": "standing", "bot": alpha_id},
            },
        )
        commit_stream(
            f"bot:{beta_id}",
            0,
            {"type": "bot_registered", "name": "beta"},
            {"type": "standing_thread_opened", "thread": beta_thread, "profile": "probe"},
        )
        commit_stream(
            f"thread:{beta_thread}",
            0,
            {
                "type": "thread_created",
                "project": project_id,
                "title": "Beta Standing",
                "profile": "probe",
                "model": {"model": "claude-sonnet-4"},
                "permission_mode": "auto",
                "role": {"type": "standing", "bot": beta_id},
            },
        )

        # 3. Start real botd daemon.
        botd_sock = run_dir / "botd" / "server.sock"
        botd_proc = subprocess.Popen(
            [str(BOTD_BIN), "serve"],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        wait_for_socket(botd_sock, botd_proc, "botd")

        def query_events():
            out = subprocess.check_output(
                ["psql", "-XAt", db_url, "-c", "SELECT payload FROM events ORDER BY sequence"],
                text=True,
            )
            return [json.loads(line) for line in out.splitlines() if line.strip()]

        def wait_turn_settled(turn_id: str, timeout: float = 15.0):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                evs = query_events()
                for ev in evs:
                    if ev.get("turn") == turn_id and ev.get("type") == "turn_settled":
                        return [e for e in evs if e.get("turn") == turn_id]
                time.sleep(0.05)
            raise AssertionError(f"turn {turn_id} did not settle; events={query_events()}")

        client = WireClient(botd_sock)
        try:
            client.hello()

            # Check (a) & (b): Turn for Bot A (alpha) receives alpha's memory from real memd, NEVER beta's.
            turn_alpha = uid()
            res_a = client.request(
                1,
                "thread_command",
                thread=alpha_thread,
                command_id=uid(),
                command={
                    "type": "send_message",
                    "turn": turn_alpha,
                    "item": uid(),
                    "message": {"text": "What is our orbital telemetry code?"},
                },
            )
            assert res_a["result"] == "accepted", res_a
            alpha_events = wait_turn_settled(turn_alpha)
            alpha_primed_evs = [e for e in alpha_events if e["type"] == "turn_primed"]
            assert len(alpha_primed_evs) == 1, alpha_events
            p_alpha = alpha_primed_evs[0]["priming"]
            assert p_alpha["degraded"] is False, p_alpha
            assert p_alpha["item_count"] >= 1, p_alpha
            assert p_alpha["decision_id"] != "" and p_alpha["context_hash"] != "", p_alpha
            assert p_alpha["warning"] == "", p_alpha

            # Check (b): Turn for Bot B (beta) receives beta's memory via token_env, NEVER alpha's.
            turn_beta = uid()
            res_b = client.request(
                2,
                "thread_command",
                thread=beta_thread,
                command_id=uid(),
                command={
                    "type": "send_message",
                    "turn": turn_beta,
                    "item": uid(),
                    "message": {"text": "What is our orbital telemetry key?"},
                },
            )
            assert res_b["result"] == "accepted", res_b
            beta_events = wait_turn_settled(turn_beta)
            beta_primed_evs = [e for e in beta_events if e["type"] == "turn_primed"]
            assert len(beta_primed_evs) == 1, beta_events
            p_beta = beta_primed_evs[0]["priming"]
            assert p_beta["degraded"] is False, p_beta
            assert p_beta["item_count"] >= 1, p_beta

            captures = [json.loads(line) for line in capture_file.read_text().splitlines() if line.strip()]
            assert len(captures) == 2, captures

            sp_alpha = captures[0]["system_prompt"]
            assert "You are Alpha, the telemetry specialist." in sp_alpha, sp_alpha
            assert "<primed_memory>" in sp_alpha and "</primed_memory>" in sp_alpha, sp_alpha
            assert "<memories " in sp_alpha, sp_alpha
            assert "- <memories" not in sp_alpha, sp_alpha
            assert "ORION-774" in sp_alpha, sp_alpha
            assert "NEBULA-992" not in sp_alpha, f"mind isolation violated! alpha saw beta: {sp_alpha}"

            sp_beta = captures[1]["system_prompt"]
            assert "You are Beta, the vault custodian." in sp_beta, sp_beta
            assert "<primed_memory>" in sp_beta and "</primed_memory>" in sp_beta, sp_beta
            assert "- <memories" not in sp_beta, sp_beta
            assert "NEBULA-992" in sp_beta, sp_beta
            assert "ORION-774" not in sp_beta, f"mind isolation violated! beta saw alpha: {sp_beta}"

            # Check (c): Stop real memd -> turn STILL succeeds cleanly with degraded warning & soul intact.
            memd_proc.terminate()
            memd_proc.wait(timeout=5)
            memd_proc = None

            turn_offline = uid()
            res_off = client.request(
                3,
                "thread_command",
                thread=alpha_thread,
                command_id=uid(),
                command={
                    "type": "send_message",
                    "turn": turn_offline,
                    "item": uid(),
                    "message": {"text": "Check orbital telemetry while memory is offline"},
                },
            )
            assert res_off["result"] == "accepted", res_off
            off_events = wait_turn_settled(turn_offline)
            off_finish = [e for e in off_events if e["type"] == "turn_finishing"][0]
            assert off_finish["outcome"]["kind"] == "completed", off_events
            off_primed_evs = [e for e in off_events if e["type"] == "turn_primed"]
            assert len(off_primed_evs) == 1, off_events
            p_off = off_primed_evs[0]["priming"]
            assert p_off["degraded"] is True, p_off
            assert p_off["degraded_code"] == "unavailable", p_off
            assert p_off["item_count"] == 0, p_off
            assert p_off["warning"] != "", p_off

            captures = [json.loads(line) for line in capture_file.read_text().splitlines() if line.strip()]
            assert len(captures) == 3, captures
            sp_off = captures[2]["system_prompt"]
            assert "You are Alpha, the telemetry specialist." in sp_off, sp_off
            assert "<primed_memory>" not in sp_off, sp_off
        finally:
            client.close()

        print(
            "priming live E2E test: PASS "
            "(real memd + real botd + Postgres: primed system_prompt, per-bot mind isolation, offline fail-open + turn_primed fact)"
        )
    finally:
        if botd_proc is not None and botd_proc.poll() is None:
            botd_proc.terminate()
            try:
                botd_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                botd_proc.kill()
        if memd_proc is not None and memd_proc.poll() is None:
            memd_proc.terminate()
            try:
                memd_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                memd_proc.kill()
        stop_postgres(pg_dir)
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
