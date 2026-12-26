"""Exercise the compiled daemon with a synthetic Heme Chat server and disposable SQL."""
import ctypes
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import tempfile
import threading
import time

import test_wire as wire


def exercise(home, db):
    sys.path.insert(0, str(Path(sys.argv[4], "runner/runtime")))
    from http_test import Handler, ThreadingHTTPServer

    root = home / "project"
    root.mkdir(mode=0o700)
    (root / "note.txt").write_text("cloud lab example\n")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = dict(HOME=str(home), USER="tester", XDG_STATE_HOME=str(home / "s"),
               XDG_RUNTIME_DIR=str(home / "r"), BOTD_DATABASE_URL=db,
               BOTD_HEME_ROOT=str(root), BOTD_HEME_GATE=sys.argv[2], BOTD_HEME_BIN=sys.argv[1],
               BOTD_HEME_PORT=str(server.server_port), BOTD_HEME_MODEL="fixture-model",
               BOTD_HEME_PROFILE="fixture-profile")
    path = home / "r/botd/server.sock"
    ledger = home / "s/botd/processes"
    project = wire.uid()

    def sql(query):
        return subprocess.check_output(["psql", "-XAt", db, "-c", query], text=True).strip()

    def events():
        return [json.loads(x) for x in sql("SELECT payload FROM events ORDER BY sequence").splitlines()]

    def command(cmd, project_command=False, key=None):
        key = key or wire.uid()
        method = "project_command" if project_command else "thread_command"
        target = dict(project=project) if project_command else dict(thread=thread)
        client.request(1, method, command_id=key, command=cmd, **target)
        result = client.result(1)
        assert result["result"] == "accepted", result
        return key

    def connect():
        proc = wire.start(env, path)
        client = wire.Client(path)
        client.hello()
        return proc, client

    def until(kind):
        for _ in range(90):
            rows = events()
            for event in rows:
                if event.get("turn") == turn and event["type"] == kind:
                    return event
            time.sleep(.025)
        raise AssertionError((kind, rows, len(server.posts), proc.poll()))

    partial = env.copy()
    del partial["BOTD_HEME_PORT"]
    assert subprocess.run([wire.BIN, "serve"], env=partial, timeout=4).returncode != 0
    proc, client = connect()
    try:
        command(dict(type="create", root=str(root), title="Fixture"), True)
        modes = ["restart-exit", "restart"] if os.getenv("DISPATCH_RESTART_ONLY") == "1" else [
            "once", "interrupt", "restart-exit", "restart", "auth", "reject", "revoke"]
        for mode in modes:
            server.mode = mode if mode in ["auth", "reject"] else "once"
            server.posts = []
            thread, turn = wire.uid(), wire.uid()
            command(dict(type="create", project=project, title="Example", profile="fixture-profile",
                         model=dict(model="fixture-model"), tools=["read"], permission_mode="approval_required"))
            msg = dict(type="send_message", item=wire.uid(), turn=turn, message=dict(text="/ check the fixture"))
            sent = command(msg)
            if mode == modes[0]:
                time.sleep(.3)
                assert not server.posts and events()[-1]["type"] == "turn_queued"
                command(dict(type="trust"), True)
            if mode != "auth":
                req = until("request_opened")
                entry, = ledger.glob("*.json")
                record = json.loads(entry.read_text())
                pid = record["pid"]
                assert record["thread"] == thread and record["turn"] == turn
                assert pid == record["pgid"] == os.getpgid(pid)
                assert len(server.posts) == 1
                assert sql("SELECT kind,attempts,last_error FROM pending_effects") == "harness.start_turn|1|dispatch claimed"
                if mode == "revoke":
                    command(dict(type="untrust"), True)
                if mode in ["once", "reject"]:
                    choice = dict(type="answer_request", request=req["request"], answer=dict(kind="choose", option=mode))
                    key = command(choice)
                    command(choice, key=key)
                if mode == "interrupt":
                    command(dict(type="interrupt", turn=turn))
                if mode.startswith("restart"):
                    # A stopped orphan can receive SIGHUP and SIGCONT on Darwin.
                    # Observe only this fixture leader. Its disappearance does
                    # not establish group exit. The daemon must verify that.
                    if mode == "restart":
                        os.kill(pid, signal.SIGSTOP)
                    proc.kill()
                    proc.wait()
                    client.close()
                    if sys.platform == "linux":
                        threading.Thread(target=os.waitpid, args=(pid, 0), daemon=True).start()
                    for _ in range(100):
                        try:
                            group = os.getpgid(pid)
                        except ProcessLookupError:
                            print(mode, "leader exited before probe", flush=True)
                            break
                        assert group == record["pgid"] == pid, (mode, pid, group)
                        time.sleep(.01)
                    else:
                        print(mode, "leader present before probe", flush=True)
                        assert mode == "restart" and os.getpgid(pid) == pid
                    entry.write_text(json.dumps(dict(record, start_time="mismatch")))
                    assert subprocess.run([wire.BIN, "serve"], env=env, timeout=4).returncode != 0
                    assert entry.exists() and events()[-1]["type"] == "request_opened"
                    if mode == "restart" and sys.platform == "linux":
                        # Also reject a well-formed but different live start.
                        prefix, ticks = record["start_time"].rsplit(":", 1)
                        wrong = dict(record, start_time=f"{prefix}:{int(ticks) + 1}")
                        entry.write_text(json.dumps(wrong))
                        assert subprocess.run([wire.BIN, "serve"], env=env, timeout=4).returncode != 0
                        assert os.getpgid(pid) == pid and entry.exists()
                    entry.write_text(json.dumps(record))
                    proc, client = connect()
            until("turn_settled")
            command(msg, key=sent)
            time.sleep(.2)
            rows = [e for e in events() if e.get("turn") == turn]
            finish, = [e["outcome"]["kind"] for e in rows if e["type"] == "turn_finishing"]
            assert finish == ("completed" if mode == "once" else "interrupted"), rows
            assert len(server.posts) == (2 if mode == "once" else 1)
            assert not any("Authorization" in headers for _, headers, _ in server.posts)
            assert not sql("SELECT kind FROM pending_effects")
            assert not list(ledger.glob("*.json"))
            if mode == "reject":
                assert "cloud lab example" not in str(rows)
            if mode == "once":
                assert "cloud lab example" in server.posts[-1][2].decode()
                assert "café" in str(rows) and "雪" in str(rows)
            print(mode, finish, len(server.posts), "POSTs", flush=True)
    finally:
        client.close()
        if proc.poll() is None:
            wire.stop(proc)
        server.shutdown()
        server.server_close()


