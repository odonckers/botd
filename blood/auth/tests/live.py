"""Exercise only our synthetic peers. Never walk the invoking shell's ancestry."""
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time


def peer():
    if os.fork():
        return
    for _ in range(200):
        if os.getppid() == 1:
            break
        time.sleep(.01)
    else:
        os._exit(2)
    os.setsid()
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(30)
        conn.connect("peer")
        conn.sendall(struct.pack("i", os.getpid()))
        conn.recv(1)
    os._exit(0)


def controls(probe):
    with tempfile.TemporaryDirectory(dir=".") as tmp, socket.socket(socket.AF_UNIX) as listener:
        root = Path(tmp).resolve()
        env = {"HOME": str(root), "XDG_STATE_HOME": str(root / "state")}
        ledger = root / "state/botd/processes"
        ledger.mkdir(mode=0o700, parents=True)
        listener.bind(str(Path(tmp) / "peer"))
        listener.listen()
        listener.settimeout(5)
        for marked in (True, False):
            child = dict(env, OTHER="text BOTD_AGENT=1", BOTD_AGENT="1" if marked else "10")
            subprocess.run([sys.executable, str(Path(__file__).resolve()), "peer"],
                           cwd=root, env=child, check=True)
            with listener.accept()[0] as conn:
                conn.settimeout(5)
                owned, = struct.unpack("i", conn.recv(4))
                if sys.platform == "darwin":
                    pid = conn.getsockopt(0, 2)  # SOL_LOCAL, LOCAL_PEERPID
                    uid, = struct.unpack_from("I", conn.getsockopt(0, 1, 128), 4)
                else:
                    pid, uid, _ = struct.unpack("iII", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                assert (pid, uid) == (owned, os.geteuid())

                def check(label, allow, account=uid, target=pid):
                    status = subprocess.run([probe, str(target), str(account)], env=env, timeout=5).returncode
                    if status != int(not allow):
                        raise AssertionError((label, status))
                    print("pass", label)

                if marked:
                    check("marked", False)
                    continue
                check("operator", True)
                check("wrong uid", False, uid + 1)
                check("missing pid", False, target=0)
                record = ledger / "entry.json"
                record.write_text(json.dumps(dict(pid=pid, pgid=pid, start_time="synthetic",
                    server="00000000-0000-4000-8000-000000000001", program="fixture")))
                check("ledger", False)
                record.unlink()
                check("cleared", True)


if __name__ == "__main__":
    if sys.argv[1] == "peer":
        peer()
    else:
        controls(str(Path(sys.argv[1]).resolve()))
