"""Use only synthetic peers with a verified PID 1 boundary and private state."""
import json
import os
from pathlib import Path
import select
import socket
import struct
import subprocess
import sys
import tempfile
import time

SCRIPT = str(Path(__file__).resolve())
EMPTY = {"empty-peer": b"observer peer-missing-environment",
         "empty-parent": b"observer parent-missing-environment"}
SERVER = "00000000-0000-4000-8000-000000000001"


def peer(mode):
    if mode != "leaf":
        if os.fork():
            return
        for _ in range(200):
            if os.getppid() == 1:
                break
            time.sleep(.01)
        else:
            os._exit(2)
        os.setsid()
        if mode in ("empty-parent", "ancestor", "clean-parent", "shared-group"):
            env = {"HOME": os.getcwd(), "OTHER": "BOTD_AGENT=1"}
            rc = subprocess.call([sys.executable, SCRIPT, "leaf"], env=env,
                                 start_new_session=mode != "shared-group", timeout=30)
            os._exit(rc)
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(30)
        conn.connect("peer")
        conn.sendall(struct.pack("iii", os.getpid(), os.getppid(), os.getpgrp()))
        conn.recv(1)


def credentials(conn):
    if sys.platform == "darwin":
        pid = conn.getsockopt(0, 2)  # SOL_LOCAL, LOCAL_PEERPID
        uid, = struct.unpack_from("I", conn.getsockopt(0, 1, 128), 4)
    else:
        pid, uid, _ = struct.unpack("iII", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
    return pid, uid


def check(proc, label, allow, request=b"x"):
    proc.stdin.write(request)
    proc.stdin.flush()
    if not select.select([proc.stdout], [], [], 5)[0]:
        raise TimeoutError(label)
    if proc.stdout.read(1) != (b"1" if allow else b"0"):
        raise AssertionError(label)
    print("pass", label)


def record(pid):
    return json.dumps(dict(pid=pid, pgid=pid, start_time="synthetic",
                           server=SERVER, program="fixture"))


def ledger_checks(proc, ledger, pid):
    entry = ledger / "leader.json"
    (ledger / "owner.lock").touch()
    (ledger / "scratch").mkdir()
    entry.write_text(record(2147483647))
    check(proc, "unrelated legacy record without thread", True)
    entry.write_text(record(pid))
    check(proc, "group revoked", False)
    entry.rename(ledger / "leader.tmp")
    check(proc, "pending entry", False)
    (ledger / "leader.tmp").unlink()
    check(proc, "restored on same connection", True)
    entry.write_text("{")
    check(proc, "malformed entry", False)
    entry.unlink()
    entry.write_text(record(2147483647))
    entry.chmod(0o666)
    check(proc, "unsafe record permissions", False)
    entry.unlink()
    entry.write_bytes(b" " * 65537)
    check(proc, "oversize record", False)
    entry.unlink()
    entry.symlink_to("owner.lock")
    check(proc, "symlink", False)
    entry.unlink()
    os.mkfifo(entry)
    check(proc, "fifo", False)
    entry.unlink()
    ledger.rename(ledger.with_name("away"))
    check(proc, "missing ledger", False)
    ledger.with_name("away").rename(ledger)
    check(proc, "daemon itself", False, b"s")
    check(proc, "recovered after errors", True)


def controls(probe):
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=".") as tmp, socket.socket(socket.AF_UNIX) as listener:
        root = Path(tmp).resolve()
        env = {"HOME": str(root), "XDG_STATE_HOME": str(root / "state")}
        ledger = root / "state/botd/processes"
        ledger.mkdir(mode=0o700, parents=True)
        listener.bind(str(Path(tmp) / "peer"))
        listener.listen()
        listener.settimeout(5)
        modes = ["marked", "ancestor", "clean-parent", "shared-group", "operator"]
        if sys.platform == "linux":
            modes.extend(EMPTY)
        for mode in modes:
            marked = mode in ("marked", "ancestor")
            child = dict(env, OTHER="text BOTD_AGENT=1", BOTD_AGENT="1" if marked else "10")
            if mode in EMPTY:
                child = {}
            subprocess.run([sys.executable, SCRIPT, mode], cwd=root, env=child, check=True)
            with listener.accept()[0] as conn:
                conn.settimeout(5)
                owned, parent, group = struct.unpack("iii", conn.recv(12, socket.MSG_WAITALL))
                pid, uid = credentials(conn)
                if (pid, uid) != (owned, os.geteuid()):
                    raise AssertionError("unexpected peer")
                with subprocess.Popen([probe, str(pid), str(uid)], env=env,
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
                    try:
                        check(proc, mode, not marked and mode not in EMPTY)
                        if mode in EMPTY:
                            result = subprocess.run([probe, str(pid), str(uid)], env=env, input=b"e",
                                                    capture_output=True, timeout=5, check=True)
                            if result.stdout != EMPTY[mode]:
                                raise AssertionError(mode + " diagnostic")
                        if mode in ("clean-parent", "shared-group"):
                            if parent <= 1 or (group == parent) != (mode == "shared-group"):
                                raise AssertionError("test process group")
                            entry = ledger / "parent.json"
                            entry.write_text(record(parent))
                            check(proc, mode + " ledger", False)
                            entry.unlink()
                        if mode == "operator":
                            ledger_checks(proc, ledger, pid)
                    finally:
                        proc.stdin.close()
                        try:
                            proc.wait(timeout=3)
                        except subprocess.TimeoutExpired:
                            proc.kill()
                            raise
                if proc.returncode:
                    raise AssertionError("probe failed")
                if mode == "operator":
                    home_ledger = root / ".local/state/botd/processes"
                    home_ledger.mkdir(mode=0o700, parents=True)
                    fallback = dict(env, XDG_STATE_HOME="relative")
                    result = subprocess.run([probe, str(pid), str(uid)], env=fallback, input=b"x",
                                            capture_output=True, timeout=5, check=True)
                    if result.stdout != b"1":
                        raise AssertionError("home fallback")
                    print("pass home fallback")
                    for label, target, account in [
                        ("wrong uid", pid, uid + 1), ("unknown uid", pid, 4294967295),
                        ("missing pid", 0, uid), ("negative pid", -1, uid), ("init", 1, uid),
                    ]:
                        result = subprocess.run([probe, str(target), str(account)], env=env,
                                                input=b"x", capture_output=True, timeout=5, check=True)
                        if result.stdout != b"0":
                            raise AssertionError(label)
                        print("pass", label)


if __name__ == "__main__":
    if sys.argv[1] in EMPTY or sys.argv[1] in ("marked", "ancestor", "operator", "clean-parent", "shared-group", "leaf"):
        peer(sys.argv[1])
    else:
        controls(str(Path(sys.argv[1]).resolve()))
