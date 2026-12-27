"""Run the synthetic Wire fixture with a known PID 1 ancestry boundary."""
import os
from pathlib import Path
import select
import sys
import time


def main():
    schema = Path(sys.argv[1]).resolve(strict=True)
    read, write = os.pipe()
    child = os.fork()
    if child:
        os.close(write)
        os.waitpid(child, 0)
        result = os.read(read, 1) if select.select([read], [], [], 180)[0] else b""
        os.close(read)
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
    # Only the temporary cluster and its private synthetic peers run here.
    # In particular, no external database URL or operator home is inherited.
    os.set_inheritable(write, True)
    env = {"PATH": os.environ["PATH"]}
    if "BOTD_BIN" in os.environ:
        env["BOTD_BIN"] = os.environ["BOTD_BIN"]
    os.execve(sys.executable, [sys.executable, "test_wire.py", str(schema), str(write)], env)


if __name__ == "__main__":
    sys.exit(main())
