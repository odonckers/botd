"""Compare new commands with independent PostgreSQL histories from the Rust actor."""

import json
import subprocess
import sys
from pathlib import Path

work = Path(sys.argv[1])
history = work / "history"
command_id = "00000000-0000-4000-8000-000000000061"


def run(rows, operation, arg="", deny=False):
    history.write_text("".join(json.dumps(row) + "\n" for row in rows))
    result = subprocess.run(
        [work / "check", history, operation, arg], capture_output=True, text=True
    )
    if deny:
        assert result.returncode == 1 and not result.stdout, result
        return
    assert result.returncode == 0, (operation, result.stderr)
    data = json.loads(result.stdout)
    if operation in ("worker", "recover", "plan", "follow", "start"):
        events = data if isinstance(data, list) else data["rows"]
        decoded = [json.loads(event) for event in events]
        if isinstance(data, list):
            return decoded
        data["rows"] = decoded
    return data


def plan(rows, thread, command):
    body = dict(method="thread_command", thread=thread, command_id=command_id,
                command=command)
    return run(rows, "plan", json.dumps(body))


def verify(rows):
    def position(kind):
        return next(i for i, row in enumerate(rows) if row["payload"]["type"] == kind)

    submit = position("task_submitted")
    event = rows[submit]["payload"]
    body = dict(method="submit_task", command_id="00000000-0000-0000-0000-00000000c001",
                bot="alice", prompt="Work 1.")
    assert run(rows[:submit], "plan", json.dumps(body))["rows"] == [event]
    assert run(rows[:submit + 1], "plan", json.dumps(body))["rows"] == []
    follow = position("task_ordered") - 1
    body.update(command_id="00000000-0000-0000-0000-00000000c002", prompt="Follow up.",
                after=[dict(task=event["task"], kind="start_after")])
    assert run(rows[:follow], "plan", json.dumps(body))["rows"] == [
        rows[follow]["payload"], rows[follow + 1]["payload"]
    ]
    for idx, row in enumerate(rows):
        fact = row["payload"]
        if fact["type"] == "turn_starting":
            assert run(rows[:idx], "start", row["stream"].split(":")[1]) == [fact]
        if (fact["type"] in ("task_started", "interrupt_requested")
                or (fact["type"] == "turn_queued" and "carries" in fact)
                or (fact["type"] == "inbox_queued" and fact["source"]["type"] == "task")):
            actual = run(rows[:idx], "follow")
            # Different actors can owe a batch at the same global cursor.
            # Consume the other stream's exact Rust rows first, keeping its
            # local versions, then require the original transition.
            prefix = rows[:idx]
            while actual != [fact]:
                candidates = [r for r in rows[idx + 1:] if r["payload"] == actual[0]]
                assert candidates and candidates[0]["stream"] != row["stream"], (actual, fact)
                sibling = candidates[0]["stream"]
                future = [r for r in rows[idx + 1:] if r["stream"] == sibling]
                assert [r["payload"] for r in future[:len(actual)]] == actual
                for entry in future[:len(actual)]:
                    prefix.append(dict(entry, sequence=len(prefix) + 1))
                assert len(prefix) < len(rows)
                actual = run(prefix, "follow")
        if fact["type"] == "task_cancelled":
            cancel = dict(method="bot_command", bot=row["stream"].split(":")[1],
                          command_id=command_id,
                          command=dict(command="cancel_task", task=fact["task"]))
            assert run(rows[:idx], "plan", json.dumps(cancel))["rows"] == [fact]
            assert run(rows, "plan", json.dumps(cancel))["rows"] == []
        if fact["type"] == "turn_finishing" and fact["outcome"]["kind"] == "interrupted":
            thread = row["stream"].split(":")[1]
            batch = run(rows[:idx], "recover", thread)
            expected = []
            for item in rows[idx:]:
                if item["stream"] == row["stream"]:
                    expected.append(item["payload"])
                    if item["payload"]["type"] == "turn_settled":
                        break
            assert batch == expected, (batch, expected)
    i = position("decision_answered")
    j = position("worker_started")
    worker = rows[j]["payload"]
    parent = worker["parent"]
    decision = rows[i]["payload"]["decision"]
    key = f"{parent}:{decision}"
    approve = dict(type="answer_decision", decision=decision,
                   answer=dict(kind="choose", option="approve"))
    deny = dict(approve, answer=dict(kind="choose", option="deny"))
    run(rows[:i], "worker", key, deny=True)
    assert plan(rows[:i], parent, approve)["rows"] == [rows[i]["payload"]]
    assert plan(rows[:j], parent, approve)["rows"] == []
    stale = plan(rows[:j], parent, deny)
    assert stale["result"]["rejection"] == dict(type="decision_not_open",
                                                 decision=decision, ended="answered")
    assert not stale["rows"]
    assert run(rows[:j], "worker", key) == [worker]
    run(rows[:j + 1], "worker", key, deny=True)
    binding = [r["payload"] for r in rows if r["stream"] == "thread:" + worker["thread"]][:2]
    assert run(rows[:j + 1], "follow") == binding
    altered = json.loads(json.dumps(rows))
    altered[i]["payload"]["answer"]["option"] = "deny"
    run(altered, "shell", deny=True)
    shell = run(rows, "shell")
    assert len(shell["threads"]) == 3 and len(shell["tasks"]) == 2
    assert not shell["agent_decisions"]
    for s in shell["threads"]:
        thread = run(rows, "thread", s["id"])["stream"]
        stream = [r for r in rows if r["stream"] == "thread:" + s["id"]]
        assert thread["version"] == stream[-1]["version"]
        assert [t["id"] for t in thread["thread"]["turns"]] == [
            r["payload"]["turn"] for r in stream if r["payload"]["type"] == "turn_queued"
        ]
    for index, row in enumerate(rows):
        event = row["payload"]
        if event["type"] != "request_resolved":
            continue
        thread = row["stream"].split(":")[1]
        request = event["request"]
        answer = dict(type="answer_request", request=request,
                      answer=dict(kind="choose", option="allow"))
        if event["resolution"]["kind"] == "answered":
            assert plan(rows[:index], thread, answer)["rows"] == [event]
            assert plan(rows, thread, answer)["rows"] == []
            answer["answer"]["option"] = "deny"
        stale = plan(rows, thread, answer)
        assert stale["result"]["rejection"] == dict(type="request_not_open", request=request)
        assert not stale["rows"]
    print(rows[0]["host"], len(rows), "rows matched")


