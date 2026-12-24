"""Run the synthetic Wire fixture with a known PID 1 ancestry boundary."""
import os
from pathlib import Path
import subprocess
import sys
import time


def main():
    schema = Path(sys.argv[1]).resolve(strict=True)
    read, write = os.pipe()
    child = os.fork()
    if child:
        os.close(write)
        os.waitpid(child, 0)
        result = os.read(read, 1)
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
    result = subprocess.run([sys.executable, "live.py", schema],
                            env={"PATH": os.environ["PATH"]}, timeout=150)
    if result.returncode == 0:
        os.write(write, b"+")
    os._exit(result.returncode)


if __name__ == "__main__":
    sys.exit(main())
