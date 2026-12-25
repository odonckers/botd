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


def invoke(args, rows, *, role="operator", bad_id=False, decisions=(),
           describe=None, inspect=None, reference=False, malformed=False):
    with tempfile.TemporaryDirectory() as root, socket.socket(socket.AF_UNIX) as s:
        path = root + "/.local/state/botd/run/server.sock"
        Path(path).parent.mkdir(parents=True, mode=0o700)
        s.bind(path)
        s.listen()
        s.settimeout(5)
        executable = str(Path(sys.argv[2]).resolve()) if reference else binary
        with subprocess.Popen([executable, *args], env=dict(BOTD_CLI_SOCKET=path, HOME=root), cwd=root,
                              stdin=-3, stdout=-1, stderr=-1) as proc:
            if reference:
                # Rust checks socket liveness before starting its Wire connection.
                with s.accept()[0] as check:
                    check.settimeout(5)
                    assert check.recv(1) == b""
            with s.accept()[0] as conn, conn.makefile("rwb") as stream:
                conn.settimeout(5)
                assert read(stream)["type"] == "hello"
                write(stream, type="hello", protocol=1, server="test", role=role,
                      log_id=str(uuid4()), heartbeat_ms=10000)
                if role == "operator":
                    pending = None
                    for _ in range(5):
                        req = read(stream)
                        method = req["body"]["method"]
                        rid = req["id"]
                        if method == "subscribe":
                            assert req["body"]["target"] == {"kind": "shell"}
                            sub = req["body"]["subscription"]
                            if not reference:
                                assert rid == sub == 1
                            write(stream, type="snapshot", subscription=sub,
                                  body=dict(kind="shell", threads=rows, projects=[], decisions=decisions))
                            write(stream, type="response", id=9 if bad_id else rid,
                                  body=dict(kind="subscribed", resumed=False))
                            if "--inspect" not in args:
                                break
                        elif method == "unsubscribe" and reference:
                            write(stream, type="response", id=rid, body=dict(kind="unsubscribed"))
                            if pending:
                                write(stream, **pending)
                                break
                        else:
                            assert method in ("describe_server", "inspect_turn")
                            if not reference:
                                assert rid == (2 if method == "describe_server" else 3)
                            if method == "inspect_turn":
                                assert req["body"]["thread"] == rows[0]["id"]
                                reply = inspect
                            else:
                                reply = describe
                            if malformed:
                                assert method == "describe_server"
                                # Rust reads concurrently. Wait for shell consumption before
                                # sending a frame that will disconnect its typed decoder.
                                if reference:
                                    pending = dict(id=rid, **reply)
                                    continue
                                write(stream, id=rid, **reply)
                                assert conn.recv(1) == b""
                                break
                            write(stream, **{"id": rid, **reply})
                            if method == "inspect_turn" or "id" in reply:
                                break
                out, err = proc.communicate(timeout=5)
                return proc.returncode, out, err


binary = str(Path(sys.argv[1]).resolve())
row = dict(id=str(uuid4()), title="Hudson\nHighlands", project=str(uuid4()),
           profile="local", model={"model": "fixture"}, origin="session", archived=False,
           permission_mode="approval_required", tools=[], last_activity_at=1000, created_at=0,
           status="running", turns=1, queued_turns=0, open_decisions=0)
older = dict(row, id=str(uuid4()), archived=True, last_activity_at=0)
assert invoke(["sessions"], []) == (0, b"", b"no sessions\n")
code, out, err = invoke(["sessions", "--json", "--archived"], [older, row])
assert code == 0 and not err and json.loads(out) == [row, older], (code, out, err)
code, out, err = invoke(["sessions"], [older, row])
assert code == 0 and out.startswith(row["id"].encode()) and out.endswith(b"Hudson Highlands\n")
for case in [dict(role="agent"), dict(bad_id=True)]:
    code, out, err = invoke(["sessions"], [row], **case)
    assert code == 1 and err and not out


def response(**body):
    return dict(type="response", body=body)


def failure(code):
    return dict(type="error", code=code, message="private diagnostic")


args = ["sessions", "--inspect", row["id"]]
unknown = failure("unknown_method")
server = dict(kind="server", profiles=[], name="test", asks="/fixture",
              defaults=dict(model=row["model"], permission_mode=row["permission_mode"]))
turn = str(uuid4())
observation = dict(offered={"Ok": ["read"]}, enforcement={"Err": "unobserved"},
                   provider={"Ok": ["tool_call"]})
result = dict(status="observed", turn=turn, observation=observation)
observed = dict(kind="turn_observation", thread=row["id"], result=result)
missing = {"unavailable": "no current negotiation evidence"}
failed = {"unavailable": "negotiation read failed"}


