"""Standalone acceptance on disposable local sockets, with no inherited PG settings."""
import fcntl
import hashlib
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
    run("psql", "-Xqw", "-U", "labowner", "-d", "lab", "-v", "ON_ERROR_STOP=1", "-c",
        "REVOKE EXECUTE ON FUNCTION pg_try_advisory_lock(integer,integer), pg_try_advisory_xact_lock(integer,integer) FROM PUBLIC")
    assert sql("select current_setting('is_superuser'), has_function_privilege('pg_try_advisory_lock(integer,integer)','execute')") == "off|f"
    print("PASS non-superuser with session advisory locks denied")
    run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "lab", "-f", ROOT / "initialize.sql")
    catalog = run("psql", "-XqAtw", "-v", "ON_ERROR_STOP=1", "-d", "lab", "-f", ROOT / "catalog.sql")
    golden = ROOT.parents[1] / "crates/botd-store/tests/golden/schema.txt"
    assert catalog == golden.read_text().strip()
    print("PASS pinned catalog including columns, views, constraints, indexes, triggers and functions")
    failure = sp.run([*writer, "read"], capture_output=True, text=True,
                     env=dict(os.environ, PGPASSFILE=str(work / "absent")))
    assert failure.returncode != 0 and "Connect" in failure.stderr
    assert (work / "pw").read_text() not in failure.stderr
    assert sp.run(["psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "lab",
                   "-f", ROOT / "initialize.sql"], capture_output=True).returncode != 0
    reject("Conflict", *batch(1, 1, CREATE))
    assert sql("select count(*) from events") == "0"
    reject("WrongLog", "wrong")
    # Withdraw permission only after PostgreSQL confirms the writer is waiting.
    permit = socket / "allow"
    permit.touch()
    guarded = batch(1, 0, CREATE, ack="guard")
    with sp.Popen(["psql", "-XqAtw", "-d", "lab"], text=True, stdin=sp.PIPE, stdout=sp.PIPE) as gate:
        gate.stdin.write("BEGIN; LOCK botd_write_lock IN EXCLUSIVE MODE; SELECT pg_backend_pid();\n")
        gate.stdin.flush()
        blocker = int(gate.stdout.readline())
        child = sp.Popen([*writer, *guarded], text=True, stdout=sp.PIPE)
        try:
            wait_for(lambda: sql(f"select pid from pg_stat_activity where {blocker}=any(pg_blocking_pids(pid)) and query like 'LOCK TABLE public.botd_write_lock%'"))
            permit.unlink()
            gate.communicate("ROLLBACK;\n", timeout=5)
            output, _ = child.communicate(timeout=5)
            assert child.returncode == 0 and output.strip() == "cancelled"
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
    for table in ("events", "command_receipts", "rm_projects", "pending_effects"):
        assert sql(f"select count(*) from {table}") == "0"
    permit.touch()
    assert run(*writer, *guarded) == "1 2 false"
    assert run(*writer, *batch(1, 0, CREATE)) == "1 2 true"
    print("PASS guard after writer wait, rollback, allowed retry and ordinary duplicate")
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
        # A competing writer must wait on the existing lock table.
        other = sp.Popen([*writer, *batch(80, 0, RENAME)], text=True, stderr=sp.PIPE)
        wait_for(lambda: sql(f"select pid from pg_stat_activity where {backend}=any(pg_blocking_pids(pid)) and query like 'LOCK TABLE public.botd_write_lock%'"))
        assert len(run(*writer, "read").splitlines()) == 1
        child.kill()
        child.wait()
        assert sql(f"select pg_terminate_backend({backend},3000)") == "t"
        _, error = other.communicate(timeout=5)
        assert other.returncode != 0 and "Conflict" in error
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
    locker = sp.Popen(["psql", "-XqAtw", "-d", "lab"], text=True, stdin=sp.PIPE, stdout=sp.PIPE)
    try:
        locker.stdin.write("BEGIN; LOCK botd_write_lock IN EXCLUSIVE MODE; SELECT 1;\n")
        locker.stdin.flush()
        assert locker.stdout.readline().strip() == "1"
        reject("Busy", *batch(3, 0, START, stream=THREAD))
    finally:
        locker.communicate("ROLLBACK;\n", timeout=5)
    print("PASS SCRAM refusal, initialization guard, bounded lock timeout")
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
    effect_id = str(uuid.UUID(int=91))
    reject("Taken", *batch(90, 4, TRUST, ack="effect:" + str(uuid.UUID(int=1))))
    assert sql("select count(*) from events") == "5"
    assert run(*writer, *batch(90, 4, ack="effect:" + effect_id)) == "6 6 false"
    reject("Taken", *batch(91, 1, stream=THREAD))
    pending = json.loads(run(*writer, "claim", effect_id))
    assert pending["attempts"] == 1 and pending["payload"] == {"fixture": True}
    assert pending["last_error"] is None and pending["command_id"] == effect_id
    assert run(*writer, *batch(91, 4)) == "6 6 false"
    assert sql("select count(*) from pending_effects") == "0"
    print("PASS atomic outbox, collision rollback, claim marker, settlement")
    print("PASS independent streams, empty, rejected, multi-event, delayed retry")
    return rows


