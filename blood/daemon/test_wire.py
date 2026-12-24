"""Run only against an isolated, freshly initialized PostgreSQL cluster."""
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
import uuid

BIN = Path("./botd").resolve()
HELLO = dict(type="hello", protocol=1, client="Wire test")


def uid():
    return str(uuid.uuid4())


def packet(doc):
    data = json.dumps(doc).encode()
    return struct.pack(">I", len(data)) + data


class Client:
    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(4)
        self.sock.connect(str(path))
        self.stream = self.sock.makefile("rb")

    def send(self, doc):
        self.sock.sendall(packet(doc))

    def read(self):
        header = self.stream.read(4)
        assert len(header) == 4, "unexpected disconnect"
        length, = struct.unpack(">I", header)
        assert 0 < length <= 16777216
        return json.loads(self.stream.read(length))

    def hello(self):
        raw = packet(HELLO)
        self.sock.sendall(raw[:3])
        self.sock.sendall(raw[3:])
        doc = self.read()
        assert doc.get("role") == "operator", doc
        return doc

    def request(self, ident, method, **fields):
        self.send(dict(type="request", id=ident, body=dict(method=method, **fields)))

    def result(self, ident):
        doc = self.read()
        assert doc.get("id") == ident and doc["type"] == "response", doc
        return doc["body"]

    def close(self):
        self.stream.close()
        self.sock.close()


def control(path):
    peer = Client(path)
    peer.send(HELLO)
    reply = peer.read()
    assert reply["code"] == "forbidden" and "log_id" not in reply, reply
    assert peer.stream.read(1) == b""
    peer.close()


def start(env, path):
    proc = subprocess.Popen([BIN, "serve"], env=env)
    for _ in range(200):
        assert proc.poll() is None
        try:
            Client(path).close()
            return proc
        except OSError:
            time.sleep(.025)
    proc.terminate()
    proc.wait()
    raise TimeoutError("socket")


def stop(proc):
    proc.terminate()
    assert proc.wait(timeout=5) == 0


