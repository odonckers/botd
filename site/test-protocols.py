"""Run with Python 3.9+ and jsonschema 4.18+ from a botd checkout.
Set BOTD_TEST_BIN to a built botd path with PostgreSQL tools on PATH for the live test.
"""

import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"


def schema(path):
    return Draft202012Validator(json.loads(path.read_text()))


CLIENT = schema(ROOT / "crates/botd-protocol/schema/client-frame.json")
SERVER = schema(ROOT / "crates/botd-protocol/schema/server-frame.json")
HELLO = dict(type="hello", protocol=1, server="home", role="operator",
             heartbeat_ms=10000, log_id="0190a000-0000-7000-8000-000000000000")
ENTRY = dict(id="00000000-0000-4000-8000-000000000007", name="helper")


def receive(stream):
    size = int.from_bytes(stream.read(4), "big")
    if not 0 < size <= 16777216:
        raise AssertionError(f"Expected a Wire frame, received length {size}")
    frame = json.loads(stream.read(size).decode("utf-8"))
    CLIENT.validate(frame)
    return frame


def encoded(frame):
    return packet(json.dumps(frame).encode())


def packet(data):
    return len(data).to_bytes(4, "big") + data


def send(stream, frame):
    SERVER.validate(frame)
    stream.write(encoded(frame))


def tutorial():
    page = (DOCS / "protocols/front-end.md").read_text()
    return re.search(r"```python\n(.*?)\n```", page, re.S)[1]


