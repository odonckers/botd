#!/usr/bin/env python3
"""Live multi-daemon integration test for botd#276:
- Startup config-to-engine bot reconciliation & multi-host contact directory
- Bot settings save/conflict/preview & capture persistence
- Local directional handoffs (lateral/downward/upward) with TOML policy enforcement
- Cross-server handoffs between TWO real botd daemons (workstation <-> nas) over TCP
  including authorized handoff, outbound & inbound policy_denied + audit, schema peer methods,
  and revoke_peer_link
- Live shell subscriptions, cursor resume (after), out-of-window resync, and follow_up
- DeviceRegistry persistence across daemon restart (0o600) and schema-compliant hello errors
"""
import json
import os
from pathlib import Path
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time
import uuid


def uid():
    return str(uuid.uuid4())


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class WireClient:
    def __init__(self, family, addr, timeout=6.0):
        self.sock = socket.socket(family, socket.SOCK_STREAM)
        self.sock.settimeout(timeout)
        self.sock.connect(addr)

    @classmethod
    def unix(cls, path, timeout=6.0):
        return cls(socket.AF_UNIX, str(path), timeout=timeout)

    @classmethod
    def tcp(cls, host, port, timeout=6.0):
        return cls(socket.AF_INET, (host, port), timeout=timeout)

    def send(self, obj):
        raw = json.dumps(obj, separators=(",", ":")).encode("utf-8")
        self.sock.sendall(struct.pack("!I", len(raw)) + raw)

    def _recv_exact(self, n):
        buf = bytearray()
        while len(buf) < n:
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise EOFError("socket closed")
            buf.extend(chunk)
        return bytes(buf)

    def recv(self):
        size = struct.unpack("!I", self._recv_exact(4))[0]
        assert 0 < size <= 16777216, f"bad frame size {size}"
        return json.loads(self._recv_exact(size).decode("utf-8"))

    def hello(self, client="test-handoffs", **extra):
        self.send({"type": "hello", "protocol": 1, "client": client, **extra})
        return self.recv()

    def request(self, req_id, method, **fields):
        self.send({"type": "request", "id": req_id, "body": {"method": method, **fields}})
        return self.recv()

    def ok(self, req_id, method, **fields):
        frame = self.request(req_id, method, **fields)
        assert frame.get("type") == "response" and frame.get("id") == req_id, f"expected response {req_id}, got {frame}"
        return frame["body"]

    def err(self, req_id, method, **fields):
        frame = self.request(req_id, method, **fields)
        assert frame.get("type") == "error" and frame.get("id") == req_id, f"expected error {req_id}, got {frame}"
        return frame

    def close(self):
        self.sock.close()


