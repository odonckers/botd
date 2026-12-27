"""Replay ACP v1 messages from a pinned codex-acp synthetic scenario.

Only JSON is read from the fixture. No suggested command is executed.
"""
import json
import sys

with open("command-approval.jsonl", encoding="utf-8") as source:
    events = [json.loads(line) for line in source]


def receive(method):
    frame = json.loads(sys.stdin.readline())
    assert frame["jsonrpc"] == "2.0" and frame.get("method") == method
    return frame


def send(**fields):
    print(json.dumps(dict(jsonrpc="2.0", **fields)), flush=True)


for event in events:
    method = event["method"]
    params = event["params"]
    if event["direction"] == "response":
        if method == "session/prompt":
            send(id=prompt['id'], result=params)
        else:
            request = receive(method)
            if method == "session/new":
                assert request["params"]["mcpServers"] == []
            send(id=request["id"], result=params)
    elif event["direction"] == "notify":
        if params.get("update", {}).get("sessionUpdate") == "tool_call":
            # The captured turn starts after the command list notification.
            mode = receive("session/set_mode")
            assert mode["params"] == dict(sessionId="session-1", modeId="read-only")
            send(id=mode["id"], result={})
            prompt = receive("session/prompt")
        send(method=method, params=params)
    elif event["direction"] == "request":
        send(id=701, method=method, params=params)
        reply = receive(None)
        assert reply["id"] == 701
        assert reply["result"]["outcome"] == dict(outcome="selected", optionId="allow_once")
    elif event["direction"] == "codexResponse":
        assert params["decision"] == "accept"
