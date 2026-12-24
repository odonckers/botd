"""Run with Python 3.9+ and jsonschema 4.18+ from a botd checkout."""

import json
import re
import socket
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"


def schema(path):
    return Draft202012Validator(json.loads(path.read_text()))


CLIENT = schema(ROOT / "crates/botd-protocol/schema/client-frame.json")
SERVER = schema(ROOT / "crates/botd-protocol/schema/server-frame.json")
HELLO = dict(type="hello", protocol=1, server="home", role="observer",
             heartbeat_ms=10000, log_id="0190a000-0000-7000-8000-000000000000")
ENTRY = dict(id="00000000-0000-4000-8000-000000000007", name="helper")


def receive(stream):
    size = int.from_bytes(stream.read(4), "big")
    if not 0 < size <= 16777216:
        raise AssertionError(f"Expected a Wire frame, received length {size}")
    frame = json.loads(stream.read(size))
    CLIENT.validate(frame)
    return frame


def send(stream, frame):
    SERVER.validate(frame)
    data = json.dumps(frame).encode()
    stream.write(len(data).to_bytes(4, "big") + data)


class Manual(unittest.TestCase):
    def exercise(self, reply, expected, success=True):
        page = (DOCS / "protocols/front-end.md").read_text()
        script = re.search(r"```python\n(.*?)\n```", page, re.S)[1]
        with tempfile.TemporaryDirectory() as temp, socket.socket(socket.AF_UNIX) as server:
            path = temp + "/server.sock"
            server.bind(path)
            server.listen()
            server.settimeout(3)
            with subprocess.Popen([sys.executable, "-c", script, path], cwd=temp,
                                  env={"XDG_RUNTIME_DIR": temp, "HOME": temp},
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  text=True) as proc:
                with server.accept()[0] as conn, conn.makefile("rwb", buffering=0) as stream:
                    conn.settimeout(3)
                    hello = receive(stream)
                    self.assertEqual((hello["type"], hello["protocol"]), ("hello", 1))
                    send(stream, HELLO)
                    request = receive(stream)
                    self.assertEqual(request["body"], {"method": "list_contacts"})
                    send(stream, {"type": "heartbeat"})
                    self.assertEqual(receive(stream), {"type": "heartbeat"})
                    if isinstance(reply, bytes):
                        stream.write(reply)
                    else:
                        send(stream, dict(id=request["id"], **reply))
                out, err = proc.communicate(timeout=5)
                self.assertEqual(proc.returncode == 0, success, (out, err))
                self.assertIn(expected, out if success else err)

    def test_directory(self):
        for entries in ([], [ENTRY]):
            with self.subTest(entries=entries):
                self.exercise(dict(type="response", body=dict(kind="contacts", entries=entries)),
                              f"home (observer): {len(entries)} public")

    def test_refusal(self):
        for code in ("forbidden", "unknown_method"):
            self.exercise(dict(type="error", code=code, message="Unavailable"), code, False)

    def test_bad_frame(self):
        self.exercise(b"\x01\x00\x00\x01", "Invalid frame length", False)
        self.exercise(b"\x00\x00\x00\x02{", "Incomplete frame", False)

    def test_memory(self):
        specs = DOCS / "specs"
        data = json.loads((specs / "fixtures/memory/v1/exchanges.json").read_text())
        self.assertEqual((data["version"], data["protocol"], data["priming"]),
                         (1, "0.1", "0.6-draft"))
        request = schema(specs / "priming/request.schema.json")
        answer = schema(specs / "priming/answer.schema.json")
        steps = {step["name"]: step for step in data["steps"]}
        self.assertEqual(len(steps), 24)
        for name in ("recall", "no-budget", "other-owner-recall"):
            request.validate(steps[name]["body"])
            answer.validate(steps[name]["expect"]["body"])
        self.assertFalse(request.is_valid(steps["invalid-budget"]["body"]))
        for name, status, code in (("invalid-budget", 400, "bad_request"),
                                   ("no-token", 403, "forbidden"),
                                   ("other-owner-read", 404, "not_found"),
                                   ("revoked-write", 403, "forbidden")):
            reply = steps[name]["expect"]
            self.assertEqual((reply["status"], reply["body"]["error"]["code"]), (status, code))


if __name__ == "__main__":
    unittest.main()
