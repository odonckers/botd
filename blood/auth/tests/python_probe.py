"""Category-only diagnostics for synthetic Python clients and their Blood children."""
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time

ROLES = {"operator", "observer", "agent"}
DETAILS = {"identity", "parent-identity", "fixture-boundary", "ledger-error",
           "ledger-match", "unstable", "clear"}
DETAILS.update(f"{source}-{reason}" for source in ("peer", "parent") for reason in
               ("marker", "argument-boundary", "missing-environment", "truncated-environment",
                "argument-limit", "environment-read"))


def inspect(probe, pid, env):
    response = subprocess.run([probe, str(pid), str(os.geteuid())], env=env,
                              input=b"ex", capture_output=True, check=True, timeout=4).stdout
    role, reason = response[:-1].decode("ascii").split()
    if role not in ROLES or reason not in DETAILS:
        raise ValueError
    if response[-1:] != (b"1" if role == "operator" else b"0"):
        raise AssertionError
    return role, reason


def fixture(probe):
    if os.fork():
        return
    for _ in range(300):
        if os.getppid() == 1:
            break
        time.sleep(.01)
    else:
        os._exit(2)
    root = Path.cwd()
    home = {"HOME": str(root)}
    xdg = dict(home, XDG_STATE_HOME=str(root / "state"))
    for state in (root / ".local/state", root / "state"):
        (state / "botd/processes").mkdir(mode=0o700, parents=True)
    for env in (home, xdg):
        print(*inspect(probe, os.getpid(), env), flush=True)
    for child_env in (home, dict(home, BOTD_AGENT="1")):
        with subprocess.Popen([probe], env=child_env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
            try:
                if not select.select([child.stdout], [], [], 4)[0] or child.stdout.read(1) != b"R":
                    raise RuntimeError
                for env in (home, xdg):
                    print(*inspect(probe, child.pid, env), flush=True)
            finally:
                child.stdin.close()
    print("complete", flush=True)


def run(label, executable, probe):
    with tempfile.TemporaryDirectory(dir=".") as tmp:
        # Only fixed labels leave this driver, including on a spawn failure.
        result = subprocess.run([executable, "-I", "-S", str(Path(__file__).resolve()),
                                 "--fixture", probe], cwd=tmp, env={"HOME": str(Path(tmp).resolve())},
                                capture_output=True, check=True, timeout=40)
        rows = result.stdout.decode("ascii").splitlines()
        if len(rows) != 7 or rows[-1] != "complete":
            raise RuntimeError
        for index, row in enumerate(rows[:-1]):
            role, detail = row.split()
            if role not in ROLES or detail not in DETAILS:
                raise ValueError
            peer = ("python", "blood-child", "marked-child")[index // 2]
            state = ("home", "xdg")[index % 2]
            print(label, peer, state, role, detail, flush=True)
            if peer == "marked-child" and role == "operator":
                raise AssertionError
            if index % 2 and rows[index - 1] != row:
                raise AssertionError


if __name__ == "__main__":
    if sys.argv[1] == "--fixture":
        fixture(sys.argv[2])
    else:
        failed = False
        interpreters = [("system", "/usr/bin/python3"), ("selected", sys.executable)]
        for label, executable in interpreters:
            try:
                run(label, executable, str(Path(sys.argv[1]).resolve()))
            except Exception:
                print(label, "fixture-error", flush=True)
                failed = True
        sys.exit(int(failed))
