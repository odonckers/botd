#!/usr/bin/env python3
"""End-to-end stdio pipe tests for botd_harness (opencode, codex, claude, vibe)."""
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
        params = msg.get("params", {})
        mcp_cfg = params.get("config", {}).get("mcp_servers", {}).get("botd", {})
        assert mcp_cfg.get("url"), f"missing codex mcp_servers.botd.url: {params}"
        assert mcp_cfg.get("bearer_token_env_var") == "BOTD_TOOL_TOKEN", f"missing bearer_token_env_var: {params}"
        assert secret not in json.dumps(params), "raw secret leaked in codex thread/start params"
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
assert "--include-partial-messages" in sys.argv[1:], f"missing partial messages flag: {sys.argv}"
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

FAKE_VIBE = r'''#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

secret = os.environ.get("BOTD_TOOL_TOKEN", "")
assert os.environ.get("BOTD_AGENT") == "1", "missing BOTD_AGENT=1"
assert secret, "missing BOTD_TOOL_TOKEN"
assert all(secret not in a for a in sys.argv), "secret leaked in argv"

session_id = "vb-ses-1"
resumed = False
selected_model = ""
prompt_id = None

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": True,
                "sessionCapabilities": {"resume": {}},
                "mcpCapabilities": {"http": True}
            }
        }})
    elif method == "session/new":
        params = msg.get("params", {})
        servers = params.get("mcpServers", [])
        assert len(servers) == 1 and servers[0]["name"] == "botd", f"missing mcpServers: {params}"
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "sessionId": session_id,
            "configOptions": [{"id": "model", "category": "model", "currentValue": "default"}]
        }})
    elif method == "session/resume":
        params = msg.get("params", {})
        session_id = params.get("sessionId", "vb-resumed")
        resumed = True
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "sessionId": session_id,
            "configOptions": [{"id": "model", "category": "model", "currentValue": "default"}]
        }})
    elif method == "session/set_config_option":
        params = msg.get("params", {})
        if params.get("configId") == "model":
            selected_model = params.get("value", "")
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        prompt_id = rid
        text = msg["params"]["prompt"][0]["text"]
        if resumed:
            assert selected_model == "devstral-2", f"expected model devstral-2, got {selected_model!r}"
            assert "Vibe system prompt" in text, f"missing system prompt in resumed prompt: {text!r}"
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session_id,
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "resumed "}}
            }})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session_id,
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}
            }})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session_id,
                "update": {"sessionUpdate": "usage_update", "inputTokens": 7, "outputTokens": 9}
            }})
            send({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "end_turn"}})
            break
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": session_id,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hello "}}
        }})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": session_id,
            "update": {"sessionUpdate": "tool_call", "toolCallId": "vb-tc-1", "kind": "execute", "title": "echo ok", "status": "pending", "rawInput": {"command": "echo ok"}}
        }})
        send({"jsonrpc": "2.0", "id": 910, "method": "session/request_permission", "params": {
            "sessionId": session_id,
            "toolCall": {"title": "echo ok", "kind": "execute"},
            "options": [
                {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"}
            ]
        }})
    elif rid == 910 and "result" in msg:
        outcome = msg["result"]["outcome"]
        if outcome["outcome"] == "selected":
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session_id,
                "update": {"sessionUpdate": "tool_call_update", "toolCallId": "vb-tc-1", "status": "completed",
                           "content": [{"type": "content", "content": {"type": "text", "text": "approved-output"}}]}
            }})
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session_id,
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "world"}}
            }})
            send({"jsonrpc": "2.0", "id": prompt_id, "result": {
                "stopReason": "end_turn",
                "usage": {"inputTokens": 14, "outputTokens": 28}
            }})
        else:
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session_id,
                "update": {"sessionUpdate": "tool_call_update", "toolCallId": "vb-tc-1", "status": "failed",
                           "content": [{"type": "content", "content": {"type": "text", "text": "denied"}}]}
            }})
            send({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "end_turn"}})
        break
    elif method == "session/cancel":
        send({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "cancelled"}})
        break
'''

FAKE_ACP_STRICT_MODE = r'''#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {}
        }})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "sessionId": "acp-strict-1",
            "configOptions": [{
                "id": "mode",
                "category": "mode",
                "currentValue": "build",
                "options": [
                    {"value": "build", "name": "Build"},
                    {"value": "plan", "name": "Plan"}
                ]
            }]
        }})
    elif method == "session/set_config_option":
        params = msg.get("params", {})
        val = params.get("value", "")
        if params.get("configId") == "mode" and val not in ("build", "plan"):
            send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": f"unsupported mode {val}"}})
            break
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "acp-strict-1",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "strict-ok"}}
        }})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        break
'''

FAKE_ACP_LOAD_REPLAY = r'''#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": True}
        }})
    elif method == "session/load":
        sid = msg.get("params", {}).get("sessionId", "acp-load-1")
        # Emit historical replay chunks BEFORE answering session/load
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "OLD "}}
        }})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": sid,
            "update": {"sessionUpdate": "usage_update", "inputTokens": 999, "outputTokens": 888}
        }})
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "acp-load-1",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "NEW"}}
        }})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        break
'''


def write_exec(path, content):
    with open(path, "w") as f:
        f.write(content)
    os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)