def exercise(home, db):
    env = dict(HOME=str(home), USER="tester", XDG_STATE_HOME=str(home / "s"),
               XDG_RUNTIME_DIR=str(home / "r"), BOTD_DATABASE_URL=db)
    path = home / "r/botd/server.sock"
    proc = start(env, path)
    try:
        assert path.stat().st_mode & 0o777 == 0o600
        assert subprocess.run([BIN, "serve"], env=env, timeout=4).returncode != 0
        subprocess.run([sys.executable, __file__, "marked", str(path)],
                       env=dict(env, BOTD_AGENT="1"), check=True, timeout=6)
        # Positive controls before attributing pre-hello failures to parsing.
        subprocess.run([BIN, "status"], env=env, check=True, timeout=6)
        with subprocess.Popen([BIN, "bridge"], env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as bridge:
            bridge.stdin.write(packet(HELLO))
            bridge.stdin.flush()
            assert select.select([bridge.stdout], [], [], 5)[0]
            size, = struct.unpack(">I", bridge.stdout.read(4))
            assert json.loads(bridge.stdout.read(size))["role"] == "operator"
            bridge.stdin.close()
            assert bridge.wait(timeout=5) == 0
        check = Client(path)
        check.hello()
        check.close()
        for first, code in [(dict(type="heartbeat"), "hello_required"),
                            (dict(HELLO, protocol=2), "version_mismatch")]:
            peer = Client(path)
            peer.send(first)
            reply = peer.read()
            assert reply["code"] == code and "log_id" not in reply, reply
            peer.close()
        stalled = Client(path)
        stalled.sock.sendall(b"\0\0")
        oversized = Client(path)
        oversized.sock.sendall(struct.pack(">I", 16777217))
        assert oversized.stream.read(1) == b""
        oversized.close()
        subprocess.run([BIN, "status"], env=env, check=True, timeout=6)
        reader, writer = Client(path), Client(path)
        greeting = reader.hello()
        assert writer.hello() == greeting and "high_water" not in greeting
        project = uid()
        for index, op in enumerate(["create", "rename", "trust", "untrust"]):
            command = dict(type=op)
            if op == "create":
                command.update(title="Highlands", root=str(home))
            if op == "rename":
                command.update(title="Hudson")
            writer.request(10 + index, "project_command", project=project, command_id=uid(), command=command)
            assert writer.result(10 + index)["through"] == index + 1
        reader.request(1, "subscribe", subscription=2, target=dict(kind="shell"))
        assert reader.read()["body"]["threads"] == []
        assert reader.result(1)["resumed"] is False
        writer.request(1, "absent")
        assert writer.read()["code"] == "unknown_method"
        thread = uid()
        create = dict(thread=thread, command_id=uid(), command=dict(
            type="create", project=project, title="Hudson", profile="local",
            model=dict(model="test"), permission_mode="approval_required"))
        writer.request(2, "thread_command", **create)
        accepted = writer.result(2)
        assert accepted["through"] == 5 and accepted["events"] == 1
        subprocess.run([BIN.parent / "qualification/probe", path, thread], env=env, check=True, timeout=10)
        sessions = subprocess.check_output([BIN, "sessions", "--json"], env=env, timeout=8)
        assert [row["id"] for row in json.loads(sessions)] == [thread]
        event = reader.read()
        assert event["sequence"] == 5 and event["body"]["kind"] == "shell"
        writer.request(3, "thread_command", **create)
        assert writer.result(3) == accepted
        writer.request(4, "thread_command", **dict(create, thread=uid()))
        assert writer.read()["code"] == "command_id_taken"
        writer.request(5, "thread_command", **dict(create, command_id=str(uuid.uuid5(uuid.NAMESPACE_URL, "test"))))
        assert writer.read()["code"] == "reserved_command_id"
        target = dict(kind="thread", thread=thread)
        reader.request(2, "subscribe", subscription=3, target=target)
        assert reader.read()["body"]["kind"] == "thread"
        assert reader.result(2)["resumed"] is False
        reader.send(dict(type="credit", subscription=3, frames=64))
        reader.request(3, "unsubscribe", subscription=2)
        assert reader.result(3)["kind"] == "unsubscribed"
        send = dict(thread=thread, command_id=uid(), command=dict(
            type="send_message", turn=uid(), item=uid(), message=dict(text="Highlands")))
        writer.request(6, "thread_command", **send)
        sent = writer.result(6)
        assert sent["through"] == 6, sent
        queued = reader.read()
        assert queued["previous"] == 5 and queued["subscription"] == 3
        assert queued["body"]["event"]["type"] == "turn_queued"
        for client in [reader, writer, stalled]:
            client.close()
    finally:
        stop(proc)
    assert not path.exists()
    proc = start(env, path)
    try:
        client = Client(path)
        hello = client.hello()
        assert hello["log_id"] == greeting["log_id"] and hello["high_water"] == 6
        client.request(7, "subscribe", subscription=3, target=target, after=5)
        assert client.read() == queued
        assert client.result(7)["resumed"] is True
        client.request(8, "thread_command", **send)
        assert client.result(8) == sent
        client.close()
    finally:
        stop(proc)


def qualify(schema):
    with tempfile.TemporaryDirectory(dir=".") as tmp:
        home = Path(tmp).resolve()
        pg = home / "pg"
        env = dict(HOME=str(home), PATH=os.environ["PATH"], PGHOST=str(home),
                   PGDATABASE="postgres", LC_ALL="C")

        def run(*args):
            subprocess.run(args, check=True, env=env, stdout=subprocess.DEVNULL, timeout=30)

        run("initdb", "-D", pg, "-A", "trust", "--no-locale", "-E", "UTF8")
        run("pg_ctl", "-D", pg, "-l", home / "postgres.log", "-o",
            f"-k '{home}' -c listen_addresses='' -c unix_socket_permissions=0700", "start")
        try:
            run("psql", "-X", "-v", "ON_ERROR_STOP=1", "-c",
                "CREATE ROLE writer LOGIN NOSUPERUSER;"
                "REVOKE EXECUTE ON FUNCTION pg_try_advisory_lock(integer,integer),"
                "pg_try_advisory_xact_lock(integer,integer) FROM PUBLIC;"
                "GRANT CREATE ON SCHEMA public TO writer")
            run("psql", "-X", "-U", "writer", "-v", "ON_ERROR_STOP=1", "-f", schema)
            exercise(home, f"host='{home}' dbname=postgres user=writer")
        finally:
            run("pg_ctl", "-D", pg, "-m", "fast", "stop")



if __name__ == "__main__":
    if sys.argv[1] == "marked":
        control(sys.argv[2])
    else:
        qualify(sys.argv[1])
        print("Wire live checks passed")
        if len(sys.argv) == 3:
            os.write(int(sys.argv[2]), b"+")
