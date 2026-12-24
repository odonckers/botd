"""Use only a private socket in a disposable test home."""
from pathlib import Path
import socket
import subprocess
import sys
import tempfile

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as home:
    path = home + "/test.sock"
    env = dict(BOTD_CLI_SOCKET=path)
    missing = subprocess.run([binary, "bridge"], env=env, capture_output=True, timeout=4)
    assert missing.returncode == 1 and not missing.stdout and b"no botd server" in missing.stderr
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(path)
        listener.listen()
        listener.settimeout(4)
        with subprocess.Popen([binary, "bridge"], env=env, stdin=-1, stdout=-1, stderr=-1) as p:
            with listener.accept()[0] as conn:
                conn.settimeout(4)
                wire = b'\x00\x00\x00\x02{}' + bytes(range(256))
                p.stdin.write(wire)
                p.stdin.flush()
                assert conn.recv(len(wire), socket.MSG_WAITALL) == wire
                conn.sendall(wire[::-1])
            p.wait(timeout=4)
            out, err = p.communicate(timeout=4)
            assert p.returncode == 0 and out == wire[::-1] and not err, (out, err)