def recovery(work, socket, rows):
    def admin(db, *args, ok=True):
        proc = sp.run([work / "admin", *args], env=dict(os.environ, PGDATABASE=db),
                      text=True, capture_output=True)
        assert (proc.returncode == 0) == ok, (proc.returncode, proc.stderr)

    def restore(db, name, archive):
        (work / name).mkdir(mode=0o700)
        admin(db, "restore", archive, work / name, ROOT / "admin", ok=False)

    # Simulate a dump that contains the activity login cache.
    sql("insert into meta values ('log_login_password','fixture')")
    data = work / "data"
    files = data / "attachments"
    files.mkdir(parents=True, mode=0o700)
    fixture = bytes(range(256)) * 1300
    name = hashlib.sha256(fixture).hexdigest()
    (files / name).write_bytes(fixture)
    with (data / "server.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        admin("lab", "backup", work / "locked", data, ok=False)
        assert not (work / "locked").exists()
    dump = work / "archive"
    admin("lab", "backup", dump, data)
    assert (dump / "database.dump").stat().st_mode & 0o777 == 0o600
    assert (dump / "attachments" / name).read_bytes() == fixture
    admin("lab", "backup", dump, data, ok=False)
    restore("lab", "busy", dump)
    assert run(work / "writer", socket, "read") == rows
    run("createdb", "fresh")

    def refused(label, archive, staged=False):
        dest = work / ("dest-" + label)
        restore("fresh", dest.name, archive)
        assert sql("select count(*) from pg_class where relnamespace='public'::regnamespace", "fresh") == "0"
        assert not (dest / ".restore").exists()
        assert (dest / "attachments" / name).exists() == staged

    def reseal(archive):
        # Simulate an internally checksummed but inconsistent export.
        manifest = archive / "manifest"
        lines = manifest.read_bytes().splitlines(keepends=True)
        lines[2] = hashlib.sha256((archive / "database.dump").read_bytes()).hexdigest().encode() + b"\n"
        body = b"".join(lines[:-1])
        manifest.write_bytes(body + hashlib.sha256(body).hexdigest().encode() + b"\n")

    replacements = {
        "changed": (5, PROJECT, "null,null", """'{"type":"not_created"}'"""),
        "stream": (4, THREAD, "4,4", "null"),
        "moved": (4, PROJECT, "2,2", "null"),
        "range": (1, PROJECT, "1,3", "null"),
    }
    cases = {"alllost": None, "partial": 5, "emptylost": 4}
    cases.update({label: row[0] for label, row in replacements.items()})
    for label, lost in cases.items():
        omit = "true" if lost is None else f"command_id = '{uuid.UUID(int=lost)}'"
        damaged = work / label
        shutil.copytree(dump, damaged)
        run("createdb", label)
        run("pg_dump", "-Fc", "--exclude-table-data=public.command_receipts", "-f", damaged / "database.dump", "lab")
        run("pg_restore", "--exit-on-error", "--no-acl", "-d", label, damaged / "database.dump")
        receipts = sql(f"COPY (SELECT * FROM command_receipts WHERE NOT ({omit})) TO STDOUT CSV")
        if receipts:
            sql_copy = "COPY command_receipts FROM STDIN CSV"
            run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", label, "-c", sql_copy, input=receipts + "\n")
        if label in replacements:
            n, stream, bounds, rejection = replacements[label]
            sql(f"""insert into command_receipts values
                    ('{uuid.UUID(int=n)}','{stream}',1700000000123,{bounds},{rejection})""", label)
        count = sql("select count(*) from command_receipts", label)
        if lost is None:
            assert count == "0" and sql("select count(*) from events", label) == "5"
        else:
            assert count == ("8" if label in replacements else "7")
            run("pg_dump", "-Fc", "-f", damaged / "database.dump", label)
        refused(label, damaged)
        reseal(damaged)
        refused(label + "-sealed", damaged, staged=True)

    print("PASS zero receipts, missing rejection, missing empty success and inconsistent range refused")
    print("PASS resealed equal-count changes to rejection, stream and empty range refused")
    # Same inventory, different physical receipt order and dump checksum.
    reordered = work / "reordered"
    shutil.copytree(dump, reordered)
    receipts = sql("COPY (SELECT * FROM command_receipts ORDER BY command_id DESC) TO STDOUT CSV")
    run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "alllost",
        "-c", "COPY command_receipts FROM STDIN CSV", input=receipts + "\n")
    run("pg_dump", "-Fc", "-f", reordered / "database.dump", "alllost")
    reseal(reordered)
    run("createdb", "reordered")
    dest = work / "dest-reordered"
    dest.mkdir(mode=0o700)
    admin("reordered", "restore", reordered, dest, ROOT / "admin")
    assert sql("COPY (SELECT * FROM command_receipts ORDER BY command_id DESC) TO STDOUT CSV", "reordered") == receipts
    print("PASS resealed identical receipts in reverse order restored")

    # Even whitespace is significant in the stored event text.
    altered = work / "payload"
    shutil.copytree(dump, altered)
    run("createdb", "payload")
    run("pg_dump", "-Fc", "--exclude-table-data=public.events", "-f", altered / "database.dump", "lab")
    run("pg_restore", "--exit-on-error", "--no-acl", "-d", "payload", altered / "database.dump")
    events = sql("""COPY (SELECT sequence,stream,version,command_id,recorded_at,schema_version,
                    type,payload || ' ',written_at,origin FROM events) TO STDOUT CSV""")
    run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "payload",
        "-c", "COPY events FROM STDIN CSV", input=events + "\n")
    run("pg_dump", "-Fc", "-f", altered / "database.dump", "payload")
    reseal(altered)
    refused("payload", altered, staged=True)
    print("PASS resealed event payload text change refused")

    truncated = work / "short"
    shutil.copytree(dump, truncated)
    with (truncated / "database.dump").open("r+b") as file:
        file.truncate(1000)
    refused("short", truncated)
    reseal(truncated)
    refused("short-sealed", truncated)
    assert (dump / "manifest").stat().st_mode & 0o777 == 0o600
    for item in ("manifest", "attachments/" + name):
        damaged = work / ("missing-" + Path(item).name)
        shutil.copytree(dump, damaged)
        (damaged / item).unlink()
        refused(damaged.name, damaged)
    damaged = work / "invalid"
    shutil.copytree(dump, damaged)
    manifest = damaged / "manifest"
    manifest.chmod(0o644)
    refused("public", damaged)
    manifest.chmod(0o600)
    manifest.write_bytes(manifest.read_bytes()[:-2])
    refused("truncated", damaged)
    manifest.unlink()
    manifest.symlink_to(dump / "manifest")
    refused("symlink", damaged)
    wrong_log = work / "wrong-log"
    shutil.copytree(dump, wrong_log)
    run("createdb", "-T", "lab", "otherlog")
    sql("update meta set value=gen_random_uuid()::text where key='log_id'", "otherlog")
    run("pg_dump", "-Fc", "-f", wrong_log / "database.dump", "otherlog")
    reseal(wrong_log)
    refused("wrong-log", wrong_log, staged=True)
    sql("delete from meta where key='read_model_version'", "otherlog")
    admin("otherlog", "backup", work / "missing-meta", data, ok=False)
    extra = work / "extra"
    shutil.copytree(dump, extra)
    (extra / "attachments" / hashlib.sha256(b"extra").hexdigest()).write_bytes(b"extra")
    refused("extra", extra)
    print("PASS 1000-byte dump, missing or extra attachment, wrong identity and invalid metadata refused")
    # An empty inventory is legitimate when the original store was empty.
    run("createdb", "blank")
    run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "blank", "-f", ROOT / "initialize.sql")
    empty_data = work / "empty-data"
    empty_data.mkdir(mode=0o700)
    empty_dump = work / "empty-dump"
    admin("blank", "backup", empty_dump, empty_data)
    run("createdb", "blankcopy")
    admin("blankcopy", "restore", empty_dump, empty_data, ROOT / "admin")
    assert sql("select count(*) from command_receipts", "blankcopy") == "0"
    print("PASS empty store and empty attachment inventory restored")

    bad = work / "bad.dump"
    shutil.copytree(dump, bad)
    run("pg_dump", "-Fc", "--exclude-table=rm_items", "-f", bad / "database.dump", "lab")
    reseal(bad)
    refused("incomplete", bad, staged=True)
    (dump / "attachments" / name).write_bytes(b"wrong")
    restore("fresh", "corrupt", dump)
    assert not (work / "corrupt/attachments" / name).exists()
    (dump / "attachments" / name).write_bytes(fixture)
    assert sql("select count(*) from pg_class where relnamespace='public'::regnamespace", "fresh") == "0"
    # Retry with the verified attachment left by the rolled-back transaction.
    (work / "dest-incomplete").rename(work / "restore")
    admin("fresh", "restore", dump, work / "restore", ROOT / "admin")
    assert (work / "restore/attachments" / name).read_bytes() == fixture
    assert not (work / "restore/.restore/restore.sql").exists()
    print("PASS instance lock, private archive, SHA-256 attachment verification and corruption refusal")
    assert sql("select count(*) from meta where key='log_login_password'", "fresh") == "0"
    assert sql("select count(*) from pg_proc where proname='botd_make_reader' and proacl is not null", "fresh") == "1"
    assert sql("select count(*) from command_receipts", "fresh") == "8"
    # Switch only disposable database names, retaining the original for comparison.
    sql("alter database lab rename to original", "postgres")
    sql("alter database fresh rename to lab", "postgres")
    assert run(work / "writer", socket, "read") == rows
    for n, expected in [(1, "1 2 true"), (4, "4 4 true"), (5, '0 0 true {"type":"already_exists"}')]:
        assert run(work / "writer", socket, PROJECT, str(uuid.UUID(int=n)), "0" if n == 1 else "4", "",
                   "effect:" + str(uuid.UUID(int=123)), TRUST) == expected
    assert sql("select count(*) from pending_effects") == "0"
    assert run(work / "writer", socket, "read") == rows
    print("PASS restored duplicate commands preserve outcomes without events or effects")
    assert run(work / "writer", socket, PROJECT, str(uuid.UUID(int=7)), "4", "", "return",
               TRUST) == "6 7 false"
    assert sql("select max(sequence) from events", "original") == "5"
    def commit(n, stream, expected, indices):
        events = [json.dumps(GOLDEN[i]["payload"]) for i in indices]
        run(work / "writer", socket, stream, str(uuid.UUID(int=n)), str(expected), "", "return", *events)

    assert sql("select title from rm_projects") == GOLDEN[1]["payload"]["title"]
    commit(8, GOLDEN[7]["stream"], 0, [7, 8, 9, 10, 11, 12])
    assert sql("select name,removed,standing_profile from rm_bots") == "boss|f|claude"
    commit(9, THREAD, 1, [14, 15, 16, 17, 20, 21, 22, 23, 24, 25, 26, 30, 38, 43])
    assert sql("select title,turn_count,queued_turns,item_count,active_phase from rm_threads") == "parser|2|0|3|waiting_on_user"
    assert sql("select status from rm_items order by position") == "completed\ninterrupted\ncompleted"
    assert sql("select result::json->>'output' from rm_item_results") == "test result: ok"
    commit(10, THREAD, 15, [49, 53, 54, 57])
    assert sql("select active_turn is null from rm_threads") == "t"
    assert sql("select phase from rm_turns order by ordinal") == "completed\ncancelled"
    assert sql("select resolution::json->>'kind' from rm_requests") == "answered"
    # A Wire session may omit both defaulted fields.
    minimal = dict(GOLDEN[5]["payload"])
    del minimal["tools"], minimal["origin"]
    stream = "thread:" + str(uuid.UUID(int=900))
    run(work / "writer", socket, stream, str(uuid.UUID(int=901)), "0", "", "return", json.dumps(minimal))
    assert sql("select origin from rm_threads where thread_id like '%0384'") == "session"
    assert json.loads(sql("select tools from rm_threads where thread_id like '%0384'")) == ["web", "read", "edit", "shell"]
    def projections():
        return [sql(f"select row_to_json(t)::text from rm_{table} t order by 1") for table in
                ("projects", "bots", "threads", "turns", "items", "item_results", "requests")]

    expected = projections()
    history = run(work / "writer", socket, "read")
    sql("update rm_projects set title='stale'; update meta set value='0' where key='read_model_version'")
    assert run(work / "writer", socket, "rebuild") == str(len(history.splitlines()))
    assert projections() == expected and run(work / "writer", socket, "read") == history
    print("PASS all seven read-model tables across project, bot, thread and turn changes")
    print("PASS nonempty refusal, invalid archive rollback, restore, prefix equality, next write")


