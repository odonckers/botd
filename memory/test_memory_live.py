#!/usr/bin/env python3
"""Live Unix-socket integration test for `botd memory` over memlib."""

import hashlib
import json
import os
import shutil
import socket
import subprocess
import tempfile
import threading
import urllib.parse
import uuid

TOK_CHIEF = hashlib.sha256(b"tok-chief").hexdigest()
TOK_GUEST = hashlib.sha256(b"tok-guest").hexdigest()
SCOPES = {
    "chief": TOK_CHIEF,
    "guest": TOK_GUEST,
}


def http_response(status: int, reason: str, payload: dict) -> bytes:
    body = json.dumps(payload).encode("utf-8")
    head = (
        f"HTTP/1.1 {status} {reason}\r\n"
        f"Content-Type: application/json\r\n"
        f"Content-Length: {len(body)}\r\n"
        f"Connection: close\r\n"
        f"\r\n"
    ).encode("ascii")
    return head + body


class MockMemd:
    def __init__(self, sock_path: str):
        self.sock_path = sock_path
        self.records: dict[str, list[dict]] = {"chief": [], "guest": []}
        self.lock = threading.Lock()
        self.stop_event = threading.Event()
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.srv.bind(sock_path)
        os.chmod(sock_path, 0o600)
        self.srv.listen(16)
        self.srv.settimeout(0.2)
        self.thread = threading.Thread(target=self._serve, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.stop_event.set()
        self.thread.join(timeout=2)
        try:
            self.srv.close()
        except OSError:
            pass
        if os.path.exists(self.sock_path):
            os.unlink(self.sock_path)

    def _serve(self):
        while not self.stop_event.is_set():
            try:
                conn, _ = self.srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            try:
                self._handle(conn)
            finally:
                try:
                    conn.close()
                except OSError:
                    pass

    def _read_request(self, conn: socket.socket):
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = conn.recv(4096)
            if not chunk:
                return None
            buf += chunk
        head_raw, rest = buf.split(b"\r\n\r\n", 1)
        lines = head_raw.decode("utf-8").split("\r\n")
        method, path, _ = lines[0].split(" ", 2)
        headers: dict[str, str] = {}
        for line in lines[1:]:
            k, v = line.split(":", 1)
            headers[k.strip().lower()] = v.strip()
        length = int(headers.get("content-length", "0"))
        while len(rest) < length:
            chunk = conn.recv(4096)
            if not chunk:
                break
            rest += chunk
        return method, path, headers, rest[:length].decode("utf-8")

    def _handle(self, conn: socket.socket):
        req = self._read_request(conn)
        if req is None:
            return
        method, path, headers, body = req
        parsed = urllib.parse.urlsplit(path)
        route = parsed.path

        if method == "GET" and route == "/v1/capabilities":
            conn.sendall(http_response(200, "OK", {
                "protocol": "0.1",
                "priming": "0.6-draft",
                "server": {"name": "memd", "version": "0.1.0"},
                "calls": ["list", "read", "remember", "edit", "forget", "pin", "prime"],
            }))
            return

        agent = headers.get("memory-agent", "")
        auth = headers.get("authorization", "")
        expected = SCOPES.get(agent)
        if expected is None or auth != f"Bearer {expected}":
            conn.sendall(http_response(403, "Forbidden", {
                "error": {"code": "forbidden", "message": "scope denied"},
            }))
            return

        if method == "POST" and route == "/v1/memories":
            doc = json.loads(body)
            rec_id = str(uuid.uuid4())
            rec = {
                "id": rec_id,
                "mind": agent,
                "kind": doc.get("kind", "fact"),
                "content": doc.get("content", ""),
            }
            with self.lock:
                self.records[agent].append(rec)
            conn.sendall(http_response(201, "Created", {"id": rec_id}))
            return

        if method == "GET" and route == "/v1/memories":
            qs = urllib.parse.parse_qs(parsed.query)
            q = (qs.get("q", [""])[0]).lower()
            with self.lock:
                items = [
                    r for r in self.records[agent]
                    if q in r["content"].lower()
                ]
            conn.sendall(http_response(200, "OK", {"memories": items, "next": None}))
            return

        if method == "POST" and route == "/v1/prime":
            doc = json.loads(body)
            text = (doc.get("event", {}).get("text", "")).lower()
            with self.lock:
                hits = [
                    r["content"] for r in self.records[agent]
                    if text and text in r["content"].lower()
                ]
            conn.sendall(http_response(200, "OK", {
                "standing": {"text": ""},
                "cued": {"text": "\n".join(hits)},
                "recent": {"text": ""},
                "decision_id": str(uuid.uuid4()),
            }))
            return

        conn.sendall(http_response(404, "Not Found", {
            "error": {"code": "not_found", "message": "unknown route"},
        }))


def run_botd(botd_bin: str, args: list[str], env: dict[str, str]):
    return subprocess.run(
        [botd_bin, *args],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )


def main():
    botd_bin = os.environ.get("BOTD_BIN")
    assert botd_bin and os.path.isfile(botd_bin), f"BOTD_BIN missing: {botd_bin}"

    tmp = tempfile.mkdtemp(prefix="botd-mem-")
    try:
        sock = os.path.join(tmp, "memd.sock")
        env = dict(os.environ)
        env["HOME"] = tmp
        env["XDG_CONFIG_HOME"] = os.path.join(tmp, "cfg")
        env["XDG_DATA_HOME"] = os.path.join(tmp, "data")
        env["XDG_STATE_HOME"] = os.path.join(tmp, "state")
        env["XDG_RUNTIME_DIR"] = os.path.join(tmp, "run")

        server = MockMemd(sock)
        server.start()
        try:
            # 1. status reachable
            res = run_botd(botd_bin, ["memory", "status", "--socket", sock, "--json"], env)
            assert res.returncode == 0, f"status failed: {res.returncode} stdout={res.stdout!r} stderr={res.stderr!r}"
            st = json.loads(res.stdout)
            assert st["reachable"] is True, st
            assert st["server"] == "memd", st
            assert st["protocol"] == "0.1", st

            # 2. remember as chief
            res = run_botd(
                botd_bin,
                ["memory", "remember", "--socket", sock, "--agent", "chief", "--token", TOK_CHIEF, "Budget lives in ledger.csv"],
                env,
            )
            assert res.returncode == 0, f"remember failed: {res.returncode} stdout={res.stdout!r} stderr={res.stderr!r}"
            saved_id = res.stdout.strip()
            uuid.UUID(saved_id)

            # 3. recall as chief
            res = run_botd(
                botd_bin,
                ["memory", "recall", "--socket", sock, "--agent", "chief", "--token", TOK_CHIEF, "--json", "budget"],
                env,
            )
            assert res.returncode == 0, f"recall chief failed: {res.returncode} stdout={res.stdout!r} stderr={res.stderr!r}"
            chief_hits = json.loads(res.stdout)
            assert chief_hits == ["Budget lives in ledger.csv"], chief_hits

            # 4. recall as guest (isolation)
            res = run_botd(
                botd_bin,
                ["memory", "recall", "--socket", sock, "--agent", "guest", "--token", TOK_GUEST, "--json", "budget"],
                env,
            )
            assert res.returncode == 0, f"recall guest failed: {res.returncode} stdout={res.stdout!r} stderr={res.stderr!r}"
            guest_hits = json.loads(res.stdout)
            assert guest_hits == [], f"expected isolation, got {guest_hits}"

            # 5. prime as chief
            res = run_botd(
                botd_bin,
                ["memory", "prime", "--socket", sock, "--agent", "chief", "--token", TOK_CHIEF, "--json", "budget"],
                env,
            )
            assert res.returncode == 0, f"prime failed: {res.returncode} stdout={res.stdout!r} stderr={res.stderr!r}"
            primed = json.loads(res.stdout)
            assert primed["item_count"] >= 1, primed
            assert "Budget lives in ledger.csv" in primed["prompt_block"], primed
            assert primed["warning"] == "", primed
        finally:
            server.stop()

        # 6. offline status
        res = run_botd(botd_bin, ["memory", "status", "--socket", sock, "--json"], env)
        assert res.returncode == 1, f"offline status rc={res.returncode} stdout={res.stdout!r}"
        offline = json.loads(res.stdout)
        assert offline["reachable"] is False, offline
        assert offline["error"] != "", offline

        # 7. offline prime gracefully degrades
        res = run_botd(
            botd_bin,
            ["memory", "prime", "--socket", sock, "--agent", "chief", "--token", TOK_CHIEF, "--json", "budget"],
            env,
        )
        assert res.returncode == 0, f"offline prime failed: {res.returncode} stdout={res.stdout!r} stderr={res.stderr!r}"
        primed_off = json.loads(res.stdout)
        assert primed_off["item_count"] == 0, primed_off
        assert primed_off["warning"] != "", primed_off

        print("memory live test: PASS (7/7 checks)")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
