#!/usr/bin/env python3
"""End-to-end loopback HTTP MCP verification against mcp-probe."""

import http.client
import json
import os
import subprocess
import sys

PROBE_BIN = os.environ.get("MCP_PROBE_BIN")
if not PROBE_BIN:
    raise SystemExit("MCP_PROBE_BIN must be set")


def req(port, method, path, body=None, token=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    headers = {}
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    if body is not None:
        if isinstance(body, (dict, list)):
            payload = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        else:
            payload = body.encode("utf-8") if isinstance(body, str) else body
            headers["Content-Type"] = "application/json"
    else:
        payload = None
    conn.request(method, path, body=payload, headers=headers)
    resp = conn.getresponse()
    raw = resp.read().decode("utf-8", errors="replace")
    status = resp.status
    conn.close()
    return status, raw


def rpc_call(port, token, req_id, tool_name, arguments=None):
    body = {
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "tools/call",
        "params": {"name": tool_name, "arguments": arguments or {}},
    }
    status, raw = req(port, "POST", "/mcp", body, token=token)
    assert status == 200, f"{tool_name}: expected HTTP 200, got {status}: {raw}"
    doc = json.loads(raw)
    assert "result" in doc, f"{tool_name}: expected result, got {doc}"
    res = doc["result"]
    assert len(res["content"]) == 1 and res["content"][0]["type"] == "text"
    parsed = json.loads(res["content"][0]["text"])
    return bool(res.get("isError")), parsed


def main():
    proc = subprocess.Popen(
        [PROBE_BIN],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        line = proc.stdout.readline().strip()
        assert line, f"mcp-probe exited early: stderr={proc.stderr.read()}"
        info = json.loads(line)
        port = info["port"]
        tok_chief = info["tokens"]["chief"]
        tok_worker = info["tokens"]["worker"]
        tok_builder = info["tokens"]["builder"]
        task_id = info["ids"]["task"]
        cap_id = info["ids"]["capture"]
        worker_tid = info["ids"]["worker"]

        # 1. HTTP & JSON-RPC error matrix
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "ping"}, token=None)
        assert st == 401 and body == "", (st, body)
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "ping"}, token="wrong-token")
        assert st == 401 and body == "", (st, body)
        st, _ = req(port, "GET", "/wrong", token=tok_chief)
        assert st == 404, st
        st, _ = req(port, "GET", "/mcp", token=tok_chief)
        assert st == 405, st
        st, body = req(port, "POST", "/mcp", "{not-json", token=tok_chief)
        assert st == 400 and json.loads(body)["error"]["code"] == -32700, (st, body)
        st, body = req(port, "POST", "/mcp", [], token=tok_chief)
        assert st == 400 and json.loads(body)["error"]["code"] == -32600, (st, body)
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "method": "notifications/initialized"}, token=tok_chief)
        assert st == 202 and body == "", (st, body)

        # initialize & ping
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}, token=tok_chief)
        assert st == 200
        init_res = json.loads(body)["result"]
        assert init_res["protocolVersion"] == "2025-03-26"
        assert init_res["serverInfo"]["name"] == "botd"
        assert "tools" in init_res["capabilities"]

        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 2, "method": "ping"}, token=tok_chief)
        assert st == 200 and json.loads(body)["result"] == {}

        # -32601 unknown method, -32602 unknown tool
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 3, "method": "does/not/exist"}, token=tok_chief)
        assert st == 200 and json.loads(body)["error"]["code"] == -32601
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "no_such_tool", "arguments": {}}}, token=tok_chief)
        assert st == 200 and json.loads(body)["error"]["code"] == -32602

        # 2. Role isolation
        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 5, "method": "tools/list"}, token=tok_chief)
        chief_tools = [t["name"] for t in json.loads(body)["result"]["tools"]]
        assert len(chief_tools) == 13, chief_tools

        st, body = req(port, "POST", "/mcp", {"jsonrpc": "2.0", "id": 6, "method": "tools/list"}, token=tok_worker)
        worker_tools = [t["name"] for t in json.loads(body)["result"]["tools"]]
        assert sorted(worker_tools) == sorted(["start_worker", "message_thread", "raise_decision", "withdraw_decision"]), worker_tools

        is_err, payload = rpc_call(port, tok_worker, 7, "list_bots", {})
        assert is_err is True, payload

        # 3. Full coordinator flow
        is_err, payload = rpc_call(port, tok_chief, 10, "list_bots", {})
        assert not is_err and any(b["name"] == "builder" for b in payload["bots"]), payload

        is_err, payload = rpc_call(port, tok_chief, 11, "file_capture", {"capture": cap_id, "filing": "note", "task": task_id})
        assert not is_err and payload["filed"] == "note" and payload["task"] == task_id, payload

        is_err, payload = rpc_call(port, tok_chief, 12, "create_subtask", {"parent": task_id, "title": "Sub A", "brief": "First step"})
        assert not is_err, payload
        sub_a = payload["task"]

        is_err, payload = rpc_call(port, tok_chief, 13, "create_subtask", {"parent": task_id, "title": "Sub B", "brief": "Second step"})
        assert not is_err, payload
        sub_b = payload["task"]

        is_err, payload = rpc_call(port, tok_chief, 14, "order_task", {"task": sub_b, "after": sub_a})
        assert not is_err and len(payload["waiting_on"]) == 1, payload

        # Cycle detection -> order_loop
        is_err, payload = rpc_call(port, tok_chief, 15, "order_task", {"task": sub_a, "after": sub_b})
        assert is_err and payload.get("code") == "order_loop", payload

        is_err, payload = rpc_call(port, tok_chief, 16, "start_worker", {"task": sub_a, "prompt": "Do Sub A"})
        assert not is_err and payload["task"] == sub_a and payload["thread"], payload

        is_err, payload = rpc_call(port, tok_chief, 17, "message_thread", {"thread": worker_tid, "text": "Ping worker"})
        assert not is_err and payload["queued"] is True, payload

        is_err, payload = rpc_call(port, tok_chief, 18, "raise_decision", {"question": "Proceed?", "options": ["yes", "no"], "task": task_id})
        assert not is_err and payload["decision"], payload
        dec_id = payload["decision"]

        is_err, payload = rpc_call(port, tok_chief, 19, "withdraw_decision", {"decision": dec_id})
        assert not is_err and payload["withdrawn"] is True, payload

        is_err, payload = rpc_call(port, tok_chief, 20, "hand_off_task", {"bot": "builder", "brief": "Build component", "task": sub_a})
        assert not is_err and payload["bot"] == "builder", payload
        ho_task = payload["task"]

        is_err, payload = rpc_call(port, tok_chief, 21, "message_bot", {"bot": "builder", "text": "Checking in"})
        assert not is_err and payload["queued"] is True, payload

        is_err, payload = rpc_call(port, tok_builder, 22, "escalate", {"text": "Need guidance", "kind": "question"})
        assert not is_err and payload["queued"] is True and payload["to"] == "chief", payload

        is_err, payload = rpc_call(port, tok_chief, 23, "create_bot", {"name": "qa-bot", "instructions": "Verify builds"})
        assert not is_err and payload["bot"] == "qa-bot" and payload["file"] == "bots/qa-bot.toml", payload

        # report_task done refused while subtasks/handoff open
        is_err, payload = rpc_call(port, tok_chief, 24, "report_task", {"task": task_id, "report": "done", "text": "Trying early"})
        assert is_err, payload

        # Complete handed-off task, sub_a, sub_b, then root task
        is_err, payload = rpc_call(port, tok_builder, 25, "report_task", {"task": ho_task, "report": "done", "text": "Built"})
        assert not is_err and payload["phase"] == "done", payload
        is_err, payload = rpc_call(port, tok_chief, 26, "report_task", {"task": sub_a, "report": "done", "text": "Sub A done"})
        assert not is_err and payload["phase"] == "done", payload
        is_err, payload = rpc_call(port, tok_chief, 27, "report_task", {"task": sub_b, "report": "done", "text": "Sub B done"})
        assert not is_err and payload["phase"] == "done", payload
        is_err, payload = rpc_call(port, tok_chief, 28, "report_task", {"task": task_id, "report": "done", "text": "Root done"})
        assert not is_err and payload["phase"] == "done", payload

        print("PASS: mcp loopback HTTP & all 13 coordinator tools verified")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


if __name__ == "__main__":
    main()
