"""Run only against an isolated, freshly initialized PostgreSQL cluster."""
import fcntl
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

BIN = Path(os.environ.get("BOTD_BIN", "./botd")).resolve()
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


def revoke_during_read(path, db, ledger):
    # Stall the store head check after the peer check, then revoke before send.
    client = Client(path)
    client.hello()
    marker = ledger / "revoking.tmp"
    with subprocess.Popen(["psql", "-XqAt", "-d", db, "-v", "ON_ERROR_STOP=1"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as sql:
        def query(stmt):
            sql.stdin.write(stmt + ";\n")
            sql.stdin.flush()
            assert select.select([sql.stdout], [], [], 3)[0]
            return sql.stdout.readline().strip()

        try:
            assert query("BEGIN; LOCK TABLE events IN ACCESS EXCLUSIVE MODE; SELECT 1") == "1"
            client.request(80, "describe_server")
            for _ in range(100):
                if query("SELECT count(*) FROM pg_locks WHERE relation='events'::regclass AND NOT granted") == "1":
                    break
                time.sleep(.01)
            else:
                raise AssertionError("request did not reach store")
            marker.write_text("{")
            assert query("ROLLBACK; SELECT 1") == "1"
            assert client.stream.read(1) == b""
        finally:
            marker.unlink(missing_ok=True)
            client.close()


def exercise(home, db):
    env = dict(HOME=str(home), USER="tester", XDG_STATE_HOME=str(home / "s"),
               XDG_RUNTIME_DIR=str(home / "r"), BOTD_DATABASE_URL=db)
    path = home / "r/botd/server.sock"
    ledger = home / "s/botd/processes"
    proc = start(env, path)
    try:
        assert ledger.stat().st_mode & 0o777 == 0o700
        with (ledger / "owner.lock").open("r+") as owner:
            try:
                fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                pass
            else:
                raise AssertionError("ledger lock not held")
        other = dict(env, XDG_DATA_HOME=str(home / "other"), XDG_RUNTIME_DIR=str(home / "run2"))
        assert subprocess.run([BIN, "serve"], env=other, timeout=4).returncode != 0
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
        check.send(dict(type="future_frame"))
        check.request(61, "describe_server")
        assert check.result(61)["kind"] == "server"
        # An extension can carry request-shaped data. Skip the whole frame.
        extension = packet(dict(type="future_batch", id=62, body=dict(method="describe_server")))
        check.sock.sendall(extension[:6])
        check.sock.sendall(extension[6:] + packet(dict(type="future_frame")) +
                           packet(dict(type="request", id=63, body=dict(method="future_method"))))
        error = check.read()
        assert error["id"] == 63 and error["code"] == "unknown_method", error
        check.request(64, "describe_server")
        assert check.result(64)["kind"] == "server"
        check.send(HELLO)
        assert check.read()["code"] == "malformed"
        assert check.stream.read(1) == b""
        check.close()
        for first, code in [(dict(type="heartbeat"), "hello_required"),
                            (dict(type="future_frame"), "hello_required"),
                            (dict(HELLO, protocol=2), "version_mismatch")]:
            peer = Client(path)
            peer.send(first)
            reply = peer.read()
            assert reply["code"] == code and "log_id" not in reply, reply
            peer.close()
        for fields in [dict(target=dict(kind="shell"), after=0),
                       dict(target=dict(kind="bogus")),
                       dict(target=dict(kind="shell"), after=-1)]:
            peer = Client(path)
            peer.hello()
            peer.request(70, "subscribe", subscription=1, **fields)
            failed = peer.read()
            assert (failed["type"], failed["id"], failed["code"]) == ("error", 70, "malformed"), failed
            peer.request(71, "subscribe", subscription=1, target=dict(kind="shell"))
            snapshot = peer.read()
            assert snapshot["type"] == "snapshot" and snapshot["subscription"] == 1
            assert snapshot["body"]["kind"] == "shell"
            assert peer.result(71) == dict(kind="subscribed", resumed=False)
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
        writer.request(70, "thread_command")
        failed = writer.read()
        assert failed["id"] == 70 and failed["code"] == "malformed", failed
        writer.request(71, "describe_server")
        assert writer.result(71)["kind"] == "server"
        revoked = Client(path)
        revoked.hello()
        pending = ledger / "unknown.tmp"
        pending.write_text("{")
        try:
            control(path)
            revoked.request(1, "describe_server", role="operator")
            assert revoked.read()["code"] == "forbidden"
            revoked.close()
        finally:
            pending.unlink()
        revoke_during_read(path, db, ledger)
        project = uid()
        denied = dict(project=project, command_id=uid(), command=dict(type="trust"))
        writer.request(20, "project_command", **denied)
        rejection = writer.result(20)
        assert rejection == dict(kind="outcome", result="rejected", rejection=dict(type="not_created"))
        for index, op in enumerate(["create", "rename", "trust", "untrust"]):
            command = dict(type=op)
            if op == "create":
                command.update(title="Highlands", root=str(home))
            if op == "rename":
                command.update(title="Hudson")
            writer.request(10 + index, "project_command", project=project, command_id=uid(), command=command)
            assert writer.result(10 + index)["through"] == index + 1
        noop = dict(project=project, command_id=uid(), command=dict(type="untrust"))
        writer.request(21, "project_command", **noop)
        empty = writer.result(21)
        assert empty == dict(kind="outcome", result="accepted", events=0, through=4)
        reader.request(1, "subscribe", subscription=2, target=dict(kind="shell"))
        assert reader.read()["body"]["threads"] == []
        assert reader.result(1)["resumed"] is False
        writer.request(1, "absent")
        assert writer.read()["code"] == "unknown_method"
        thread = uid()
        create = dict(thread=thread, command_id=uid(), command=dict(
            type="create", project=project, title="Hudson", profile="local",
            model=dict(model="test"), permission_mode="approval_required"))
        forged = dict(create, command=dict(create["command"], role=dict(type="standing", bot=uid())))
        writer.request(22, "thread_command", **forged)
        assert writer.read()["code"] == "malformed"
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
        writer.request(6, "thread_command", origin=dict(author="fake@elsewhere"), **send)
        sent = writer.result(6)
        assert sent["through"] == 6, sent
        queued = reader.read()
        assert queued["previous"] == 5 and queued["subscription"] == 3
        assert queued["body"]["event"]["type"] == "turn_queued"
        assert queued["body"]["origin"]["author"].startswith("tester@")
        writer.request(23, "inspect_turn", thread=thread)
        assert writer.result(23) == dict(kind="turn_observation", thread=thread,
                                         result=dict(status="unavailable"))
        info = subprocess.check_output([BIN, "sessions", "--inspect", thread], env=env, timeout=8)
        assert b"no current negotiation evidence" in info, info
        writer.request(24, "item_output", thread=thread, item=send["command"]["item"])
        assert writer.result(24) == dict(kind="item_output")
        writer.request(25, "item_output", thread=thread, item="bad")
        assert writer.read()["code"] == "malformed"
        for client in [reader, writer, stalled]:
            client.close()
    finally:
        stop(proc)
    assert not path.exists()
    # Pre-hold each real lock separately, with no daemon or socket competing.
    for lock in (home / ".local/share/botd/server.lock", ledger / "owner.lock"):
        with lock.open("r+") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            attempt = subprocess.run([BIN, "serve"], env=env, timeout=4)
            assert attempt.returncode == 1 and not path.exists(), lock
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
        client.request(9, "project_command", **denied)
        assert client.result(9) == rejection
        client.request(10, "project_command", **noop)
        assert client.result(10) == empty
        client.close()
    finally:
        stop(proc)


    # Populate the stopped test store from the upstream v4 domain fixtures.
    def commit(stream, version, *events, foreign=False):
        subprocess.run([BIN.parent / "qualification/fixture", stream, str(version), uid(),
                        *map(json.dumps, events)], env=dict(env, BOTD_FIXTURE_DATABASE=db,
                                                         BOTD_FIXTURE_FOREIGN=str(int(foreign))),
                       check=True, timeout=8)

    golden = Path(__file__).resolve().parent.parent / "tests/golden/events-v4.json"
    events = [r["payload"] for r in json.loads(golden.read_text())]
    turn = send["command"]["turn"]
    command, tool = uid(), uid()
    opened = next(e for e in events if e["type"] == "item_recorded" and
                  e["content"]["kind"] == "command" and "outcome" not in e)
    closed = next(e for e in events if e["type"] == "item_closed" and
                  e["outcome"].get("result", {}).get("exit_code") == 0)
    completed = next(e for e in events if e["type"] == "item_closed" and
                     e["outcome"].get("result", {}).get("is_error") is False)
    commit("thread:" + thread, 2,
           dict(type="turn_starting", turn=turn, profile="local",
                model=dict(model="test"), permission_mode="approval_required"),
           dict(type="turn_running", turn=turn),
           dict(opened, turn=turn, item=command), dict(closed, turn=turn, item=command),
           dict(type="item_recorded", turn=turn, item=tool, outcome=completed["outcome"],
                content=dict(kind="tool", name="search", input={})))
    bot = uid()
    commit("bot:" + bot, 0, dict(type="bot_registered", name="chief"),
           dict(type="standing_thread_opened", thread=uid(), profile="local"))
    proc = start(env, path)
    try:
        client = Client(path)
        client.hello()
        subprocess.run([BIN.parent / "qualification/probe", path, thread, command],
                       env=env, check=True, timeout=12)
        for item, event in [(command, closed), (tool, completed)]:
            client.request(30, "item_output", thread=thread, item=item)
            assert client.result(30) == dict(kind="item_output", result=event["outcome"]["result"])
            client.request(31, "item_output", thread=uid(), item=item)
            assert client.result(31) == dict(kind="item_output")
        client.request(32, "subscribe", subscription=4, target=target)
        snapshot = client.read()["body"]
        assert closed["outcome"]["result"]["output"] not in json.dumps(snapshot)
        assert not client.result(32)["resumed"]
        task = dict(command_id=uid(), bot="chief", prompt="Synthetic request")
        client.request(33, "submit_task", **task)
        receipt = client.result(33)
        assert receipt["kind"] == "task_submitted" and receipt["bot"] == bot
        client.request(34, "submit_task", **task)
        assert client.result(34) == receipt
        client.request(35, "submit_task", **dict(task, prompt="Changed"))
        assert client.read()["code"] == "command_id_taken"
        client.request(36, "submit_task", **dict(task, command_id=send["command_id"]))
        assert client.read()["code"] == "command_id_taken"
        client.close()
    finally:
        stop(proc)

    proc = start(env, path)
    try:
        client = Client(path)
        assert client.hello()["high_water"] == 14
        client.request(37, "submit_task", **task)
        assert client.result(37) == receipt
        client.close()
    finally:
        stop(proc)


    # Mirror the restricted thread in botd-server/tests/peer_visibility.rs.
    commit("thread:" + thread, 7, dict(type="thread_renamed", title="Private peer"), foreign=True)
    commit("thread:" + thread, 8, dict(type="thread_renamed", title="Later local event"))
    proc = start(env, path)
    try:
        client = Client(path)
        client.hello()
        for method, fields in [("inspect_turn", dict(thread=thread)),
                               ("item_output", dict(thread=thread, item=command)),
                               ("thread_command", send),
                               ("subscribe", dict(subscription=1, target=target, after=5))]:
            client.request(40, method, **fields)
            assert client.read()["code"] == "forbidden"
        client.request(41, "subscribe_management", subscription=2)
        assert client.read()["body"]["threads"] == []
        assert not client.result(41)["resumed"]
        client.close()
    finally:
        stop(proc)


    # Replacing the locked inode cannot transfer ownership to a new file.
    owner = ledger / "owner.lock"
    saved = ledger / "saved"
    proc = start(env, path)
    try:
        owner.rename(saved)
        owner.touch(mode=0o600)
        assert proc.wait(timeout=4) != 0
        assert not path.exists()
    finally:
        if proc.poll() is None:
            stop(proc)
    owner.unlink()
    owner.symlink_to(saved)
    assert subprocess.run([BIN, "serve"], env=env, timeout=4).returncode != 0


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
