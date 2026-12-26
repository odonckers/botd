"""Exercise the compiled daemon with a synthetic Heme Chat server and disposable SQL."""
from functools import partial
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import time

if not __debug__:
    sys.exit("Assertions required")
import test_dispatch
import test_wire as wire


def exercise(mode, home, db):
    sys.path.insert(0, str(Path(sys.argv[4], "runner/runtime")))
    from http_test import Handler, ThreadingHTTPServer

    root = home / "project"
    root.mkdir(mode=0o700)
    (root / "note.txt").write_text("cloud lab example\n")

    class Observed(Handler):
        def do_POST(self):
            entry, = ledger.glob("*.json")
            rec = json.loads(entry.read_text())
            claim = sql("SELECT command_id FROM pending_effects WHERE kind='harness.start_turn' "
                        "AND attempts=1 AND last_error='dispatch claimed'")
            assert claim and len(claim.splitlines()) == 1
            assert rec["thread"] == thread and rec["turn"] == turn
            assert rec["pid"] == rec["pgid"] == os.getpgid(rec["pid"])
            assert any(e.get("turn") == turn and e["type"] == "turn_running" for e in events())
            seen.append((rec, claim))
            super().do_POST()

    seen = []
    server = ThreadingHTTPServer(("127.0.0.1", 0), Observed)
    server.mode, server.posts = "once", []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = dict(HOME=str(home), USER="tester", XDG_STATE_HOME=str(home / "s"),
               XDG_RUNTIME_DIR=str(home / "r"), BOTD_DATABASE_URL=db,
               BOTD_HEME_ROOT=str(root), BOTD_HEME_GATE=sys.argv[2], BOTD_HEME_BIN=sys.argv[1],
               BOTD_HEME_PORT=str(server.server_port), BOTD_HEME_MODEL="fixture-model",
               BOTD_HEME_FOLLOWUP="1", BOTD_HEME_PROFILE="fixture-profile")
    path = home / "r/botd/server.sock"
    ledger = home / "s/botd/processes"
    project = wire.uid()

    def sql(query):
        return subprocess.check_output(["psql", "-XAt", "-v", "ON_ERROR_STOP=1", db, "-c", query], text=True).strip()

    def events():
        return [json.loads(x) for x in sql("SELECT payload FROM events ORDER BY sequence").splitlines()]

    def command(cmd, project_command=False, key=None):
        key = key or wire.uid()
        method = "project_command" if project_command else "thread_command"
        target = dict(project=project) if project_command else dict(thread=thread)
        client.request(1, method, command_id=key, command=cmd, **target)
        result = client.result(1)
        assert result["result"] == "accepted", result
        return key

    def connect():
        proc = wire.start(env, path)
        client = wire.Client(path)
        client.hello()
        return proc, client

    def rows(t):
        return [e for e in events() if e.get("turn") == t]

    def wait(kind):
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            assert proc.poll() is None
            current = rows(turn)
            for e in current:
                if e["type"] == kind:
                    return e
            time.sleep(.05)
        kinds = [e["type"] for e in current]
        if turn != first and kinds == ["turn_queued"] and len(server.posts) == 2:
            raise AssertionError(f"{mode}: prompt 2 queued only, 2 POSTs, registrations={len(list(ledger.glob('*.json')))}, pending={sql('SELECT count(*) FROM pending_effects')}")
        raise AssertionError((mode, kind, current, len(server.posts)))

    def receipt(key):
        value = sql(f"SELECT first_sequence,end_sequence FROM command_receipts WHERE command_id='{key}' AND rejection IS NULL")
        assert value and len(value.splitlines()) == 1, key
        return value

    def retry(cmd, key):
        before = receipt(key)
        command(cmd, key=key)
        assert receipt(key) == before

    def check(outcome, text, option):
        r = rows(turn)
        kinds = [e["type"] for e in r]
        for kind in ("turn_queued", "turn_running", "turn_finishing", "turn_settled"):
            assert kinds.count(kind) == 1, r
        assert [e["outcome"]["kind"] for e in r if e["type"] == "turn_finishing"] == [outcome]
        assert kinds.count("request_opened") == kinds.count("request_resolved") == int(bool(option))
        if option:
            resolution, = [e for e in r if e["type"] == "request_resolved"]
            assert resolution["request"] == req
            if option == "expired":
                assert resolution["resolution"]["kind"] == "expired"
            else:
                assert resolution["resolution"]["kind"] == "answered"
                assert resolution["resolution"]["answer"] == dict(kind="choose", option=option)
        items = [e for e in r if e["type"] == "item_recorded"]
        replies = [e["content"]["text"] for e in items if e["content"]["kind"] == "assistant_message"]
        assert replies == ([text] if text else []), r
        reads = [e["item"] for e in items if e["content"]["kind"] == "tool"]
        assert len(reads) == int(bool(option))
        if option == "once":
            close, = [e for e in r if e["type"] == "item_closed" and e["item"] == reads[0]]
            assert close["outcome"]["status"] == "completed"
            assert close["outcome"]["result"]["is_error"] is False
        assert not sql("SELECT kind FROM pending_effects")
        receipt(seen[-1][1])
        return r

    def history():
        for url, headers, _ in server.posts:
            assert url == "/v1/chat/completions" and "Authorization" not in headers
        return json.loads(server.posts[-1][2])["messages"][1:]

    def crash():
        client.close()
        proc.kill()
        proc.wait(timeout=5)
        if sys.platform == "linux":
            threading.Thread(target=os.waitpid, args=(seen[-1][0]["pid"], 0), daemon=True).start()
        return connect()

    def closed():
        assert not list(ledger.glob("*.json"))
        try:
            os.getpgid(seen[0][0]["pid"])
        except ProcessLookupError:
            return
        raise AssertionError("worker still present")

    def no_resume(count):
        closed()
        msg, sent = send("Must stay queued")
        retry(msg, sent)
        time.sleep(.25)
        assert [e["type"] for e in rows(turn)] == ["turn_queued"]
        assert not sql("SELECT kind FROM pending_effects")
        assert len(server.posts) == count
        closed()

    proc, client = connect()
    try:
        thread, first = wire.uid(), wire.uid()
        turn = first
        command(dict(type="create", root=str(root), title="Fixture"), True)
        command(dict(type="trust"), True)
        command(dict(type="create", project=project, title="Example", profile="fixture-profile",
                     model=dict(model="fixture-model"), tools=["read"], permission_mode="approval_required"))
        def send(text):
            msg = dict(type="send_message", item=wire.uid(), turn=turn, message=dict(text=text))
            return msg, command(msg)
        msg, sent = send("Read note.txt")
        req = wait("request_opened")["request"]
        assert len(server.posts) == 1
        choice = dict(type="answer_request", request=req, answer=dict(kind="choose", option="once"))
        key = command(choice)
        retry(choice, key)
        wait("turn_settled")
        retry(msg, sent)
        original = check("completed", "café 雪", "once")
        assert len(server.posts) == 2 and seen[0] == seen[1]
        prior = history()
        user, assistant, tool = prior
        assert user == dict(role="user", content="Read note.txt")
        call, = assistant["tool_calls"]
        assert assistant["role"] == "assistant" and call["id"] == "call_1"
        assert call["function"]["name"] == "read" and json.loads(call["function"]["arguments"]) == {"path":"note.txt"}
        assert tool["role"] == "tool" and tool["tool_call_id"] == call["id"]
        assert "1: cloud lab example" in tool["content"]
        print(mode, "first approved read settled once", flush=True)

        (root / "note.txt").write_text("changed sentinel\n")
        entry, = ledger.glob("*.json")
        assert json.loads(entry.read_text()) == seen[0][0]
        turn = wire.uid()
        if mode in ("park-crash", "expiry", "revoke"):
            if mode == "park-crash":
                proc, client = crash()
            else:
                client.close()
                if mode == "revoke":
                    client = wire.Client(path)
                    client.hello()
                    command(dict(type="untrust"), True)
                    client.close()
                started = time.monotonic()
                deadline = started + (34 if mode == "expiry" else 4)
                while entry.exists() and time.monotonic() < deadline:
                    time.sleep(.1)
                if mode == "expiry":
                    assert time.monotonic() - started >= 27
                assert proc.poll() is None
                client = wire.Client(path)
                client.hello()
            no_resume(2)
            assert rows(first) == original
            print(mode, "passed", flush=True)
            return
        if mode == "text":
            # A different session must not inherit the parked process.
            owner, thread = thread, wire.uid()
            command(dict(type="create", project=project, title="Other", profile="fixture-profile",
                         model=dict(model="fixture-model"), tools=["read"], permission_mode="approval_required"))
            send("Unrelated prompt")
            time.sleep(.15)
            assert [e["type"] for e in rows(turn)] == ["turn_queued"] and len(server.posts) == 2
            command(dict(type="cancel_queued_turn", turn=turn))
            thread, turn = owner, wire.uid()
        server.mode = "ordered" if mode == "text" else "again"
        follow = "Read note.txt again" if mode != "text" else "Repeat it"
        msg, sent = send(follow)
        retry(msg, sent)
        wait("turn_running")
        if mode != "text":
            req = wait("request_opened")["request"]
            assert req != choice["request"]
            retry(choice, key)
            assert not any(e["type"] == "request_resolved" for e in rows(turn))
            assert len(server.posts) == 3
            if mode == "interrupt":
                cancel = dict(type="interrupt", turn=turn)
                retry(cancel, command(cancel))
            elif mode == "active-crash":
                proc, client = crash()
            else:
                deny = dict(type="answer_request", request=req, answer=dict(kind="choose", option="reject"))
                retry(deny, command(deny))
        wait("turn_settled")
        retry(msg, sent)
        assert len(server.posts) == len(seen) == 3
        assert history() == prior + [dict(role="assistant", content="café 雪"), dict(role="user", content=follow)]
        assert seen[2][1] != seen[0][1]
        for field in ("pid", "pgid", "start_time", "thread", "server", "program"):
            assert seen[2][0][field] == seen[0][0][field]
        if mode == "text":
            current = check("completed", "café 3 雪", None)
        else:
            current = check("interrupted", None, "reject" if mode == "fresh" else "expired")
        closed()
        assert rows(first) == original and "café 雪" not in str(current)
        assert "changed sentinel" not in str(events()) and len(server.posts) == 3
        assert {e["item"] for e in original if "item" in e}.isdisjoint(
            e["item"] for e in current if "item" in e)
        last = turn
        turn = wire.uid()
        no_resume(3)
        # Restart cannot revive the closed session or resend a receipted prompt.
        client.close()
        wire.stop(proc)
        proc, client = connect()
        retry(msg, sent)
        retry(choice, key)
        time.sleep(.3)
        assert rows(first) == original and rows(last) == current
        assert [e["type"] for e in rows(turn)] == ["turn_queued"]
        assert len(server.posts) == 3 and not list(ledger.glob("*.json"))
        assert not sql("SELECT kind FROM pending_effects")
        print(mode, "passed", flush=True)
    finally:
        client.close()
        if proc.poll() is None:
            wire.stop(proc)
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    cases = [partial(exercise, mode) for mode in ("text", "fresh", "interrupt", "active-crash", "park-crash", "revoke", "expiry")]
    sys.exit(test_dispatch.main(cases, "839142306ac996a771b8fda86c7ade3ac4228708"))