def old_rows(work, socket):
    # A copied historical event has no origin column value and uses provider.
    event = json.loads(FIXTURES.with_name("events-v1.json").read_text())[3]
    payload = json.dumps(event["payload"])
    stream = "thread:" + str(uuid.UUID(int=990))
    cmd = str(uuid.UUID(int=991))
    run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "lab", input=f"""
        BEGIN;
        LOCK TABLE botd_write_lock IN EXCLUSIVE MODE;
        INSERT INTO events(sequence,stream,version,command_id,recorded_at,schema_version,type,payload)
        SELECT max(sequence)+1,'{stream}',1,'{cmd}',1,1,'thread_created',$fixture${payload}$fixture$ FROM events;
        INSERT INTO command_receipts(command_id,stream,recorded_at,first_sequence,end_sequence)
        SELECT '{cmd}','{stream}',1,max(sequence),max(sequence)+1 FROM events;
        COMMIT;
    """)
    last = json.loads(run(work / "writer", socket, "read").splitlines()[-1])
    assert last["payload"]["profile"] == event["payload"]["provider"]
    assert "provider" not in last["payload"] and last["schema_version"] == 4 and last["origin"] is None
    run(work / "writer", socket, "rebuild")
    assert sql("select payload from events where schema_version=1") == payload
    assert sql(f"select profile from rm_threads where thread_id='{uuid.UUID(int=990)}'") == "claude"
    # Schema 5 can contain historical rows without origin or written_at.
    run("createdb", "history")
    archive = work / "historical"
    dest = work / "historical-data"
    dest.mkdir(mode=0o700)
    run(work / "admin", "backup", archive, work / "restore", env=dict(os.environ, PGDATABASE="lab"))
    run(work / "admin", "restore", archive, dest, ROOT / "admin", env=dict(os.environ, PGDATABASE="history"))
    assert sql("select payload from events where schema_version=1 and origin is null", "history") == payload
    assert sql("select row_to_json(r) from command_receipts r order by command_id", "history") == sql(
        "select row_to_json(r) from command_receipts r order by command_id")
    print("PASS historical event archive round trip with intact payload and receipts")
    old = sql("select count(*) from rm_threads")
    sql(f"""insert into events(sequence,stream,version,command_id,recorded_at,schema_version,type,payload)
        select max(sequence)+1,'{stream}',3,'{uuid.UUID(int=992)}',2,4,'thread_renamed','{{}}' from events""")
    for action in ("read", "rebuild"):
        result = sp.run([work / "writer", socket, action], capture_output=True, text=True)
        assert result.returncode != 0 and "Invalid" in result.stderr
    assert sql("select count(*) from rm_threads") == old
    print("PASS old event replay, unchanged payload, stream gap refusal and rebuild rollback")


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
            run("psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-d", "postgres",
                input=f"CREATE ROLE writer LOGIN NOSUPERUSER CREATEDB PASSWORD '{password}';")
            os.environ["PGUSER"] = "writer"
            rows = drill(work, socket)
            run(*control, "-m", "immediate", "restart")
            assert run(work / "writer", socket, "read") == rows
            print("PASS WAL recovery after immediate server stop")
            recovery(work, socket, rows)
            old_rows(work, socket)
        finally:
            run(*control, "-m", "fast", "stop")


if __name__ == "__main__":
    main()