class Manual(unittest.TestCase):
    @unittest.skipUnless(os.getenv("BOTD_TEST_BIN"), "requires botd and PostgreSQL tools")
    def test_daemon(self):
        binary = Path(os.environ["BOTD_TEST_BIN"]).resolve()
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            env = dict(HOME=temp, XDG_RUNTIME_DIR=temp, PATH=os.environ["PATH"], LANG="C.UTF-8")
            config = home / ".config/botd"
            (config / "bots").mkdir(parents=True)
            (config / "config.toml").write_text(
                '[server]\nname = "home"\n[hosts.local]\nautostart = false\n'
                '[profiles.claude]\nbinary = "/usr/bin/false"\n')
            for name in ("public", "private"):
                (config / f"bots/{name}.toml").write_text(
                    f'instructions = "Test fixture"\ncontact = "{name}"\n')
            script = home / "directory.py"
            script.write_text(tutorial())
            path = home / "botd/server.sock"
            with subprocess.Popen([binary, "serve"], cwd=temp, env=env) as proc:
                try:
                    deadline = time.monotonic() + 20
                    while not (home / "botd/server.json").exists():
                        self.assertIsNone(proc.poll())
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.05)
                    status = subprocess.check_output([binary, "status"], cwd=temp, env=env,
                                                     timeout=10, text=True)
                    self.assertIn(str(path), status)
                    result = subprocess.check_output([sys.executable, script, path],
                                                     cwd=temp, env=env, timeout=10, text=True)
                    page = (DOCS / "protocols/front-end.md").read_text()
                    expected = page.split("```text\n", 1)[1].split("```", 1)[0]
                    self.assertEqual(result, expected)
                finally:
                    proc.terminate()
                    proc.wait(timeout=15)

    def exercise(self, reply, expected, success=True, *, greeting=None):
        script = tutorial()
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
                    if greeting is not None:
                        stream.write(greeting if isinstance(greeting, bytes) else encoded(greeting))
                        self.assertEqual(stream.read(1), b"", "request after invalid hello")
                    else:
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
                if not success:
                    self.assertEqual(out, "")
                    self.assertNotIn("Traceback", err)
                self.assertIn(expected, out if success else err)

    def test_directory(self):
        for entries in ([], [ENTRY], [dict(ENTRY, standing_thread=None)]):
            with self.subTest(entries=entries):
                self.exercise(dict(type="response", body=dict(kind="contacts", entries=entries)),
                              f"home (operator): {len(entries)} public")

    def test_invalid_hello(self):
        for change in (dict(type="heartbeat"), dict(protocol=True), dict(protocol=2),
                       dict(role=None), dict(server=42), dict(log_id="bad"),
                       dict(heartbeat_ms=False), dict(high_water=-1)):
            with self.subTest(change=change):
                self.exercise(None, "Expected Wire v1 hello", False, greeting={**HELLO, **change})

    def test_invalid_reply_id(self):
        for value in (None, 2, True, 1.0, "1"):
            with self.subTest(value=value):
                frame = dict(type="response", id=value, body=dict(kind="contacts", entries=[]))
                self.exercise(encoded(frame), "Unexpected response ID", False)

    def test_invalid_body(self):
        for body in (None, [], {}, dict(kind="other", entries=[])):
            with self.subTest(body=body):
                frame = dict(type="response", id=1, body=body)
                self.exercise(encoded(frame), "Expected contacts", False)

    def test_invalid_contacts(self):
        for entries in (None, {}, [None], [ENTRY, None], [{}], [{"name": "helper"}],
                        [{"id": ENTRY["id"]}], [dict(ENTRY, name="person")],
                        [dict(ENTRY, id="bad")], [dict(ENTRY, standing_thread=42)],
                        [dict(ENTRY, avatar=False)]):
            with self.subTest(entries=entries):
                frame = dict(type="response", id=1, body=dict(kind="contacts", entries=entries))
                self.exercise(encoded(frame), "Invalid contacts", False)

    def test_refusal(self):
        for code in ("forbidden", "unknown_method"):
            self.exercise(dict(type="error", code=code, message="Unavailable"), code, False)

    def test_bad_frame(self):
        self.exercise(b"\x01\x00\x00\x01", "Invalid frame length", False)
        self.exercise(b"\x00\x00\x00\x02{", "Incomplete frame", False)

    def test_wire_encoding(self):
        greeting = packet(json.dumps(HELLO).encode("utf-16"))
        self.exercise(None, "Invalid frame", False, greeting=greeting)
        reply = dict(type="response", id=1, body=dict(kind="contacts", entries=[]))
        data = json.dumps(dict(reply, extra="café"), ensure_ascii=False)
        self.exercise(packet(data.encode("utf-8")), "0 public bots")
        for encoding in ("utf-16", "utf-32", "utf-16-le", "utf-32-be", "latin-1"):
            with self.subTest(encoding=encoding):
                self.exercise(packet(data.encode(encoding)), "Invalid frame", False)

    def test_invalid_json(self):
        for data in (b'{"type":', b'{}{}', b'\xff', b'[' * 1100 + b']' * 1100):
            with self.subTest(prefix=data[:10]):
                self.exercise(packet(data), "Invalid frame", False)
        for number in (float("nan"), float("inf"), float("-inf")):
            with self.subTest(number=number):
                frame = dict(type="response", id=1, extra=number,
                             body=dict(kind="contacts", entries=[]))
                self.exercise(encoded(frame), "Invalid frame", False)

    def test_invalid_frame(self):
        for frame in (None, [], 1, "hello", {}, dict(type=[]), dict(type="error"),
                      dict(type="error", code=1, message="bad"),
                      dict(type="error", code="bad", message=None),
                      dict(type="error", id=True, code="bad", message="bad")):
            with self.subTest(frame=frame):
                self.exercise(encoded(frame), "Invalid frame", False)

    def test_error_codes(self):
        catalog = (DOCS / "specs/wire/frames.md").read_text()
        table = catalog.split("### error\n", 1)[1].split("\n### ", 1)[0]
        codes = SERVER.schema["$defs"]["ErrorCode"]["oneOf"]
        self.assertCountEqual(re.findall(r"^\| `([^`]+)` \|", table, re.M),
                              [code["const"] for code in codes])

    def test_management_fields(self):
        fixture = ROOT / "crates/botd-server/tests/fixtures/form-fields.json"
        editor = (DOCS / "specs/wire/bot-editor.md").read_text()
        table = editor.split("## Coverage", 1)[1].split("## ", 1)[0]
        self.assertCountEqual(re.findall(r"^\| `([^`]+)` \|", table, re.M),
                              json.loads(fixture.read_text()).keys())

    def test_wire_examples(self):
        wire = DOCS / "specs/wire"
        catalog = (wire / "frames.md").read_text()
        for entry in CLIENT.schema["$defs"]["RequestBody"]["oneOf"]:
            self.assertIn(entry["properties"]["method"]["const"], catalog)
        for path in wire.glob("*.md"):
            for block in re.findall(r"```json\n(.*?)\n```", path.read_text(), re.S):
                for line in block.splitlines():
                    if path.name == "tcp.md" and "…" in line:
                        continue  # Abbreviated pairing material.
                    frame = json.loads(line)
                    if "type" in frame:
                        with self.subTest(page=path.name, frame=frame):
                            if not CLIENT.is_valid(frame):
                                SERVER.validate(frame)

    def test_memory(self):
        specs = DOCS / "specs"
        data = json.loads((specs / "fixtures/memory/v1/exchanges.json").read_text())
        self.assertEqual((data["version"], data["protocol"], data["priming"]),
                         (1, "0.1", "0.6-draft"))
        request = schema(specs / "priming/request.schema.json")
        answer = schema(specs / "priming/answer.schema.json")
        steps = {step["name"]: step for step in data["steps"]}
        self.assertEqual(len(steps), 24)
        cases = (specs / "priming.md").read_text()
        recall = steps["other-owner-recall"]
        example = dict(recall["expect"]["body"], policy_version="example.one-reader.v1")
        answer.validate(example)
        for title, value in (("request", recall["body"]), ("answer", example)):
            block = cases.split("## The " + title + "\n", 1)[1].split("```json", 1)[1]
            self.assertEqual(json.loads(block.split("```", 1)[0]), value)
        memory = (specs / "memory.md").read_text().split("### Reference checks", 1)[1]
        invalid = json.loads(memory.split("```json", 1)[1].split("```", 1)[0])
        self.assertEqual(invalid, steps["invalid-budget"]["body"])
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
