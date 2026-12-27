#!/usr/bin/env python3
"""End-to-end verification for botd's direct-inference loop (Anthropic & OpenAI SSE)."""

from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
import subprocess
import tempfile
import threading

PROBE_BIN = os.environ.get("DIRECT_PROBE_BIN")
if not PROBE_BIN:
    raise SystemExit("DIRECT_PROBE_BIN must be set")

SECRET_KEY = "sk-test-NEVER-LEAK-987654321"
READ_CONTENT = "hello-from-workspace-file\n"
WRITE_REL = "created.txt"
WRITE_CONTENT = "written-by-direct-loop"


def sse_bytes(events):
    chunks = []
    for event_name, payload in events:
        if event_name:
            chunks.append(f"event: {event_name}\n")
        if isinstance(payload, str):
            chunks.append(f"data: {payload}\n\n")
        else:
            chunks.append(f"data: {json.dumps(payload)}\n\n")
    return "".join(chunks).encode("utf-8")


class MockProviderState:
    def __init__(self):
        self.requests = []
        self.force_401 = False

    def reset(self, force_401=False):
        self.requests = []
        self.force_401 = force_401


def make_handler(state):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            pass

        def send_sse(self, body_bytes):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(body_bytes)))
            self.end_headers()
            # Split into small chunks to exercise incremental SSE parsing
            for i in range(0, len(body_bytes), 17):
                self.wfile.write(body_bytes[i:i + 17])
                self.wfile.flush()

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length).decode("utf-8")
            body = json.loads(raw)
            state.requests.append((self.path, dict(self.headers), body))

            if state.force_401:
                err = json.dumps({"error": {"type": "auth", "message": f"bad key {SECRET_KEY}"}}).encode("utf-8")
                self.send_response(401)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(err)))
                self.end_headers()
                self.wfile.write(err)
                return

            if self.path == "/v1/messages":
                assert self.headers.get("x-api-key") == SECRET_KEY
                assert self.headers.get("anthropic-version") == "2023-06-01"
                msgs = body["messages"]
                if len(msgs) == 1:
                    events = [
                        ("message_start", {"type": "message_start", "message": {"usage": {"input_tokens": 10, "output_tokens": 1}}}),
                        ("content_block_delta", {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "Reading "}}),
                        ("content_block_start", {"type": "content_block_start", "content_block": {"type": "tool_use", "id": "tu_1", "name": "read_file", "input": {}}}),
                        ("content_block_delta", {"type": "content_block_delta", "delta": {"type": "input_json_delta", "partial_json": '{"path":"note'}}),
                        ("content_block_delta", {"type": "content_block_delta", "delta": {"type": "input_json_delta", "partial_json": '.txt"}'}}),
                        ("content_block_stop", {"type": "content_block_stop"}),
                        ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 8}}),
                        ("message_stop", {"type": "message_stop"}),
                    ]
                    self.send_sse(sse_bytes(events))
                else:
                    last = msgs[-1]["content"][0]
                    assert last["type"] == "tool_result"
                    assert last["tool_use_id"] == "tu_1"
                    reply = "SAW_CONTENT" if (not last["is_error"] and READ_CONTENT.strip() in last["content"]) else "SAW_ERROR"
                    events = [
                        ("message_start", {"type": "message_start", "message": {"usage": {"input_tokens": 20, "output_tokens": 1}}}),
                        ("content_block_delta", {"type": "content_block_delta", "delta": {"type": "text_delta", "text": reply}}),
                        ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 5}}),
                        ("message_stop", {"type": "message_stop"}),
                    ]
                    self.send_sse(sse_bytes(events))
                return

            if self.path == "/v1/chat/completions":
                assert self.headers.get("Authorization") == f"Bearer {SECRET_KEY}"
                msgs = body["messages"]
                if len(msgs) == 1:
                    arg_json = json.dumps({"path": WRITE_REL, "content": WRITE_CONTENT})
                    mid = len(arg_json) // 2
                    events = [
                        ("", {"choices": [{"delta": {"content": "Writing "}}]}),
                        ("", {"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {"name": "write_", "arguments": arg_json[:mid]}}]}}]}),
                        ("", {"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "file", "arguments": arg_json[mid:]}}]}}]}),
                        ("", {"choices": [{"delta": {}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 12, "completion_tokens": 9}}),
                        ("", "[DONE]"),
                    ]
                    self.send_sse(sse_bytes(events))
                else:
                    last = msgs[-1]
                    assert last["role"] == "tool"
                    assert last["tool_call_id"] == "call_1"
                    reply = "WRITE_OK" if "Wrote " in last["content"] else "WRITE_DENIED"
                    events = [
                        ("", {"choices": [{"delta": {"content": reply}}]}),
                        ("", {"choices": [{"delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 18, "completion_tokens": 4}}),
                        ("", "[DONE]"),
                    ]
                    self.send_sse(sse_bytes(events))
                return

            self.send_response(404)
            self.end_headers()

    return Handler


def run_probe(provider, base_url, cwd, prompt, mode):
    env = dict(os.environ)
    env["BOTD_DIRECT_API_KEY"] = SECRET_KEY
    proc = subprocess.run(
        [PROBE_BIN, provider, base_url, "test-model", cwd, prompt, mode],
        env=env,
        capture_output=True,
        text=True,
        timeout=20,
    )
    assert SECRET_KEY not in proc.stdout, f"API key leaked in stdout: {proc.stdout}"
    assert SECRET_KEY not in proc.stderr, f"API key leaked in stderr: {proc.stderr}"
    events = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
    return proc.returncode, events, proc.stderr


def main():
    state = MockProviderState()
    server = HTTPServer(("127.0.0.1", 0), make_handler(state))
    port = server.server_address[1]
    base_url = f"http://127.0.0.1:{port}"
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with tempfile.TemporaryDirectory(prefix="botd-direct-") as cwd:
            note_path = os.path.join(cwd, "note.txt")
            with open(note_path, "w", encoding="utf-8") as f:
                f.write(READ_CONTENT)

            # 1. Anthropic + --approve
            state.reset()
            rc, evs, err = run_probe("anthropic", base_url, cwd, "read note", "--approve")
            assert rc == 0, f"anthropic approve failed rc={rc} err={err} evs={evs}"
            assert any(e["type"] == "permission_request" and e["tool"] == "read_file" for e in evs)
            assert any(e["type"] == "tool_result" and not e["is_error"] and READ_CONTENT.strip() in e["output"] for e in evs)
            assert any(e["type"] == "turn_complete" and e["final_text"] == "SAW_CONTENT" for e in evs)
            assert any(e["type"] == "usage" and e["input_tokens"] == 30 and e["output_tokens"] == 13 for e in evs)
            assert len(state.requests) == 2

            # 2. Anthropic + --deny
            state.reset()
            rc, evs, err = run_probe("anthropic", base_url, cwd, "read note", "--deny")
            assert rc == 0, f"anthropic deny failed rc={rc} err={err} evs={evs}"
            assert any(e["type"] == "permission_request" and e["tool"] == "read_file" for e in evs)
            assert any(e["type"] == "tool_result" and e["is_error"] and "denied" in e["output"].lower() for e in evs)
            assert any(e["type"] == "turn_complete" and e["final_text"] == "SAW_ERROR" for e in evs)
            assert not any(READ_CONTENT.strip() in json.dumps(e) for e in evs)

            # 3. OpenAI + --approve
            state.reset()
            out_path = os.path.join(cwd, WRITE_REL)
            rc, evs, err = run_probe("openai", base_url, cwd, "write file", "--approve")
            assert rc == 0, f"openai approve failed rc={rc} err={err} evs={evs}"
            assert os.path.exists(out_path), "expected write_file to create file"
            with open(out_path, "r", encoding="utf-8") as f:
                assert f.read() == WRITE_CONTENT
            assert any(e["type"] == "permission_request" and e["tool"] == "write_file" for e in evs)
            assert any(e["type"] == "turn_complete" and e["final_text"] == "WRITE_OK" for e in evs)
            os.remove(out_path)

            # 4. OpenAI + --deny
            state.reset()
            rc, evs, err = run_probe("openai", base_url, cwd, "write file", "--deny")
            assert rc == 0, f"openai deny failed rc={rc} err={err} evs={evs}"
            assert not os.path.exists(out_path), "denied write_file must not create file"
            assert any(e["type"] == "tool_result" and e["is_error"] and "denied" in e["output"].lower() for e in evs)
            assert any(e["type"] == "turn_complete" and e["final_text"] == "WRITE_DENIED" for e in evs)

            # 5. Auth 401 redaction
            state.reset(force_401=True)
            rc, evs, err = run_probe("anthropic", base_url, cwd, "hello", "--approve")
            assert rc != 0, f"expected non-zero exit on 401, got {rc}"
            assert any(e["type"] == "turn_failed" and e["code"] == "unauthorized" for e in evs), f"evs={evs}"
            assert all("[REDACTED]" in e["message"] or SECRET_KEY not in e["message"] for e in evs if e["type"] == "turn_failed")

        print("ok: 5/5 direct inference end-to-end checks passed")
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
