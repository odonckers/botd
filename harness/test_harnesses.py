#!/usr/bin/env python3
"""End-to-end stdio pipe tests for botd_harness (opencode, codex, claude)."""
import json
import os
import stat
import subprocess
import sys
import tempfile

SECRET = "sk-botd-probe-secret-998877"
MCP_URL = "http://127.0.0.1:18080/mcp"

FAKE_OPENCODE = r'''#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

secret = os.environ.get("BOTD_TOOL_TOKEN", "")
assert os.environ.get("BOTD_AGENT") == "1", "missing BOTD_AGENT=1"
assert secret, "missing BOTD_TOOL_TOKEN"
assert "acp" in sys.argv[1:], f"expected acp arg: {sys.argv}"
assert all(secret not in a for a in sys.argv), "secret leaked in argv"

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"mcpCapabilities": {"http": True}}
        }})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "oc-ses-1"}})
    elif method == "session/prompt":
        prompt_id = rid
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "oc-ses-1",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hello "}}
        }})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "oc-ses-1",
            "update": {"sessionUpdate": "tool_call", "toolCallId": "tc-1", "kind": "execute", "title": "echo ok", "status": "pending", "rawInput": {"command": "echo ok"}}
        }})
        send({"jsonrpc": "2.0", "id": 900, "method": "session/request_permission", "params": {
            "sessionId": "oc-ses-1",
            "toolCall": {"title": "echo ok", "kind": "execute"},
            "options": [
                {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"}
            ]
        }})
    elif rid == 900 and "result" in msg:
        outcome = msg["result"]["outcome"]
        if outcome["outcome"] == "selected":
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "oc-ses-1",
                "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "completed",
                           "content": [{"type": "content", "content": {"type": "text", "text": "approved-output"}}]}
            }})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "oc-ses-1",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "world"}}
            }})
            send({"jsonrpc": "2.0", "id": prompt_id, "result": {
                "stopReason": "end_turn",
                "usage": {"inputTokens": 10, "outputTokens": 20}
            }})
        else:
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "oc-ses-1",
                "update": {"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "status": "failed",
                           "content": [{"type": "content", "content": {"type": "text", "text": "denied"}}]}
            }})
            send({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "end_turn"}})
        break
    elif method == "session/cancel":
        send({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "cancelled"}})
        break
'''

FAKE_CODEX = r'''#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

secret = os.environ.get("BOTD_TOOL_TOKEN", "")
assert os.environ.get("BOTD_AGENT") == "1", "missing BOTD_AGENT=1"
assert secret, "missing BOTD_TOOL_TOKEN"
assert "app-server" in sys.argv[1:], f"expected app-server arg: {sys.argv}"
assert all(secret not in a for a in sys.argv), "secret leaked in argv"

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "fake-codex"}})
    elif method == "initialized":
        continue
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "cx-thr-1"}}})
    elif method == "turn/start":
        send({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "cx-turn-1"}}})
        send({"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {"delta": "hello "}})
        send({"jsonrpc": "2.0", "method": "item/started", "params": {
            "item": {"type": "commandExecution", "id": "cx-cmd-1", "command": "echo ok"}
        }})
        send({"jsonrpc": "2.0", "id": 77, "method": "item/commandExecution/requestApproval", "params": {
            "command": "echo ok", "reason": "run test"
        }})
    elif rid == 77 and "result" in msg:
        decision = msg["result"]["decision"]
        if decision == "accept":
            send({"jsonrpc": "2.0", "method": "item/completed", "params": {
                "item": {"type": "commandExecution", "id": "cx-cmd-1", "status": "completed", "aggregatedOutput": "approved-output"}
            }})
            send({"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {"delta": "world"}})
            send({"jsonrpc": "2.0", "method": "turn/completed", "params": {
                "turn": {"status": "completed"},
                "usage": {"inputTokens": 11, "outputTokens": 22}
            }})
        else:
            send({"jsonrpc": "2.0", "method": "item/completed", "params": {
                "item": {"type": "commandExecution", "id": "cx-cmd-1", "status": "declined", "aggregatedOutput": "denied"}
            }})
            send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"turn": {"status": "completed"}}})
        break
    elif method == "turn/interrupt":
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"turn": {"status": "interrupted"}}})
        break
'''

