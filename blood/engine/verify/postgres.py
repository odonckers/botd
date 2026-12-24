"""Build a native consumer against a pinned store. Use a private disposable cluster."""

import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import uuid

STORE = "637ce5c19d2b8d156d00114a9a3625bf673864f6"
ROOT = Path(__file__).resolve().parents[1]


def run(*args, **kw):
    return subprocess.run(args, check=True, text=True, stdout=subprocess.PIPE, **kw).stdout.strip()


def build(work):
    (work / "workspace.blood").write_text(
        'Workspace { members: ["engine","store","probe"], toolchain: "0.0.22" }\n')
    for name in ("engine", "store", "probe"):
        (work / name).mkdir()
    for path in ROOT.glob("?*.blood"):
        (work / "engine" / path.name).write_text(
            path.read_text().replace('    toolchain: "0.0.22"\n', ''))
    for file in run("git", "ls-tree", "--full-tree", "--name-only", STORE + ":blood/store", cwd=ROOT).splitlines():
        if file.endswith(".blood") or file == "initialize.sql":
            data = run("git", "show", f"{STORE}:blood/store/{file}", cwd=ROOT)
            (work / "store" / file).write_text(data.replace('    toolchain: "0.0.22"\n', '') + "\n")
    (work / "probe/package.blood").write_text('''Package {
    name: "probe"
    entry: "probe.main"
    deps: [Dep { name: "engine" }, Dep { name: "botd_store", allow_ffi: true }]
}
''')
    (work / "probe/main.blood").write_text((ROOT / "verify/store.blood.in").read_text())
    run("blood", "build", "probe.main", "-o", work / "consumer", cwd=work)


def exercise(work, control):
    def invoke(*args):
        return run(work / "consumer", work / "socket", *args)

    thread = "00000000-0000-4000-8000-000000000001"
    project, turn, request = [str(uuid.uuid4()) for _ in range(3)]

    def command(kind, number, **fields):
        cmd = str(uuid.UUID(int=number))
        target = dict(project=project) if kind == "project" else dict(thread=thread)
        body = dict(method=kind + "_command", command_id=cmd, command=fields, **target)
        return invoke("plan", cmd, json.dumps(body))

    def fact(kind, **fields):
        return invoke("fact", str(uuid.uuid4()), json.dumps(dict(type=kind, turn=turn, **fields)))

    def answer(n, option):
        return command("thread", n, type="answer_request", request=request,
                       answer=dict(kind="choose", option=option))

    assert command("project", 1, type="create", title="Lab", root="/lab") == "1 2 false"
    assert command("thread", 2, type="create", title="Session", project=project,
                   profile="lab", model=dict(model="test"), permission_mode="auto",
                   tools=[], origin="session") == "2 3 false"
    assert command("thread", 3, type="send_message", item=str(uuid.uuid4()), turn=turn,
                   message=dict(text="hello")) == "3 4 false"
    assert invoke("start") == "4 5 false"
    assert fact("turn_running") == "5 6 false"
    options = [dict(id=x, label=x) for x in ("allow", "deny")]
    assert fact("request_opened", request=request,
                details=dict(kind="approval", action="tool", summary="test", options=options)) == "6 7 false"
    assert json.loads(invoke("shell"))["decisions"][0]["request"] == request
    assert answer(4, "deny") == "7 8 false"
    assert invoke("claim") == "claimed"
    run(*control, "-m", "immediate", "restart")
    assert invoke("claim") == "already claimed"
    assert answer(4, "deny") == "7 8 true"
    assert answer(5, "deny") == "8 8 false"
    stale = json.loads(answer(6, "allow"))
    assert stale == dict(type="request_not_open", request=request)
    assert json.loads(answer(6, "allow")) == stale
    assert invoke("recover") == "8 10 false"
    shell = json.loads(invoke("shell"))
    assert not shell["decisions"] and shell["threads"][0]["status"] == "idle"
    assert run("psql", "-XAtw", "lab", "-c",
               "select count(*) from pending_effects where kind='harness.answer'") == "1"
    print("PASS native commit, WAL restart, one answer claim, stale receipt, recovery")


def main():
    if not __debug__ or os.getuid() == 0:
        raise SystemExit("Run unprivileged with assertions enabled")
    for key in list(os.environ):
        if key.startswith("PG"):
            del os.environ[key]
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        build(work)
        password = secrets.token_hex(24)
        (work / "pw").write_text(password)
        (work / "pass").write_text("*:*:*:*:" + password + "\n")
        (work / "pass").chmod(0o600)
        (work / "socket").mkdir()
        os.environ.update(PGHOST=str(work / "socket"), PGPASSFILE=str(work / "pass"), PGUSER="labowner")
        run("initdb", "-D", work / "db", "-U", "labowner", "--locale=C", "-E", "UTF8",
            "--auth=scram-sha-256", "--pwfile", work / "pw")
        control = ["pg_ctl", "-D", work / "db", "-l", work / "log", "-w"]
        run(*control, "-o", f"-k {work / 'socket'} -h ''", "start")
        try:
            run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "postgres",
                input=f"CREATE ROLE writer LOGIN NOSUPERUSER PASSWORD '{password}';")
            run("createdb", "-O", "writer", "lab")
            run("createdb", "-O", "writer", "golden")
            os.environ["PGUSER"] = "writer"
            run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "lab",
                "-f", work / "store/initialize.sql")
            run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "golden",
                "-f", work / "store/initialize.sql")
            golden = json.loads((ROOT.parents[1] / "crates/botd-domain/tests/golden/events-v4.json").read_text())
            versions, rows = {}, []
            for index in [0, 1, 5, 2, 3, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 20, 21, 22,
                          23, 24, 25, 26, 30, 38, 43, 49, 53, 54, 57]:
                stream = golden[index]["stream"]
                expected = versions.get(stream, 0)
                rows.append(json.dumps(dict(stream=stream, command_id=str(uuid.uuid4()), expected=expected,
                                            payload=json.dumps(golden[index]["payload"]))))
                versions[stream] = expected + 1
            shell = json.loads(run(work / "consumer", work / "socket", "golden", *rows))
            assert shell["bots"][0]["name"] == "boss"
            assert shell["bots"][0]["standing_thread"] == golden[10]["payload"]["thread"]
            assert shell["threads"][0]["status"] == "idle" and not shell["decisions"]
            print("PASS 29 committed store events, incremental and cold replay")
            exercise(work, control)
        finally:
            run(*control, "-m", "fast", "stop")


if __name__ == "__main__":
    main()
