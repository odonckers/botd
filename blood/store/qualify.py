"""Standalone acceptance on disposable local sockets, with no inherited PG settings."""
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess as sp
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parent
FIXTURES = ROOT.parents[1] / "crates/botd-domain/tests/golden/events-v4.json"
GOLDEN = json.loads(FIXTURES.read_text())
PROJECT = GOLDEN[0]["stream"]
THREAD = GOLDEN[5]["stream"]
CREATE, RENAME, TRUST = [json.dumps(r["payload"]) for r in GOLDEN[:3]]
START = json.dumps(GOLDEN[5]["payload"])


def build(work):
    sp.run(["blood", "build", "-o", str(work / "admin")], cwd=ROOT / "admin", check=True)
    # Exercise a second package through the same public port the daemon uses.
    (work / "workspace.blood").write_text(
        'Workspace { members: ["store", "drill"], toolchain: "0.0.22" }\n')
    (work / "store").mkdir()
    for path in ROOT.glob("?*.blood"):
        data = path.read_text().replace('    toolchain: "0.0.22"\n', '')
        (work / "store" / path.name).write_text(data)
    shutil.copytree(ROOT / "drill", work / "drill")
    sp.run(["blood", "build", "-o", str(work / "writer")], cwd=work / "drill", check=True)


def run(*args, **kw):
    return sp.run(args, check=True, text=True, stdout=sp.PIPE, **kw).stdout.strip()


def sql(statement, db="lab"):
    return run("psql", "-XqAtw", "-v", "ON_ERROR_STOP=1", "-d", db, "-c", statement)


def wait_for(predicate):
    deadline = time.monotonic() + 10
    while not predicate():
        if time.monotonic() > deadline:
            raise TimeoutError("database did not reach the requested state")
        time.sleep(.02)


def drill(work, socket):
    writer = [work / "writer", socket]
    def reject(reason, *args):
        p = sp.run([*writer, *args], text=True, capture_output=True)
        assert p.returncode != 0 and reason in p.stderr, (p.stdout, p.stderr)

    def batch(n, version, *payloads, stream=PROJECT, rejection="", ack="return"):
        return [stream, str(uuid.UUID(int=n)), str(version), rejection, ack, *payloads]

    run("createdb", "lab")
    run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "lab", "-f", ROOT / "initialize.sql")
    reject("Conflict", *batch(1, 1, CREATE))
    assert sql("select count(*) from events") == "0"
    reject("WrongLog", "wrong")
    assert run(*writer, *batch(1, 0, CREATE)) == "1 2 false"
    reject("Invalid", *batch(2, 1, RENAME, "{}"))
    assert sql("select count(*) from events") == "1"
    reject("Taken", *batch(1, 0, START, stream=THREAD))
    print("PASS stale version, foreign cursor, partial batch rollback, command collision")

    # Freeze the receipt INSERT after the event INSERT. Reap the backend
    # before releasing SHARE so a disconnected client cannot finish the tx.
    lock = sp.Popen(["psql", "-XqAtw", "-d", "lab"], text=True, stdin=sp.PIPE, stdout=sp.PIPE)
    lock.stdin.write("BEGIN; LOCK command_receipts IN SHARE MODE; SELECT pg_backend_pid();\n")
    lock.stdin.flush()
    pid = int(lock.stdout.readline())
    child = sp.Popen([*writer, *batch(2, 1, RENAME)])
    try:
        blocked = f"select pid from pg_stat_activity where {pid}=any(pg_blocking_pids(pid)) and query like 'INSERT INTO public.command_receipts%'"
        wait_for(lambda: sql(blocked))
        backend = int(sql(blocked))
        reject("Busy", "read")
        child.kill()
        child.wait()
        assert sql(f"select pg_terminate_backend({backend},3000)") == "t"
    finally:
        lock.communicate("ROLLBACK;\n", timeout=5)
        if child.poll() is None:
            child.kill()
            child.wait()
    assert sql("select count(*) from command_receipts") == "1"
    assert len(run(*writer, "read").splitlines()) == 1

    child = sp.Popen([*writer, *batch(2, 1, RENAME, ack="wait")], stdin=sp.PIPE)
    try:
        wait_for(lambda: sql("select count(*) from command_receipts") == "2")
        assert child.poll() is None
    finally:
        child.kill()
        child.communicate()
    assert run(*writer, *batch(2, 1, RENAME)) == "2 3 true"
    print("PASS writer exclusion, crash before commit, lost acknowledgement")
    assert run(*writer, *batch(3, 0, START, stream=THREAD)) == "3 4 false"
    assert run(*writer, *batch(4, 2)) == "4 4 false"
    rejection = '{"type":"already_exists"}'
    assert run(*writer, *batch(5, 2, rejection=rejection)) == "0 0 false " + rejection
    assert run(*writer, *batch(5, 2)) == "0 0 true " + rejection
    assert run(*writer, *batch(6, 2, TRUST, json.dumps(GOLDEN[3]["payload"]))) == "4 6 false"
    assert run(*writer, *batch(1, 0, CREATE)) == "1 2 true"
    rows = run(*writer, "read")
    parsed = list(map(json.loads, rows.splitlines()))
    assert [r["version"] for r in parsed] == [1, 2, 1, 3, 4]
    assert [r["sequence"] for r in parsed] == list(range(1, 6))
    assert [r["payload"] for r in parsed] == [GOLDEN[i]["payload"] for i in (0, 1, 5, 2, 3)]
    print("PASS independent streams, empty, rejected, multi-event, delayed retry")
    return rows


