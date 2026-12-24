"""A deterministic Unix Wire peer. No user configuration, model or service."""
import json
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
from uuid import uuid4


def read(stream):
    size, = struct.unpack(">I", stream.read(4))
    assert 0 < size <= 16777216
    return json.loads(stream.read(size))


def write(stream, **doc):
    data = json.dumps(doc).encode()
    stream.write(struct.pack(">I", len(data)) + data)
    stream.flush()


def invoke(args, rows, *, role="operator", bad_id=False):
    with tempfile.TemporaryDirectory() as root, socket.socket(socket.AF_UNIX) as s:
        path = root + "/daemon.sock"
        s.bind(path)
        s.listen()
        s.settimeout(5)
        with subprocess.Popen([binary, *args], env=dict(BOTD_CLI_SOCKET=path),
                              stdin=-3, stdout=-1, stderr=-1) as proc:
            with s.accept()[0] as conn, conn.makefile("rwb") as stream:
                conn.settimeout(5)
                assert read(stream)["type"] == "hello"
                write(stream, type="hello", protocol=1, server="test", role=role,
                      log_id=str(uuid4()), heartbeat_ms=10000)
                if role == "operator":
                    req = read(stream)
                    assert req["body"]["target"] == {"kind": "shell"}
                    write(stream, type="snapshot", subscription=1,
                          body=dict(kind="shell", threads=rows, projects=[], decisions=[]))
                    write(stream, type="response", id=9 if bad_id else 1,
                          body=dict(kind="subscribed", resumed=False))
                    if "--inspect" in args and rows:
                        assert read(stream)["body"]["method"] == "describe_server"
                        write(stream, type="response", id=2, body=dict(kind="server", profiles=[]))
                        assert read(stream)["body"] == dict(method="inspect_turn", thread=rows[0]["id"])
                        write(stream, type="error", id=3, code="unknown_method", message="private")
                out, err = proc.communicate(timeout=5)
                return proc.returncode, out, err


binary = str(Path(sys.argv[1]).resolve())
row = dict(id=str(uuid4()), title="Hudson\nHighlands", project=str(uuid4()),
           profile="local", model={"model": "fixture"}, origin="session", archived=False,
           permission_mode="approval_required", tools=[], last_activity_at=1000)
older = dict(row, id=str(uuid4()), archived=True, last_activity_at=0)
assert invoke(["sessions"], []) == (0, b"", b"no sessions\n")
code, out, err = invoke(["sessions", "--json", "--archived"], [older, row])
assert code == 0 and not err and json.loads(out) == [row, older], (code, out, err)
code, out, err = invoke(["sessions"], [older, row])
assert code == 0 and out.startswith(row["id"].encode()) and out.endswith(b"Hudson Highlands\n")
code, out, err = invoke(["sessions", "--inspect", row["id"]], [row])
assert code == 0 and json.loads(out)["recorded"]["model"] == row["model"] and b"private" not in out
for case in [dict(role="agent"), dict(bad_id=True)]:
    code, out, err = invoke(["sessions"], [row], **case)
    assert code == 1 and err and not out