all_rows = [json.loads(line) for line in (work / "rows").read_text().splitlines()]
for host in ("ridge", "river"):
    verify([row for row in all_rows if row["host"] == host])

# Store qualification history before the extra post-restore trust and minimal session.
golden = json.loads(Path("crates/botd-domain/tests/golden/events-v4.json").read_text())
order = [0, 1, 5, 2, 3, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 20, 21, 22, 23,
         24, 25, 26, 30, 38, 43, 49, 53, 54, 57]
versions = {}
history_rows = []
for sequence, index in enumerate(order, 1):
    event = golden[index]
    stream = event["stream"]
    versions[stream] = versions.get(stream, 0) + 1
    history_rows.append(dict(sequence=sequence, stream=stream, version=versions[stream],
                             schema_version=4, payload=event["payload"], recorded_at=sequence))
shell = run(history_rows, "shell")
assert len(history_rows) == 29 and len(shell["bots"]) == 1
assert shell["bots"][0]["name"] == "boss"
assert shell["bots"][0]["standing_thread"] == golden[10]["payload"]["thread"]
assert shell["threads"][0]["status"] == "idle" and not shell["decisions"]
thread = run(history_rows, "thread", golden[5]["stream"].split(":")[1])["stream"]["thread"]
assert [t["state"]["phase"] for t in thread["turns"]] == ["settled", "cancelled"]
assert thread["items"][1]["outcome"]["status"] == "interrupted"
assert thread["items"][2]["outcome"]["result"]["output"] == ""
assert thread["requests"][0]["resolution"]["kind"] == "answered"
print("PASS 29 store events including rename and revival")