FAKE_CLAUDE = r'''#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

secret = os.environ.get("BOTD_TOOL_TOKEN", "")
assert os.environ.get("BOTD_AGENT") == "1", "missing BOTD_AGENT=1"
assert secret, "missing BOTD_TOOL_TOKEN"
assert "-p" in sys.argv[1:] and "--output-format" in sys.argv[1:], f"bad claude args: {sys.argv}"
assert all(secret not in a for a in sys.argv), "secret leaked in argv"
assert any("BOTD_TOOL_TOKEN" in a for a in sys.argv), f"missing mcp token env ref in argv: {sys.argv}"

for raw in sys.stdin:
    msg = json.loads(raw)
    mtype = msg.get("type")
    if mtype == "user":
        send({"type": "system", "subtype": "init", "session_id": "cl-ses-1"})
        send({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "hello "}}})
        send({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "tu-1", "name": "Bash", "input": {"command": "echo ok"}}
        ]}})
        send({"type": "control_request", "request_id": "cr-1", "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "echo ok"}
        }})
    elif mtype == "control_response":
        behavior = msg["response"]["response"]["behavior"]
        if behavior == "allow":
            send({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "tu-1", "content": "approved-output", "is_error": False}
            ]}})
            send({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "world"}}})
            send({"type": "result", "subtype": "success", "result": "hello world",
                  "usage": {"input_tokens": 13, "output_tokens": 24}})
        else:
            send({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "tu-1", "content": "denied", "is_error": True}
            ]}})
            send({"type": "result", "subtype": "success", "result": "stopped"})
        break
    elif mtype == "control_request" and msg.get("request", {}).get("subtype") == "interrupt":
        send({"type": "result", "subtype": "success", "result": "cancelled"})
        break
'''


def write_exec(path, content):
    with open(path, "w") as f:
        f.write(content)
    os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)


def run_probe(probe_bin, kind, peer_path, cwd, mode):
    env = dict(os.environ)
    env["BOTD_PROBE_MCP_URL"] = MCP_URL
    env["BOTD_PROBE_MCP_TOKEN"] = SECRET
    proc = subprocess.run(
        [probe_bin, kind, peer_path, cwd, "say hi", mode],
        env=env,
        capture_output=True,
        text=True,
        timeout=20,
    )
    assert proc.returncode == 0, f"{kind} {mode} failed (rc={proc.returncode}): stdout={proc.stdout} stderr={proc.stderr}"
    events = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
    return events


def main():
    probe_bin = os.environ.get("HARNESS_PROBE_BIN")
    if not probe_bin:
        print("HARNESS_PROBE_BIN is required", file=sys.stderr)
        sys.exit(2)

    with tempfile.TemporaryDirectory(prefix="botd-harness-test-") as td:
        peers = {
            "opencode": os.path.join(td, "fake_opencode.py"),
            "codex": os.path.join(td, "fake_codex.py"),
            "claude": os.path.join(td, "fake_claude.py"),
        }
        write_exec(peers["opencode"], FAKE_OPENCODE)
        write_exec(peers["codex"], FAKE_CODEX)
        write_exec(peers["claude"], FAKE_CLAUDE)

        passed = 0
        for kind, peer in peers.items():
            # 1. Approve flow: session bound, streaming, tool call, permission, tool result, usage, complete
            evs = run_probe(probe_bin, kind, peer, td, "--approve")
            types = [e["type"] for e in evs]
            assert "session_bound" in types, f"{kind} approve missing session_bound: {evs}"
            assert "text_delta" in types, f"{kind} approve missing text_delta: {evs}"
            assert "tool_call" in types, f"{kind} approve missing tool_call: {evs}"
            assert "permission_request" in types, f"{kind} approve missing permission_request: {evs}"
            assert "tool_result" in types, f"{kind} approve missing tool_result: {evs}"
            assert "usage" in types, f"{kind} approve missing usage: {evs}"
            assert evs[-1]["type"] == "turn_complete", f"{kind} approve bad final: {evs[-1]}"
            assert evs[-1]["final_text"] == "hello world", f"{kind} approve bad final_text: {evs[-1]}"
            passed += 1

            # 2. Deny flow: tool result marked is_error=True
            evs = run_probe(probe_bin, kind, peer, td, "--deny")
            results = [e for e in evs if e["type"] == "tool_result"]
            assert len(results) == 1 and results[0]["is_error"] is True, f"{kind} deny bad tool_result: {evs}"
            assert evs[-1]["type"] == "turn_complete", f"{kind} deny bad final: {evs[-1]}"
            passed += 1

            # 3. Cancel flow: exits cleanly after cancel
            evs = run_probe(probe_bin, kind, peer, td, "--cancel")
            assert any(e["type"] == "permission_request" for e in evs), f"{kind} cancel missing permission_request: {evs}"
            assert evs[-1]["type"] == "turn_complete", f"{kind} cancel bad final: {evs[-1]}"
            passed += 1

        print(f"test_harnesses.py: {passed}/{passed} passed (opencode, codex, claude x approve/deny/cancel)")


if __name__ == "__main__":
    main()
