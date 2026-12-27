"""Run python3 test_tasks.py STORE_SCHEMA after building the integrated daemon and fixture."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import test_wire as wire
import test_wire_isolated


def exercise(home, db):
    env = dict(HOME=str(home), USER="tester", XDG_STATE_HOME=str(home / "s"),
               XDG_RUNTIME_DIR=str(home / "r"), BOTD_DATABASE_URL=db)
    path = home / "r/botd/server.sock"
    bot = wire.uid()

    def commit(version, *events):
        subprocess.run([wire.BIN.parent / "qualification/fixture", "bot:" + bot,
                        str(version), wire.uid(), *map(json.dumps, events)],
                       env=dict(env, BOTD_FIXTURE_DATABASE=db), check=True, timeout=8)

    commit(0, dict(type="bot_registered", name="chief"),
           dict(type="standing_thread_opened", thread=wire.uid(), profile="local"))
    proc = wire.start(env, path)
    try:
        client = wire.Client(path)
        client.hello()
        prompt = 'Check "α"\nsecond line'
        submit = dict(command_id=wire.uid(), bot="chief", prompt=prompt, title="Review")
        client.request(1, "submit_task", **submit)
        task = client.result(1)["task"]
        client.request(2, "read_task", task=task)
        result = client.result(2)
        at = result["task"]["summary"]["created_at"]
        assert isinstance(at, int) and at > 0
        summary = dict(id=task, bot=bot, phase="queued", title="Review", journal_len=0,
                       threads=[], needs_user=False, open_decisions=0, created_at=at,
                       updated_at=at, after=[], waiting_on=[])
        assert result == dict(kind="task", task=dict(summary=summary, brief=prompt,
                                                     journal=[], subtasks=[])), result
        client.request(12, "subscribe", target=dict(kind="shell"), subscription=1)
        assert client.read()["body"]["tasks"] == [result["task"]["summary"]]
        assert client.result(12)["kind"] == "subscribed"
        client.request(13, "unsubscribe", subscription=1)
        assert client.result(13)["kind"] == "unsubscribed"
        for key, code in [(wire.uid(), "no_such_task"), ("bad", "malformed")]:
            client.request(3, "read_task", task=key)
            error = client.read()
            assert (error["type"], error["id"], error["code"]) == ("error", 3, code)
        client.close()
    finally:
        wire.stop(proc)

    proc = wire.start(env, path)
    try:
        client = wire.Client(path)
        assert client.hello()["high_water"] == 3
        client.request(4, "submit_task", **submit)
        assert client.result(4)["task"] == task
        client.request(5, "read_task", task=task)
        assert client.result(5) == result
        client.request(6, "submit_task", **dict(submit, command_id=wire.uid(),
                                               after=[dict(task=task, kind="start_after")]))
        next_task = client.result(6)["task"]
        client.request(7, "read_task", task=task)
        assert client.result(7)["task"]["before"] == [next_task]
        cancel = dict(bot=bot, command_id=wire.uid(),
                      command=dict(command="cancel_task", task=next_task))
        client.request(8, "bot_command", **cancel)
        assert client.result(8)["result"] == "accepted"
        client.request(9, "read_task", task=next_task)
        assert client.result(9)["task"]["outcome"] == dict(result="cancelled")
        client.close()
    finally:
        wire.stop(proc)

    first, second = sorted([wire.uid(), wire.uid()])
    report = dict(type="task_reported", task=task, line='Working "now"')
    child = dict(type="subtask_created", parent=task, title="Part", brief="Details")
    done = dict(result="done", summary="Complete")
    failed = dict(result="failed", reason="Stopped")
    # Cross the daemon's 512-row replay boundary with identical timestamps.
    commit(6, dict(type="task_started", task=task), *([report] * 510))
    commit(517, dict(report, line="Last"),
           dict(child, task=second), dict(child, task=first),
           dict(type="task_finished", task=second, outcome=failed),
           dict(type="task_finished", task=first, outcome=done),
           dict(type="task_finished", task=task, outcome=done))
    proc = wire.start(env, path)
    try:
        client = wire.Client(path)
        client.hello()
        client.request(10, "read_task", task=task.upper())
        detail = client.result(10)["task"]
        assert detail["journal"] == [dict(at=123456789, line=line)
                                     for line in [report["line"]] * 510 + ["Last"]]
        assert detail["summary"]["journal_len"] == 511 and "doing" not in detail["summary"]
        assert detail["outcome"] == done and "before" not in detail
        assert detail["subtasks"] == [first, second], detail
        client.request(11, "read_task", task=second)
        part = client.result(11)["task"]
        assert part["brief"] == "Details" and part["outcome"] == failed
        assert part["summary"]["parent"] == task
        client.close()
    finally:
        wire.stop(proc)


if __name__ == "__main__":
    if len(sys.argv) == 2:
        schema = str(Path(sys.argv[1]).resolve(strict=True))
        with tempfile.TemporaryDirectory() as tmp:
            # The isolated launcher executes test_wire.py in its working directory.
            Path(tmp, "test_wire.py").symlink_to(Path(__file__).resolve())
            os.chdir(tmp)
            sys.argv[1] = schema
            status = test_wire_isolated.main()
        sys.exit(status)
    os.chdir(Path(__file__).resolve().parent)
    wire.BIN = Path(os.environ.get("BOTD_BIN", "botd")).resolve()
    wire.exercise = exercise
    wire.qualify(sys.argv[1])
    print("Task Wire checks passed")
    os.write(int(sys.argv[2]), b"+")