def report(describe, inspect, *, compare=False, decisions=(), malformed=False):
    def run(reference):
        code, out, err = invoke(args, [row], describe=describe, inspect=inspect,
                                decisions=decisions, reference=reference, malformed=malformed)
        assert code == 0 and not err and b"private" not in out, (code, out, err)
        data = json.loads(out)
        assert data["recorded"] == {k: row[k] for k in
                                    ("id", "profile", "model", "permission_mode", "tools")}
        return data

    data = run(False)
    if compare and len(sys.argv) > 2:
        expected = run(True)
        assert data == expected, (data, expected)
    return data


wrong = report(response(**server), response(**server, thread=row["id"], result=result), compare=True)
assert wrong["effective"] == failed, wrong
partial = report(unknown, response(**observed), compare=True)
assert partial["adapter"] == {"unavailable": "describe_server failed: unknown_method"}
assert partial["effective"] == dict(turn=turn, observation=observation)
assert report(unknown, unknown, compare=True)["effective"] == missing
assert report(response(**server), unknown, compare=True)["effective"] == missing
assert report(failure("forbidden"), failure("internal"), compare=True)["effective"] == failed
assert report(response(**server), response(**dict(observed, thread=older["id"])),
              compare=True)["effective"] == failed
assert report(response(**observed), unknown, compare=True)["adapter"] == {
    "unavailable": "describe_server failed: internal"}
decision = dict(thread=row["id"], project=row["project"], request=str(uuid4()), turn=str(uuid4()),
                details=dict(kind="approval", action="command", summary="private", options=[]))
stale = report(unknown, response(**observed), decisions=[decision], compare=True)
assert stale["effective"] == missing
assert stale["client"]["answer_approval"]["requests"] == [decision["request"]]
for describe, inspect in [(dict(unknown, id=9), unknown), (unknown, dict(response(**observed), id=9))]:
    code, out, err = invoke(args, [row], describe=describe, inspect=inspect)
    assert code == 1 and err and not out and b"private" not in err

caps = dict(permission_modes=["approval_required"], enforcement="native",
            threads_per_session="one", steering="none", features=[])
registered = response(**dict(server, profiles=[dict(profile="local", capabilities=caps)]))
idle = response(kind="turn_observation", thread=row["id"], result=dict(status="unavailable"))
advertised = report(registered, idle, compare=True)
assert advertised["adapter"] == {"advertised": caps} and advertised["effective"] == missing
assert report(failure("private"), unknown)["adapter"] == {"unavailable": "describe_server failed: unknown"}
for role in ("observer", "agent"):
    code, out, err = invoke(args, [row], role=role)
    assert code == 1 and err and not out
for bad in (dict(result, turn="private"), dict(result, observation=None),
            dict(result, observation={"private": "diagnostic"})):
    assert report(registered, response(**dict(observed, result=bad)))["effective"] == failed
enforced = dict(observation, enforcement={"Ok": [["read", "allowed"]]})
active = response(**dict(observed, result=dict(result, observation=enforced)))
matching = report(registered, active, compare=True, decisions=[dict(decision, turn=turn)])
assert matching["effective"] == dict(turn=turn, observation=enforced)
assert report(dict(unknown, body=server), dict(unknown, body=observed))["effective"] == missing
assert report(response(**observed, profiles=registered["body"]["profiles"]), idle)["adapter"] == {
    "unavailable": "describe_server failed: internal"}


def profile_reply(capabilities):
    return response(**dict(server, profiles=[dict(profile="local", capabilities=capabilities)]))


empty_sets = dict(caps, permission_modes=[])
assert report(profile_reply(empty_sets), idle, compare=True)["adapter"] == {"advertised": empty_sets}
extended = profile_reply(dict(caps, diagnostic="private"))
assert report(extended, idle, compare=True) == advertised
extra = dict(result, observation=dict(observation, diagnostic="private"))
clean = report(registered, response(**dict(observed, result=extra)), compare=True)
assert clean["effective"] == dict(turn=turn, observation=observation)
unordered = dict(caps, permission_modes=["auto", "approval_required", "auto"],
                 features=["mcp_tools", "resume", "resume"], enforcement="client_boundary",
                 steering="with_attachments", threads_per_session="many")
normalized = report(profile_reply(unordered), idle, compare=True)
assert normalized["adapter"]["advertised"] == dict(
    unordered, permission_modes=["approval_required", "auto"], features=["resume", "mcp_tools"])
for bad in ({}, dict(caps, enforcement="unknown"), dict(caps, steering="private"),
            dict(caps, threads_per_session="private"), dict(caps, permission_modes=["private"]),
            dict(caps, features=["private"]), dict(caps, features=None)):
    rejected = report(profile_reply(bad), None, compare=True, malformed=True)
    assert rejected["adapter"] == {"unavailable": "describe_server failed: connection_lost"}
    assert rejected["effective"] == failed
    assert rejected["client"]["answer_approval"] == {"unavailable": "only an operator can answer approvals"}
mixed = response(**dict(server, profiles=[*registered["body"]["profiles"],
                                         dict(profile="other", capabilities={})]))
lost = report(mixed, None, compare=True, malformed=True, decisions=[decision])
assert lost["client"] == rejected["client"] and lost["adapter"] == rejected["adapter"]