def start_daemon(bin_path, env, sock_path):
    proc = subprocess.Popen(
        [str(bin_path), "serve"],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            out, err = proc.communicate(timeout=2)
            raise RuntimeError(f"botd exited early ({proc.returncode}): stdout={out!r} stderr={err!r}")
        try:
            c = WireClient.unix(sock_path, timeout=1.0)
            c.close()
            return proc
        except OSError:
            time.sleep(0.03)
    proc.terminate()
    out, err = proc.communicate(timeout=5)
    raise TimeoutError(f"botd did not open {sock_path}: stdout={out!r} stderr={err!r}")


def stop_daemon(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def init_postgres_two_dbs(home, schema_path):
    pg = home / "pg"
    pg_env = dict(
        HOME=str(home),
        PATH=os.environ["PATH"],
        PGHOST=str(home),
        PGDATABASE="postgres",
        LC_ALL="C",
    )

    def run(*args):
        subprocess.run(args, check=True, env=pg_env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=30)

    run("initdb", "-D", str(pg), "-A", "trust", "--no-locale", "-E", "UTF8")
    run(
        "pg_ctl", "-D", str(pg), "-l", str(home / "postgres.log"),
        "-o", f"-k '{home}' -c listen_addresses='' -c unix_socket_permissions=0700",
        "start",
    )
    try:
        run(
            "psql", "-X", "-v", "ON_ERROR_STOP=1", "-c",
            "CREATE ROLE writer LOGIN NOSUPERUSER;"
            "REVOKE EXECUTE ON FUNCTION pg_try_advisory_lock(integer,integer),"
            "pg_try_advisory_xact_lock(integer,integer) FROM PUBLIC;",
        )
        for dbname in ("botd_a", "botd_b"):
            run("psql", "-X", "-v", "ON_ERROR_STOP=1", "-c", f"CREATE DATABASE {dbname} OWNER writer")
            run("psql", "-X", "-d", dbname, "-v", "ON_ERROR_STOP=1", "-c", "GRANT CREATE ON SCHEMA public TO writer")
            run("psql", "-X", "-d", dbname, "-U", "writer", "-v", "ON_ERROR_STOP=1", "-f", str(schema_path))
    except Exception:
        subprocess.run(["pg_ctl", "-D", str(pg), "-m", "fast", "stop"], env=pg_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        raise

    def stop_pg():
        subprocess.run(["pg_ctl", "-D", str(pg), "-m", "fast", "stop"], env=pg_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    db_a = f"host='{home}' dbname=botd_a user=writer"
    db_b = f"host='{home}' dbname=botd_b user=writer"
    return db_a, db_b, stop_pg


def write_tree(base, port_self, port_peer, db_url, self_name, self_role, peer_name, peer_role, peer_token, peer_allowed_bots, bots_toml):
    cfg_dir = base / "c" / "botd"
    bots_dir = cfg_dir / "bots"
    bots_dir.mkdir(parents=True, mode=0o700)
    (base / "s").mkdir(parents=True, mode=0o700)
    (base / "d").mkdir(parents=True, mode=0o700)
    (base / "r").mkdir(parents=True, mode=0o700)

    allowed_bots_toml = ", ".join(f'"{b}"' for b in peer_allowed_bots)
    (cfg_dir / "config.toml").write_text(
        f"""
[server]
name = "{self_name}"
role = "{self_role}"
listen = "127.0.0.1:{port_self}"

[store]
database_url = "{db_url}"

[policy]
default_action = "deny"
max_handoff_hops = 4
audit_denials = true

[threads]
profile = "local"
model = "test-model"
permission_mode = "approval_required"

[bots]
default = "{next(iter(bots_toml.keys()))}"

[hosts.{peer_name}]
endpoint = "tcp://127.0.0.1:{port_peer}"
role = "{peer_role}"
token = "{peer_token}"
allow_outbound = true
allow_inbound = true
allowed_directions = ["cross_server"]
allowed_bots = [{allowed_bots_toml}]

[hosts.locked]
endpoint = "tcp://127.0.0.1:{port_peer}"
role = "cloud"
token = "unused-token"
allow_outbound = false
allow_inbound = false
allowed_directions = []
allowed_bots = []
"""
    )
    for bname, content in bots_toml.items():
        (bots_dir / f"{bname}.toml").write_text(content)

    env = {
        "HOME": str(base),
        "PATH": os.environ["PATH"],
        "USER": "tester",
        "XDG_CONFIG_HOME": str(base / "c"),
        "XDG_STATE_HOME": str(base / "s"),
        "XDG_DATA_HOME": str(base / "d"),
        "XDG_RUNTIME_DIR": str(base / "r"),
    }
    return env, base / "r" / "botd" / "server.sock", base / "s" / "botd", cfg_dir


def run_suite(bin_path, schema_path):
    with tempfile.TemporaryDirectory(prefix="bh-", dir="/tmp") as tmp:
        home = Path(tmp).resolve()
        db_a, db_b, stop_pg = init_postgres_two_dbs(home, schema_path)
        proc_a = None
        proc_b = None
        try:
            port_a = free_port()
            port_b = free_port()
            shared_token = "peer_tok_workstation_nas_secret_276"

            chief_id = uid()
            reviewer_id = uid()
            worker_id = uid()
            rogue_id = uid()
            archivist_id = uid()

            env_a, sock_a, state_a, cfg_a = write_tree(
                home / "a",
                port_self=port_a,
                port_peer=port_b,
                db_url=db_a,
                self_name="workstation",
                self_role="workstation",
                peer_name="nas",
                peer_role="nas",
                peer_token=shared_token,
                peer_allowed_bots=["archivist"],
                bots_toml={
                    "chief": f'''id = "{chief_id}"
description = "Workstation coordinator"
role = "supervisor"
reports_to = "operator"
escalate_to = ["operator"]
talk_to = ["reviewer"]
handoff_to = ["reviewer"]
delegate_to = ["worker"]
oversee = ["worker"]
cross_server_to = ["archivist@nas"]
''',
                    "reviewer": f'''id = "{reviewer_id}"
description = "Code reviewer"
role = "peer"
reports_to = "chief"
talk_to = ["chief"]
''',
                    "worker": f'''id = "{worker_id}"
description = "Task worker"
role = "worker"
reports_to = "chief"
escalate_to = ["chief"]
''',
                    "rogue": f'''id = "{rogue_id}"
description = "Allowed outbound on A, denied inbound on B"
role = "peer"
cross_server_to = ["archivist@nas"]
''',
                },
            )

            env_b, sock_b, state_b, cfg_b = write_tree(
                home / "b",
                port_self=port_b,
                port_peer=port_a,
                db_url=db_b,
                self_name="nas",
                self_role="nas",
                peer_name="workstation",
                peer_role="workstation",
                peer_token=shared_token,
                peer_allowed_bots=["chief"],  # NOTE: "rogue" is NOT allowed inbound on NAS!
                bots_toml={
                    "archivist": f'''id = "{archivist_id}"
description = "NAS archive specialist"
role = "peer"
reports_to = "operator"
cross_server_to = ["chief@workstation"]
''',
                },
            )

            proc_a = start_daemon(bin_path, env_a, sock_a)
            proc_b = start_daemon(bin_path, env_b, sock_b)

            ca = WireClient.unix(sock_a)
            cb = WireClient.unix(sock_b)
            sub_a = WireClient.unix(sock_a)
            sub_b = WireClient.unix(sock_b)
            try:
                ha = ca.hello("op-a")
                hb = cb.hello("op-b")
                assert ha["type"] == "hello" and ha["server"] == "workstation" and ha["role"] == "operator", ha
                assert hb["type"] == "hello" and hb["server"] == "nas" and hb["role"] == "operator", hb
                sub_a.hello("sub-a")
                sub_b.hello("sub-b")

                # 1. Verify startup config-to-engine bot reconciliation & metadata in subscribe(shell)
                sub_a.send({"type": "request", "id": 1, "body": {"method": "subscribe", "subscription": 1, "target": {"kind": "shell"}}})
                snap_a = sub_a.recv()
                assert snap_a["type"] == "snapshot" and snap_a["body"]["kind"] == "shell", snap_a
                sub_a_ack = sub_a.recv()
                assert sub_a_ack["type"] == "response" and sub_a_ack["body"] == {"kind": "subscribed", "resumed": False}, sub_a_ack
                seq_before_work = snap_a["sequence"]

                bots_a = {b["name"]: b for b in snap_a["body"]["bots"]}
                assert set(bots_a.keys()) == {"chief", "reviewer", "worker", "rogue"}, bots_a
                assert bots_a["chief"]["id"] == chief_id
                assert bots_a["chief"]["host"] == "workstation"
                assert bots_a["chief"]["role"] == "supervisor"
                assert bots_a["chief"]["online"] is True
                assert bots_a["chief"].get("standing_thread"), bots_a["chief"]

                sub_b.send({"type": "request", "id": 1, "body": {"method": "subscribe", "subscription": 1, "target": {"kind": "shell"}}})
                snap_b = sub_b.recv()
                assert snap_b["type"] == "snapshot", snap_b
                sub_b_ack = sub_b.recv()
                assert sub_b_ack["body"]["resumed"] is False, sub_b_ack
                bots_b = {b["name"]: b for b in snap_b["body"]["bots"]}
                assert "archivist" in bots_b and bots_b["archivist"]["host"] == "nas" and bots_b["archivist"]["online"] is True, bots_b

                # 2. Verify describe_server & multi-host contacts directory (list_contacts / resolve_contact)
                srv_a = ca.ok(2, "describe_server")
                assert srv_a["name"] == "workstation" and srv_a["host_role"] == "workstation", srv_a
                assert shared_token not in json.dumps(srv_a), "host token leaked in describe_server!"
                assert any(p["name"] == "nas" for p in srv_a["peers"]), srv_a

                contacts = ca.ok(3, "list_contacts")
                assert contacts["kind"] == "contacts", contacts
                addrs = {e["address"]: e for e in contacts["entries"]}
                assert "chief@workstation" in addrs and "archivist@nas" in addrs, addrs
                assert addrs["archivist@nas"]["host"] == "nas" and addrs["archivist@nas"]["online"] is True
                assert "cross_server" in addrs["archivist@nas"]["allowed_directions"]

                resolved = ca.ok(4, "resolve_contact", address="archivist@nas")
                assert len(resolved["entries"]) == 1 and resolved["entries"][0]["address"] == "archivist@nas", resolved
                prefix_miss = ca.ok(5, "resolve_contact", address="archi@nas")
                assert prefix_miss["entries"] == [], prefix_miss

                # 3. Verify read_bot_settings, save_bot_settings (conflict + persist), preview_bot_model
                rs = ca.ok(6, "read_bot_settings", bot=reviewer_id)
                old_rev = rs["settings"]["revision"]
                conflict = ca.err(7, "save_bot_settings", bot=reviewer_id, expected_revision="stale-rev",
                                  edits=[{"op": "set_description", "value": "Updated"}])
                assert conflict["code"] == "config_conflict", conflict

                saved = ca.ok(8, "save_bot_settings", bot=reviewer_id, expected_revision=old_rev,
                              edits=[{"op": "set_description", "value": "Senior code reviewer"}])
                assert saved == {"kind": "bot_settings_saved"}, saved
                rs2 = ca.ok(9, "read_bot_settings", bot=reviewer_id)
                assert rs2["settings"]["description"] == "Senior code reviewer" and rs2["settings"]["revision"] != old_rev, rs2
                assert "Senior code reviewer" in (cfg_a / "bots" / "reviewer.toml").read_text()

                preview = ca.ok(10, "preview_bot_model", bot=reviewer_id, expected_revision=rs2["settings"]["revision"],
                                choice={"action": "select", "model": "other/model-x"})
                assert preview == {"kind": "bot_model_impact", "bot": reviewer_id, "replace_thread": True}, preview

                # 4. Local handoffs (lateral, downward, upward) allowed & denied by TOML policy
                lat = ca.ok(11, "handoff_task", command_id=uid(), from_bot="chief", to_bot="reviewer",
                            direction="lateral", title="Review PR", prompt="Check invariants")
                assert lat["kind"] == "task_handed_off" and lat["direction"] == "lateral" and lat["hops"] == 1, lat
                lat_detail = ca.ok(12, "read_task", task=lat["task"])["task"]
                assert lat_detail["from_bot"] == "chief" and lat_detail["to_bot"] == "reviewer", lat_detail
                assert lat_detail["direction"] == "lateral" and lat_detail["hops"] == 1, lat_detail
                assert len(lat_detail["journal"]) >= 1, lat_detail

                down = ca.ok(13, "handoff_task", command_id=uid(), from_bot="chief", to_bot="worker",
                             direction="downward", title="Run build", prompt="Compile binary")
                assert down["direction"] == "downward", down

                up = ca.ok(14, "handoff_task", command_id=uid(), from_bot="worker", to_bot="chief",
                           direction="upward", title="Need decision", prompt="Escalate schema choice")
                assert up["direction"] == "upward", up

                # Denied local lateral handoff: worker -> reviewer
                denied_local = ca.err(15, "handoff_task", command_id=uid(), from_bot="worker", to_bot="reviewer",
                                      direction="lateral", prompt="Bypass chief")
                assert denied_local["code"] == "policy_denied", denied_local

                # 5. Authorized cross-server handoff: chief@workstation -> archivist@nas over TCP
                x_cmd = uid()
                x_resp = ca.ok(16, "handoff_task", command_id=x_cmd, from_bot="chief", to_bot="archivist@nas",
                               title="Archive release", prompt="Snapshot release artifacts to NAS")
                assert x_resp["kind"] == "task_handed_off", x_resp
                assert x_resp["from_bot"] == "chief" and x_resp["from_host"] == "workstation", x_resp
                assert x_resp["to_bot"] == "archivist" and x_resp["to_host"] == "nas", x_resp
                assert x_resp["direction"] == "cross_server" and x_resp["hops"] == 1, x_resp
                remote_tid = x_resp["remote_task_id"]
                local_tid = x_resp["local_task_id"]
                assert remote_tid and local_tid, x_resp

                # Verify real task exists on Daemon B (nas) with full lineage + journal!
                nas_task = cb.ok(16, "read_task", task=remote_tid)["task"]
                assert nas_task["summary"]["id"] == remote_tid and nas_task["summary"]["bot"] == archivist_id, nas_task
                assert nas_task["from_bot"] == "chief" and nas_task["from_host"] == "workstation", nas_task
                assert nas_task["to_bot"] == "archivist" and nas_task["to_host"] == "nas", nas_task
                assert nas_task["direction"] == "cross_server" and nas_task["hops"] == 1, nas_task
                assert nas_task["brief"] == "Snapshot release artifacts to NAS", nas_task
                assert len(nas_task["journal"]) >= 1, nas_task

                # Verify outbound linked task/receipt on Daemon A
                ws_task = ca.ok(17, "read_task", task=local_tid)["task"]
                assert ws_task["remote_task_id"] == remote_tid and ws_task["to_bot"] == "archivist" and ws_task["to_host"] == "nas", ws_task
                assert len(ws_task["journal"]) >= 1, ws_task

                # 5b. Idempotent replay returns same task, conflicting retry returns command_id_taken,
                # and opposite-direction handoff with the SAME command_id does NOT collide!
                x_replay = ca.ok(161, "handoff_task", command_id=x_cmd, from_bot="chief", to_bot="archivist@nas",
                                 title="Archive release", prompt="Snapshot release artifacts to NAS")
                assert x_replay["remote_task_id"] == remote_tid and x_replay["local_task_id"] == local_tid, x_replay

                x_conflict = ca.err(162, "handoff_task", command_id=x_cmd, from_bot="chief", to_bot="archivist@nas",
                                    title="Archive release", prompt="TAMPERED DIFFERENT PROMPT")
                assert x_conflict["code"] == "command_id_taken", x_conflict

                # Direct receiver-side conflicting retry with same command_id + different prompt -> command_id_taken
                peer_dup = WireClient.tcp("127.0.0.1", port_b)
                try:
                    ph_dup = peer_dup.hello("peer-dup", peer_host="workstation", token=shared_token)
                    assert ph_dup["type"] == "hello" and ph_dup["role"] == "peer", ph_dup
                    dup_ok = peer_dup.ok(163, "receive_peer_task", command_id=x_cmd, from_bot="chief",
                                         from_host="workstation", to_bot="archivist",
                                         title="Archive release", prompt="Snapshot release artifacts to NAS", hops=0)
                    assert dup_ok["task"] == remote_tid, dup_ok
                    dup_bad = peer_dup.err(164, "receive_peer_task", command_id=x_cmd, from_bot="chief",
                                           from_host="workstation", to_bot="archivist",
                                           title="Archive release", prompt="CONFLICTING PAYLOAD", hops=0)
                    assert dup_bad["code"] == "command_id_taken", dup_bad
                finally:
                    peer_dup.close()

                # Opposite direction (nas -> workstation) reusing the SAME x_cmd MUST NOT collide with workstation's outbound receipt!
                rev_same_cmd = cb.ok(165, "handoff_task", command_id=x_cmd, from_bot="archivist", to_bot="chief@workstation",
                                     title="Reverse handoff", prompt="Reply from NAS using same command_id")
                assert rev_same_cmd["kind"] == "task_handed_off" and rev_same_cmd["remote_task_id"] != remote_tid, rev_same_cmd

                # 5c. Receipt persistence failure (read-only state_dir on receiver) returns unavailable & rolls back receipt
                ro_cmd = uid()
                os.chmod(state_b, 0o500)
                try:
                    ro_err = ca.err(166, "handoff_task", command_id=ro_cmd, from_bot="chief", to_bot="archivist@nas",
                                    title="Unwritable receipt", prompt="Must fail when receipt cannot persist")
                    assert ro_err["code"] == "unavailable", ro_err
                finally:
                    os.chmod(state_b, 0o700)
                # After restoring state_dir permissions, retrying the same command succeeds cleanly!
                ro_retry = ca.ok(167, "handoff_task", command_id=ro_cmd, from_bot="chief", to_bot="archivist@nas",
                                 title="Unwritable receipt", prompt="Must fail when receipt cannot persist")
                assert ro_retry["kind"] == "task_handed_off" and ro_retry["remote_task_id"], ro_retry

                # Verify Daemon B live shell subscriber received the cross-server task_upserted event!
                saw_remote_task_ev = False
                deadline = time.monotonic() + 3.0
                while time.monotonic() < deadline:
                    ev = sub_b.recv()
                    assert ev["type"] == "event" and ev["subscription"] == 1, ev
                    for ch in ev["body"].get("changes", []):
                        if ch.get("kind") == "task_upserted" and ch["task"]["id"] == remote_tid:
                            saw_remote_task_ev = True
                    if saw_remote_task_ev:
                        break
                assert saw_remote_task_ev, "Daemon B shell subscriber did not receive cross-server handoff event!"

                # Verify follow_up automatically delivered inbox/turn on archivist standing thread on Daemon B
                arch_standing = bots_b["archivist"]["standing_thread"]
                time.sleep(0.15)
                cb.send({"type": "request", "id": 18, "body": {"method": "subscribe", "subscription": 2, "target": {"kind": "thread", "thread": arch_standing}}})
                st_snap = cb.recv()
                assert st_snap["type"] == "snapshot" and st_snap["body"]["kind"] == "thread", st_snap
                cb.recv()  # subscribed ack
                st_text = json.dumps(st_snap["body"])
                assert remote_tid in st_text, f"follow_up did not deliver task mail to archivist standing thread: {st_text}"
                cb.ok(180, "unsubscribe", subscription=2)

                # 6. Schema peer handoff methods: review_peer_send + send_peer_task, review_peer_task + decide_peer_task + read_peer_decision
                ps_cmd = uid()
                rev_send = ca.ok(19, "review_peer_send", parent=lat["task"], command=ps_cmd,
                                 from_bot="chief", to_bot="archivist", to_host="nas",
                                 prompt="Peer send via review flow", title="Reviewed send")
                assert rev_send["kind"] == "peer_send_review" and rev_send["review"], rev_send
                # Attempting to override reviewed fields must fail with malformed
                tampered = ca.err(191, "send_peer_task", parent=lat["task"], command=ps_cmd,
                                  review=rev_send["review"], to_bot="rogue-bot")
                assert tampered["code"] == "malformed", tampered
                tampered_prompt = ca.err(192, "send_peer_task", parent=lat["task"], command=ps_cmd,
                                         review=rev_send["review"], prompt="Hijacked prompt")
                assert tampered_prompt["code"] == "malformed", tampered_prompt
                sent_peer = ca.ok(20, "send_peer_task", parent=lat["task"], command=ps_cmd, review=rev_send["review"])
                assert sent_peer["kind"] == "peer_sent" and sent_peer["task"], sent_peer
                peer_tid2 = sent_peer["task"]

                # Hops overflow (2^32) must be rejected as malformed (never wrap to 0)
                bad_hops = ca.err(201, "handoff_task", command_id=uid(), from_bot="chief",
                                  to_bot="reviewer", direction="lateral", prompt="Overflow hops",
                                  hops=4294967296)
                assert bad_hops["code"] == "malformed", bad_hops

                # Local Unix hello with "peer_host": null must succeed as operator
                null_peer_c = WireClient.unix(sock_a)
                try:
                    nh = null_peer_c.hello("null-peer-client", peer_host=None)
                    assert nh["type"] == "hello" and nh["role"] == "operator", nh
                finally:
                    null_peer_c.close()

                # Peer role over TCP must be strictly allowlisted to receive_peer_task
                peer_probe = WireClient.tcp("127.0.0.1", port_b)
                try:
                    ph_peer = peer_probe.hello("peer-probe", peer_host="workstation", token=shared_token)
                    assert ph_peer["type"] == "hello" and ph_peer["role"] == "peer", ph_peer
                    for bad_m in ("describe_server", "read_policy_audit", "list_contacts", "list_devices"):
                        ef = peer_probe.err(300, bad_m)
                        assert ef["code"] == "forbidden", (bad_m, ef)
                    ef_sub = peer_probe.err(301, "subscribe", subscription=99, target={"kind": "shell"})
                    assert ef_sub["code"] == "forbidden", ef_sub
                    ef_rt = peer_probe.err(302, "read_task", task=peer_tid2)
                    assert ef_rt["code"] == "forbidden", ef_rt
                finally:
                    peer_probe.close()

                rev_task = cb.ok(21, "review_peer_task", task=peer_tid2)
                assert rev_task["kind"] == "peer_task_review" and rev_task["from"] == ["chief@workstation"], rev_task
                dec = cb.ok(22, "decide_peer_task", task=peer_tid2, review=rev_task["review"], approve=True)
                assert dec == {"kind": "peer_task_decision", "task": peer_tid2, "approved": True}, dec
                dec_read = cb.ok(23, "read_peer_decision", task=peer_tid2)
                assert dec_read["kind"] == "peer_decision_status" and dec_read["approved"] is True, dec_read

                # 7. Unauthorized cross-server handoffs:
                # 7a. Outbound denial (reviewer has no cross_server_to)
                deny_out = ca.err(24, "handoff_task", command_id=uid(), from_bot="reviewer", to_bot="archivist@nas",
                                  prompt="Unauthorized outbound")
                assert deny_out["code"] == "policy_denied", deny_out

                # 7b. Outbound denial (locked host has allow_outbound = false)
                deny_locked = ca.err(25, "handoff_task", command_id=uid(), from_bot="chief", to_bot="archivist@locked",
                                     prompt="Locked host")
                assert deny_locked["code"] == "policy_denied", deny_locked

                # 7c. Inbound denial on Daemon B (rogue allowed outbound on A, NOT in B's [hosts.workstation].allowed_bots!)
                deny_in = ca.err(26, "handoff_task", command_id=uid(), from_bot="rogue", to_bot="archivist@nas",
                                 prompt="Should be rejected inbound on NAS")
                assert deny_in["code"] == "policy_denied", deny_in

                # Verify both daemons audited their denials!
                audit_a = ca.ok(27, "read_policy_audit")
                assert len(audit_a["denials"]) >= 3, audit_a
                audit_b = cb.ok(27, "read_policy_audit")
                assert any(d["actor_bot"] == "rogue" and d["code"] == "policy_denied" for d in audit_b["denials"]), audit_b

                # 7d. Revoke peer link on Daemon B -> subsequent chief@workstation -> archivist@nas denied!
                rev_link = cb.ok(
                    28, "revoke_peer_link",
                    receiver_name="nas", receiver_issuer="nas", receiver_key=[1] * 32,
                    sender_name="workstation", sender_issuer="workstation", sender_key=[2] * 32,
                    enrollment="enroll-ws-nas", revision=1,
                )
                assert rev_link == {"kind": "peer_link_revoked", "enrollment": "enroll-ws-nas", "revision": 1}, rev_link
                revoked_file = state_b / "revoked_peers.json"
                assert revoked_file.is_file(), f"missing {revoked_file}"
                assert stat.S_IMODE(revoked_file.stat().st_mode) == 0o600, oct(revoked_file.stat().st_mode)
                deny_after_revoke = ca.err(29, "handoff_task", command_id=uid(), from_bot="chief", to_bot="archivist@nas",
                                           prompt="Must fail after revoke_peer_link")
                assert deny_after_revoke["code"] == "policy_denied", deny_after_revoke

                # 8. Live shell subscription cursor resume (`after`) & out-of-window `resync`
                # Drain at least one live event on sub_a
                ev_a = sub_a.recv()
                assert ev_a["type"] == "event" and ev_a["subscription"] == 1, ev_a

                # New client resumes shell subscription from `seq_before_work`
                resume_c = WireClient.unix(sock_a)
                try:
                    resume_c.hello("resume-client")
                    resume_c.send({"type": "request", "id": 30, "body": {
                        "method": "subscribe", "subscription": 10,
                        "target": {"kind": "shell"}, "after": seq_before_work,
                    }})
                    replayed = []
                    while True:
                        fr = resume_c.recv()
                        if fr["type"] == "response":
                            assert fr["id"] == 30 and fr["body"] == {"kind": "subscribed", "resumed": True}, fr
                            break
                        assert fr["type"] == "event" and fr["subscription"] == 10, fr
                        assert fr["sequence"] > seq_before_work, fr
                        replayed.append(fr)
                    assert len(replayed) >= 3, f"expected replayed shell events, got {len(replayed)}"

                    # Out-of-window cursor emits resync + fresh snapshot + resumed=False
                    resume_c.send({"type": "request", "id": 31, "body": {
                        "method": "subscribe", "subscription": 11,
                        "target": {"kind": "shell"}, "after": 999999,
                    }})
                    resync_f = resume_c.recv()
                    assert resync_f == {"type": "resync", "subscription": 11, "reason": "behind"}, resync_f
                    fresh_snap = resume_c.recv()
                    assert fresh_snap["type"] == "snapshot" and fresh_snap["subscription"] == 11, fresh_snap
                    ack31 = resume_c.recv()
                    assert ack31["type"] == "response" and ack31["body"] == {"kind": "subscribed", "resumed": False}, ack31
                finally:
                    resume_c.close()

                # 9. DeviceRegistry persistence (0o600) + schema-compliant hello errors
                bad_tcp = WireClient.tcp("127.0.0.1", port_a)
                try:
                    e1 = bad_tcp.hello("unauth-tcp")
                    assert e1["type"] == "error" and e1["code"] == "unauthenticated", e1
                finally:
                    bad_tcp.close()

                bad_pair = WireClient.tcp("127.0.0.1", port_a)
                try:
                    e2 = bad_pair.hello("bad-pair-tcp", pair={"proof": "dead-beef-0000-1111"})
                    assert e2["type"] == "error" and e2["code"] == "invalid_code", e2
                finally:
                    bad_pair.close()

                pcode = ca.ok(32, "create_pairing_code", label="workstation-laptop", role="operator")["code"]
                pair_tcp = WireClient.tcp("127.0.0.1", port_a)
                try:
                    ph = pair_tcp.hello("laptop-tcp", pair={"proof": pcode, "name": "my-laptop"})
                    assert ph["type"] == "hello" and ph["role"] == "operator", ph
                    dev_token = ph["paired"]["token"]
                finally:
                    pair_tcp.close()

                devices_file = state_a / "devices.json"
                assert devices_file.is_file(), f"missing {devices_file}"
                assert stat.S_IMODE(devices_file.stat().st_mode) == 0o600, oct(devices_file.stat().st_mode)

                # Observer role over TCP must be denied on operator-only admin/notifier methods
                obs_code = ca.ok(33, "create_pairing_code", label="tablet-observer", role="observer")["code"]
                obs_tcp = WireClient.tcp("127.0.0.1", port_a)
                try:
                    oh = obs_tcp.hello("obs-tcp", pair={"proof": obs_code, "name": "my-tablet"})
                    assert oh["type"] == "hello" and oh["role"] == "observer", oh
                    for op_only in ("register_notifier", "unregister_notifier", "read_policy_audit", "list_devices"):
                        ef = obs_tcp.err(340, op_only)
                        assert ef["code"] == "forbidden", (op_only, ef)
                finally:
                    obs_tcp.close()

            finally:
                for c in (ca, cb, sub_a, sub_b):
                    c.close()

            # Restart Daemon B and prove revoked peer link persists across daemon restart!
            stop_daemon(proc_b)
            proc_b = start_daemon(bin_path, env_b, sock_b)
            ca_recheck = WireClient.unix(sock_a)
            try:
                ca_recheck.hello("op-a-recheck")
                deny_after_restart = ca_recheck.err(39, "handoff_task", command_id=uid(), from_bot="chief",
                                                    to_bot="archivist@nas",
                                                    prompt="Must still fail after Daemon B restart")
                assert deny_after_restart["code"] == "policy_denied", deny_after_restart
            finally:
                ca_recheck.close()

            # Restart Daemon A and prove persisted device token STILL works!
            stop_daemon(proc_a)
            proc_a = start_daemon(bin_path, env_a, sock_a)
            tcp_after = WireClient.tcp("127.0.0.1", port_a)
            try:
                th = tcp_after.hello("laptop-after-restart", token=dev_token)
                assert th["type"] == "hello" and th["role"] == "operator", th
                # Verify remote TCP operator can also commit a task (commit.blood revalidate!)
                sub_res = tcp_after.ok(40, "submit_task", command_id=uid(), bot="chief", prompt="Remote TCP operator task")
                assert sub_res["kind"] == "task_submitted" and sub_res["bot"] == chief_id, sub_res
            finally:
                tcp_after.close()

            print("ALL multi-daemon handoff, policy, cursor resume, follow_up, and persistence checks PASSED!")
        finally:
            if proc_a is not None:
                stop_daemon(proc_a)
            if proc_b is not None:
                stop_daemon(proc_b)
            stop_pg()


if __name__ == "__main__":
    repo_root = Path(__file__).resolve().parent.parent
    bin_arg = Path(sys.argv[1]).resolve() if len(sys.argv) >= 2 else Path(os.environ.get("BOTD_BIN", "./botd")).resolve()
    schema_arg = Path(sys.argv[2]).resolve() if len(sys.argv) >= 3 else (repo_root / "store" / "initialize.sql").resolve()
    if not bin_arg.is_file():
        sys.exit(f"botd binary not found: {bin_arg}")
    if not schema_arg.is_file():
        sys.exit(f"schema not found: {schema_arg}")
    run_suite(bin_arg, schema_arg)