def build_and_test(heme):
    """Build the pinned components from public sources in a private scratch directory."""
    daemon = Path(__file__).resolve().parent
    lock = (daemon / "package.lock").read_text()
    pins = dict(re.findall(r'name: "([^"]+)"\s+url: "[^"]+"\s+version: "[^"]+"\s+commit: "([a-f0-9]{40})"', lock))

    def run(*args, cwd=daemon):
        subprocess.run(args, cwd=cwd, check=True)

    def source(repo, revision, target):
        run("git", "init", "-q", target)
        run("git", "fetch", "--no-tags", "--depth=1", f"https://github.com/odonckers/{repo}.git",
            revision, cwd=target)
        run("git", "checkout", "-q", "--detach", revision, cwd=target)

    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        lab = Path(tmp).resolve()
        worker = lab / "heme"
        gate = lab / "gate"
        src = lab / "heme-src"
        base = lab / "botd-src"
        source("botd", pins["supervisor"], base)
        expected = (base / "blood/supervisor/package.blood").read_text()
        for dep in ("acp", "engine"):
            assert f'name: "{dep}"' in expected and f'rev: "{pins[dep]}"' in expected
        run("blood", "build", "--dev", "-o", gate, cwd=base / "blood/supervisor/gate")
        run("git", "fetch", "--no-tags", "--depth=1", "https://github.com/odonckers/botd.git",
            pins["botd_store"], cwd=base)
        schema = lab / "initialize.sql"
        schema.write_bytes(subprocess.check_output(
            ["git", "show", pins["botd_store"] + ":blood/store/initialize.sql"], cwd=base))
        source("heme", heme, src)
        run("bash", "runner/runtime/build.sh", worker, cwd=src)
        run("blood", "pkg", "fetch")
        run("blood", "pkg", "fetch", "--frozen")
        assert (daemon / "package.lock").read_text() == lock
        run("blood", "check")
        if os.getenv("DISPATCH_RESTART_ONLY") != "1":
            for engine in ("vm", "native"):
                run("blood", "test", "--engine", engine)
        run("blood", "build", "--dev", "-o", lab / "botd")
        run(sys.executable, "-B", Path(sys.argv[0]).resolve(), worker, gate, schema, src, cwd=lab)


def main(cases=(exercise,), heme="88c3327acb1970b90339f2b7a55e708227a4c246"):
    if len(sys.argv) == 1:
        build_and_test(heme)
        return 0
    if sys.argv[1] == "--isolated":
        if sys.platform == "linux":
            # Reap orphaned fixture children even under a non-reaping container init.
            if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0):
                raise RuntimeError("cannot enable subreaper")
        sys.argv.pop(1)
        with tempfile.TemporaryDirectory(dir="/tmp") as work:
            os.chdir(work)
            for case in cases:
                wire.exercise = case
                wire.qualify(sys.argv[3])
        os.write(int(sys.argv[5]), b"+")
        return 0
    read, write = os.pipe()
    child = os.fork()
    if child:
        os.close(write)
        os.waitpid(child, 0)
        result = os.read(read, 1) if select.select([read], [], [], 180)[0] else b""
        return 0 if result == b"+" else 1
    os.close(read)
    if os.fork():
        os._exit(0)
    for _ in range(300):
        if os.getppid() == 1:
            break
        time.sleep(.01)
    else:
        os._exit(2)
    os.setsid()
    os.set_inheritable(write, True)
    args = [sys.executable, "-B", sys.argv[0], "--isolated", *sys.argv[1:], str(write)]
    os.execve(sys.executable, args, {"PATH": os.environ["PATH"], "DISPATCH_RESTART_ONLY": os.getenv("DISPATCH_RESTART_ONLY", "")})


if __name__ == "__main__":
    sys.exit(main())
