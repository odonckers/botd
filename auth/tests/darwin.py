"""Qualify real KERN_PROCARGS2 layouts using only children of a synthetic parent."""
import ctypes
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import tempfile
import time


def verify_layout(pid, arg, env):
    # Inspect only the owned child. Never print the kernel buffer.
    libc = ctypes.CDLL(None, use_errno=True)
    mib = (ctypes.c_int * 3)(1, 49, pid)
    buf = ctypes.create_string_buffer(os.sysconf("SC_ARG_MAX"))
    size = ctypes.c_size_t(len(buf))
    if libc.sysctl(mib, 3, buf, ctypes.byref(size), None, 0):
        raise OSError(ctypes.get_errno(), "KERN_PROCARGS2")
    raw = buf[:size.value]
    if struct.unpack_from("=i", raw)[0] != 1:
        raise AssertionError("unexpected argc")
    end = raw.index(b"\0", 4)
    start = 4 + ((end - 4 + 8) // 8) * 8
    expected = arg.encode() + b"\0"
    for key, value in env.items():
        expected += f"{key}={value}\0".encode()
    if not raw.startswith(expected, start):
        raise AssertionError("kernel did not preserve fixture argv and environment")
    if not env:
        tail = raw[start + len(expected):]
        if tail and not tail.startswith((b"\0", b"pfz=")):
            raise AssertionError("unexpected environment in empty fixture")


def exercise(probe):
    # No shell, inherited variables or actual user files. This parent must
    # reach PID 1 before any positive decision can walk its ancestry.
    for _ in range(200):
        if os.getppid() == 1:
            break
        time.sleep(.01)
    else:
        raise RuntimeError("fixture was not reparented to PID 1")
    root = Path.cwd()
    (root / "botd/processes").mkdir(parents=True, mode=0o700)
    state = {"HOME": str(root), "XDG_STATE_HOME": str(root)}
    clean = {"OTHER": "1"}
    marked = {"BOTD_AGENT": "1", "OTHER": "1"}
    for label, arg, env, allow in [
        ("visible environment", "arg", clean, True),
        ("exact argument", "BOTD_AGENT=1", clean, True),
        ("first entry marked", "arg", marked, False),
        ("empty argv zero with marker", "", marked, False),
        ("empty argv zero", "", clean, False),
        ("no environment", "arg", {}, False),
        ("aligned empty environment", "seven77", {}, False),
    ]:
        print("checking", label, flush=True)
        with subprocess.Popen([arg], executable=probe, env=env, start_new_session=True,
                              stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as child:
            try:
                if not select.select([child.stdout], [], [], 5)[0] or child.stdout.read(1) != b"R":
                    raise AssertionError("fixture did not start")
                verify_layout(child.pid, arg, env)
                answer = subprocess.run([probe, str(child.pid), str(os.geteuid())], env=state,
                                        input=b"x", capture_output=True, timeout=5, check=True)
                if answer.stdout != (b"1" if allow else b"0"):
                    raise AssertionError(label)
            finally:
                child.stdin.close()
        print("pass KERN_PROCARGS2", label, flush=True)


def run(probe):
    with tempfile.TemporaryDirectory(dir=".") as tmp:
        # The launcher exits to establish the isolated ancestry boundary.
        # A separate pipe carries completion from the surviving fixture.
        read, write = os.pipe()
        try:
            subprocess.run([sys.executable, str(Path(__file__).resolve()), probe, str(write)],
                           pass_fds=(write,), cwd=tmp, env={"HOME": str(Path(tmp).resolve())},
                           check=True, timeout=5)
        finally:
            os.close(write)
        with os.fdopen(read, "rb") as result:
            if not select.select([result], [], [], 60)[0] or result.read(1) != b"1":
                raise AssertionError("Darwin fixture failed")


if __name__ == "__main__":
    if sys.platform != "darwin":
        raise SystemExit("KERN_PROCARGS2 requires macOS")
    if len(sys.argv) == 2:
        run(str(Path(sys.argv[1]).resolve()))
    elif os.fork() == 0:
        exercise(sys.argv[1])
        os.write(int(sys.argv[2]), b"1")