def recovery(work, socket, rows):
    def admin(db, *args, ok=True):
        proc = sp.run([work / "admin", *args], env=dict(os.environ, PGDATABASE=db),
                      text=True, capture_output=True)
        assert (proc.returncode == 0) == ok, (proc.returncode, proc.stderr)

    def restore(db, name, archive, ok=False):
        admin(db, "restore", archive, work / name, ROOT / "admin", ok=ok)

    # Simulate a dump that contains the activity login cache.
    sql("insert into meta values ('log_login_password','fixture')")
    admin("lab", "backup", work / "archive")
    dump = work / "archive/store.dump"
    admin("lab", "backup", work / "archive", ok=False)
    restore("lab", "busy", dump)
    assert run(work / "writer", socket, "read") == rows
    run("createdb", "fresh")
    run("createdb", "bad")
    sql("create table unrelated(id int)", "bad")
    run("pg_dump", "-Fc", "-f", work / "bad.dump", "bad")
    restore("fresh", "rollback", work / "bad.dump")
    assert sql("select count(*) from pg_class where relnamespace='public'::regnamespace", "fresh") == "0"
    restore("fresh", "restore", dump, ok=True)
    assert sql("select count(*) from meta where key='log_login_password'", "fresh") == "0"
    assert sql("select count(*) from pg_proc where proname='botd_make_reader' and proacl is not null", "fresh") == "1"
    assert sql("select count(*) from command_receipts", "fresh") == "6"
    # Switch only disposable database names, retaining the original for comparison.
    sql("alter database lab rename to original", "postgres")
    sql("alter database fresh rename to lab", "postgres")
    assert run(work / "writer", socket, "read") == rows
    assert run(work / "writer", socket, PROJECT, str(uuid.UUID(int=7)), "4", "", "return",
               TRUST) == "6 7 false"
    assert sql("select max(sequence) from events", "original") == "5"
    print("PASS nonempty refusal, invalid archive rollback, restore, prefix equality, next write")


def main():
    if not __debug__ or os.getuid() == 0:
        raise SystemExit("Run as a non-root user with Python assertions enabled")
    for key in list(os.environ):
        if key.startswith("PG"):
            del os.environ[key]
    bindir = Path(run("pg_config", "--bindir"))
    os.environ["PATH"] = f"{bindir}:" + os.environ["PATH"]
    lib = run("pg_config", "--libdir")
    os.environ["LIBRARY_PATH"] = lib + os.pathsep + os.environ.get("LIBRARY_PATH", lib)
    with tempfile.TemporaryDirectory(prefix="botd-", dir="/tmp") as directory:
        work = Path(directory)
        build(work)
        password = secrets.token_hex(24)
        (work / "pw").write_text(password)
        (work / "pass").write_text("*:*:*:*:" + password + "\n")
        (work / "pass").chmod(0o600)
        socket = work / "socket"
        socket.mkdir()
        os.environ.update(PGHOST=str(socket), PGPASSFILE=str(work / "pass"), PGUSER="labowner")
        run("initdb", "-D", work / "db", "-U", "labowner", "--locale=C", "-E", "UTF8",
            "--auth=scram-sha-256", "--pwfile", work / "pw")
        control = ["pg_ctl", "-D", work / "db", "-l", work / "log", "-w"]
        run(*control, "-o", f"-k {socket} -h ''", "start")
        try:
            print(sql("select version()", "postgres"))
            rows = drill(work, socket)
            run(*control, "-m", "immediate", "restart")
            assert run(work / "writer", socket, "read") == rows
            print("PASS WAL recovery after immediate server stop")
            recovery(work, socket, rows)
        finally:
            run(*control, "-m", "fast", "stop")


if __name__ == "__main__":
    main()
