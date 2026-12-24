"""Disposable ACP peer. Never invokes a model, shell or network service."""
import json
import os
import sys
import time

assert sys.argv[2:] == ["space ; $(false)", ""]
assert "BOTD_TEST_SENTINEL" not in os.environ
assert os.getpid() == os.getpgrp()
case = sys.argv[1]


def read():
    obj = json.loads(sys.stdin.buffer.readline())
    assert obj.pop("jsonrpc") == "2.0"
    return obj


def send(**fields):
    frame = json.dumps(dict(jsonrpc="2.0", **fields), ensure_ascii=False).encode()
    # Force a read across a split UTF-8 code point.
    at = frame.find("🩸".encode())
    if at >= 0:
        os.write(1, frame[:at + 1])
        time.sleep(0.015)
        frame = frame[at + 1:]
    sys.stdout.buffer.write(frame + b"\n")
    sys.stdout.buffer.flush()


if case == "bad":
    os.write(1, b"\xff\n")
    sys.exit()
if case == "oversize":
    sys.stdout.buffer.write(b"x" * 1048577 + b"\n")
    sys.exit()
if case == "exit":
    sys.exit(4)
if case == "blocked":
    time.sleep(10)
    sys.exit()

assert read() == dict(id=1, method="initialize", params=dict(protocolVersion=1, clientCapabilities={}))
send(id=1, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True)))
assert read() == dict(id=2, method="session/load", params=dict(sessionId="saved", cwd="/lab", mcpServers=[]))
send(id=2, result=dict(modes=dict(currentModeId="read-only", availableModes=[
    dict(id="read-only", name="Read only"), dict(id="auto", name="Auto")
])))
assert read() == dict(id=3, method="session/set_mode", params=dict(sessionId="saved", modeId="read-only"))
send(id=3, result={})
assert read() == dict(id=4, method="session/prompt", params=dict(
    sessionId="saved", prompt=[dict(type="text", text="test")]))
sys.stderr.write("private fixture diagnostic" * 10000)
sys.stderr.flush()
send(method="session/update", params=dict(sessionId="saved", update=dict(
    sessionUpdate="agent_message_chunk", content=dict(type="text", text="🩸"))))
send(id=7, method="session/request_permission", params=dict(
    sessionId="saved", toolCall=dict(toolCallId="c", title="Run", kind="execute"),
    options=[dict(optionId="allow", name="Allow once", kind="allow_once"),
             dict(optionId="deny", name="Deny", kind="reject_once")]))
if case == "ignore":
    time.sleep(10)
else:
    assert read() == dict(method="session/cancel", params=dict(sessionId="saved"))
    send(id=4, result=dict(stopReason="cancelled"))
