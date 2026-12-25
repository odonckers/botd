"""In the disposable daemon copy run python3 test_readers.py STORE_SCHEMA.

Build botd with the three reader methods dispatched to wire_readers first.
"""
from pathlib import Path
import os
import subprocess
import sys
import tempfile


def refused(client, code, method="describe_server", **fields):
    client.request(901, method, **fields)
    frame = client.read()
    assert (frame["type"], frame.get("id"), frame.get("code")) == ("error", 901, code), frame


def check(client):
    client.request(900, "describe_server")
    server = client.result(900)
    assert server["kind"] == "server" and server["defaults"]["permission_mode"] == "approval_required"
    refused(client, "project_not_found", project=dict(kind="name", name="Highlands"))
    refused(client, "project_not_found", project=dict(kind="path", path="relative"))
    for selector in [42, {}, dict(kind="name"), dict(kind="path", path=False), dict(kind="other")]:
        refused(client, "malformed", project=selector)
    for selector in [None, dict(kind="name", name="Hudson")]:
        client.request(902, "describe_server", project=selector)
        assert client.result(902) == server


def activity(client):
    for query in [dict(by="tail"), dict(by="sql"), dict(by="show", id=1),
                  dict(by="filter", since="yesterday"), dict(by="filter", after="bad"),
                  dict(by="filter", kind=[5]), dict(by="filter", order=None),
                  dict(by="filter", limit=2**32), dict(by="filter", kind=None),
                  dict(by="filter", limit=-1), {"by": "filter", "from": "owner"}]:
        refused(client, "malformed", "query_activity", query=query)
    for query in [dict(by="show", id="xyz"), dict(by="filter", limit=1001),
                  dict(by="filter", order_by="written", select="spans"),
                  dict(by="sql", statement="select 1", limit=0)]:
        refused(client, "invalid_query", "query_activity", query=query)
    for statement in ["delete from steps", "/* test */ (SET ROLE writer)", "-- test\nDROP TABLE events"]:
        refused(client, "not_read_only", "query_activity", query=dict(by="sql", statement=statement))
    for query in [dict(by="filter", kind=["event.*"], since="2h"),
                  {"by": "filter", "from": "test@local", "order_by": "written",
                   "after": "2026-01-01T00:00:00Z|00000000-0000-7000-8000-00003f2a9c01"},
                  dict(by="show", id="3f2a9c01"), dict(by="sql", statement="select 1")]:
        refused(client, "log_unavailable", "query_activity", query=query)
    for before in ["lately", "2026-01", "18446744073709551615w", "😀", None]:
        refused(client, "malformed", "prune_activity", before=before)
    for before in ["1w", "2026-01-01", "2026-06-01T10:00:01.123456Z"]:
        refused(client, "log_unavailable", "prune_activity", before=before)


def exercise(home, db):
    import fixture
    env = dict(HOME=str(home), USER="tester", XDG_STATE_HOME=str(home / "s"),
               XDG_RUNTIME_DIR=str(home / "r"), BOTD_DATABASE_URL=db)
    path = home / "r/botd/server.sock"

    def sql(statement):
        return subprocess.check_output(["psql", "-XAt", db, "-v", "ON_ERROR_STOP=1", "-c", statement],
                                       text=True, timeout=5).strip()

    sql("INSERT INTO steps(id,at,kind,origin,summary) VALUES "
        "('00000000-0000-7000-8000-00003f2a9c01','2000-01-01','tool.test','{}','keep')")
    project = fixture.uid()
    for restart in [False, True]:
        proc = fixture.start(env, path)
        try:
            client = fixture.Client(path)
            hello = client.hello()
            if restart:
                assert hello["high_water"] == 2
            else:
                for command in [dict(type="create", title="Highlands", root=str(home)),
                                dict(type="rename", title="Hudson")]:
                    client.request(903, "project_command", project=project,
                                   command_id=fixture.uid(), command=command)
                    assert client.result(903)["result"] == "accepted"
            check(client)
            refused(client, "unavailable", project=dict(kind="path", path=str(home)))
            activity(client)
            for method, fields in [
                ("describe_server", dict(project=dict(kind="name", name="Hudson"))),
                ("query_activity", dict(query=dict(by="filter"))),
                ("prune_activity", dict(before="1w")),
            ]:
                peer = fixture.Client(path)
                peer.hello()
                pending = home / "s/botd/processes/unknown.tmp"
                pending.write_text("{")
                try:
                    peer.request(904, method, role="operator", **fields)
                    assert peer.read()["code"] == "forbidden"
                finally:
                    pending.unlink()
                    peer.close()
            assert sql("SELECT count(*) FROM steps") == "1"
            assert sql("SELECT count(*) FROM events") == "2"
            if restart:
                client.request(905, "project_command", project=project, command_id=fixture.uid(),
                               command=dict(type="remove"))
                assert client.result(905)["result"] == "accepted"
                refused(client, "project_not_found", project=dict(kind="name", name="Hudson"))
            client.close()
        finally:
            fixture.stop(proc)


if __name__ == "__main__":
    if len(sys.argv) == 3:
        import fixture
        fixture.exercise = exercise
        fixture.qualify(sys.argv[1])
        os.write(int(sys.argv[2]), b"+")
    else:
        with tempfile.TemporaryDirectory(dir=".") as tmp:
            root = Path(tmp)
            for name in ["botd", "test_wire_isolated.py"]:
                (root / name).symlink_to(Path(name).resolve())
            (root / "fixture.py").symlink_to(Path("test_wire.py").resolve())
            (root / "test_wire.py").write_bytes(Path(__file__).read_bytes())
            subprocess.run([sys.executable, "test_wire_isolated.py", Path(sys.argv[1]).resolve()],
                           cwd=root, check=True)
            print("Reader checks passed")