def run_probe(probe_bin, kind, peer_path, cwd, mode, extra_env=None):
    env = dict(os.environ)
    env["BOTD_PROBE_MCP_URL"] = MCP_URL
    env["BOTD_PROBE_MCP_TOKEN"] = SECRET
    if extra_env:
        env.update(extra_env)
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
    probe_bin = sys.argv[1] if len(sys.argv) > 1 else os.environ.get("HARNESS_PROBE_BIN")
    if not probe_bin:
        print("Usage: test_harnesses.py <harness-probe-bin> (or set HARNESS_PROBE_BIN)", file=sys.stderr)
        sys.exit(2)

    with tempfile.TemporaryDirectory(prefix="botd-harness-test-") as td:
        peers = {
            "opencode": os.path.join(td, "fake_opencode.py"),
            "codex": os.path.join(td, "fake_codex.py"),
            "claude": os.path.join(td, "fake_claude.py"),
            "vibe": os.path.join(td, "fake_vibe.py"),
        }
        write_exec(peers["opencode"], FAKE_OPENCODE)
        write_exec(peers["codex"], FAKE_CODEX)
        write_exec(peers["claude"], FAKE_CLAUDE)
        write_exec(peers["vibe"], FAKE_VIBE)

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
            assert evs[-1]["stop_reason"] == "cancelled", f"{kind} cancel bad stop_reason: {evs[-1]}"
            passed += 1

            # 3b. Early cancel immediately after startup (before first poll / before SessionBound)
            evs = run_probe(probe_bin, kind, peer, td, "--cancel-early")
            assert evs[-1]["type"] == "turn_complete", f"{kind} early-cancel bad final: {evs}"
            assert evs[-1]["stop_reason"] == "cancelled", f"{kind} early-cancel expected cancelled, got: {evs[-1]}"
            passed += 1

        # 4. Vibe session resume + model config + system prompt + BOTD_VIBE_BIN override
        evs = run_probe(
            probe_bin,
            "mistral-vibe",
            "vibe-acp",
            td,
            "--approve",
            extra_env={
                "BOTD_VIBE_BIN": peers["vibe"],
                "BOTD_PROBE_RESUME": "vb-resumed-99",
                "BOTD_PROBE_MODEL": "devstral-2",
                "BOTD_PROBE_SYSTEM_PROMPT": "Vibe system prompt",
            },
        )
        bound = [e for e in evs if e["type"] == "session_bound"]
        assert len(bound) == 1 and bound[0]["session_id"] == "vb-resumed-99", f"vibe resume bad session_bound: {evs}"
        usage = [e for e in evs if e["type"] == "usage"]
        assert len(usage) == 1 and usage[0]["input_tokens"] == 7 and usage[0]["output_tokens"] == 9, f"vibe resume bad usage: {evs}"
        assert evs[-1]["type"] == "turn_complete" and evs[-1]["final_text"] == "resumed ok", f"vibe resume bad final: {evs}"
        passed += 1

        # 5. ACP peer advertising mode=["build","plan"] (no "default"): both vibe and opencode succeed
        strict_mode_peer = os.path.join(td, "fake_acp_strict_mode.py")
        write_exec(strict_mode_peer, FAKE_ACP_STRICT_MODE)
        for acp_kind in ("vibe", "opencode"):
            evs = run_probe(probe_bin, acp_kind, strict_mode_peer, td, "--approve")
            assert evs[-1]["type"] == "turn_complete" and evs[-1]["final_text"] == "strict-ok", f"{acp_kind} strict mode failed: {evs}"
            passed += 1

        # 6. ACP peer replaying "OLD " during session/load followed by "NEW" during session/prompt: zero "OLD " contamination
        load_replay_peer = os.path.join(td, "fake_acp_load_replay.py")
        write_exec(load_replay_peer, FAKE_ACP_LOAD_REPLAY)
        for acp_kind in ("vibe", "opencode"):
            evs = run_probe(
                probe_bin,
                acp_kind,
                load_replay_peer,
                td,
                "--approve",
                extra_env={"BOTD_PROBE_RESUME": "acp-load-1"},
            )
            deltas = [e["text"] for e in evs if e["type"] == "text_delta"]
            usages = [e for e in evs if e["type"] == "usage"]
            assert deltas == ["NEW"], f"{acp_kind} session/load leaked history in text_delta: {deltas} ({evs})"
            assert usages == [], f"{acp_kind} session/load leaked historical usage: {usages}"
            assert evs[-1]["type"] == "turn_complete" and evs[-1]["final_text"] == "NEW", f"{acp_kind} session/load bad final: {evs[-1]}"
            passed += 1

        # 7. Direct harness rejected with actionable error
        proc = subprocess.run(
            [probe_bin, "direct", peers["vibe"], td, "say hi", "--approve"],
            capture_output=True,
            text=True,
            timeout=10,
        )
        assert proc.returncode == 2, f"expected rc=2 for direct, got {proc.returncode}"
        assert "unsupported" in proc.stderr and "vibe" in proc.stderr, f"unexpected stderr: {proc.stderr}"
        passed += 1

        print(f"test_harnesses.py: {passed}/{passed} passed (opencode, codex, claude, vibe x approve/deny/cancel/early-cancel + strict mode + session/load replay + vibe resume/env + direct rejected)")


if __name__ == "__main__":
    main()
