"""Exercise a real local daemon and two scoped memory implementations."""
from contextlib import contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid


BOT_ID = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"
AGENT = "bot-" + BOT_ID
ORIGINAL = "The orchard gate sticks."
EDITED = "The orchard gate was oiled.\n\n**Café** & <garden>"
READ = ["list", "read"]
WRITE = READ + ["remember", "edit", "prime_with_person"]


def private_json(path, value):
    with tempfile.NamedTemporaryFile("w", dir=path.parent, delete=False) as out:
        json.dump(value, out)
    os.replace(out.name, path)


@contextmanager
def running(cmd, env, ready):
    restarting = ready.is_socket()
    with tempfile.TemporaryFile() as log:
        proc = subprocess.Popen(cmd, env=env, cwd=env["HOME"], stdin=subprocess.DEVNULL,
                                stdout=log, stderr=subprocess.STDOUT, umask=0o077)
        try:
            deadline = time.monotonic() + 30
            while True:
                if not restarting and ready.is_socket():
                    break
                if ready.is_socket():
                    try:
                        with socket.socket(socket.AF_UNIX) as check:
                            check.connect(str(ready))
                        break
                    except (ConnectionRefusedError, FileNotFoundError):
                        pass
                elif ready.is_file():
                    break
                if proc.poll() is not None or time.monotonic() >= deadline:
                    log.seek(0)
                    raise RuntimeError(log.read().decode(errors="replace")[-2000:])
                time.sleep(.02)
            yield log
            assert proc.poll() is None, "service exited early"
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


class Owner:
    def __init__(self, home):
        self.home = home
        self.token = secrets.token_hex(32)
        self.policy = home / "access.json"
        self.socket = home / "botd-mem/memory.sock"
        self.grant(self.token, WRITE)

    def grant(self, token, calls):
        grants = [dict(agent=AGENT, token_sha256=sha256(token.encode()).hexdigest(),
                       expires=int(time.time()*1000)+300000, calls=calls)] if calls else []
        private_json(self.policy, dict(version=1, grants=grants))

    def serve(self, binary):
        env = dict(HOME=self.home, XDG_RUNTIME_DIR=self.home, MEMD_TEST_HOME=self.home,
                   BOTD_MEM_ACCESS_FILE=self.policy)
        return running([binary, "serve"], env, self.socket)

    def client(self, *args, token=None, error=None):
        result = subprocess.run([PROBE, self.socket, AGENT, *args], cwd=self.home,
                                env={"MEMORY_TEST_TOKEN": token or self.token},
                                timeout=8, capture_output=True, text=True)
        if error:
            assert result.returncode == 2 and result.stderr.strip() == error and not result.stdout, result
            return error
        assert result.returncode == 0, result
        return json.loads(result.stdout)


def daemon(owner, home, address, token, reader, mid):
    config = home / ".config/botd"
    (config / "bots").mkdir(parents=True)
    (config / "bots/scout.toml").write_text(f'id = "{BOT_ID}"\ninstructions = "Stay idle."\n')
    # A bot declaration needs a profile. No turn may launch an agent here.
    (config / "config.toml").write_text(f"""[memory]
server = "{address}"
[hosts.local]
autostart = false
[profiles.claude]
binary = "/usr/bin/false"
""")
    credentials = home / "credentials.json"
    private_json(credentials, dict(version=1, socket=str(address), tokens=[dict(agent=AGENT, token=token)]))
    pg = Path(shutil.which("initdb")).parent
    env = dict(HOME=home, XDG_RUNTIME_DIR=home, PATH=f"{pg}:/usr/bin:/bin", LANG="C.UTF-8",
               BOTD_MEM_SOCKET_CREDENTIALS=credentials)

    def cli(*args, denied=False):
        p = subprocess.run([BOTD, "memory", *args], cwd=home, env=env,
                           capture_output=True, text=True, timeout=15)
        if denied:
            assert p.returncode != 0 and "denied" in p.stderr and not p.stdout, p
        else:
            assert p.returncode == 0, p
            return p.stdout

    with running([BOTD, "serve"], env, home / "botd/server.json"):
        assert mid in cli("list", "scout")
        assert mid in cli("search", "scout", "oiled")
        shown = cli("show", "scout", mid[:16])
        assert mid in shown and EDITED in shown, shown
        owner.grant(None, [])
        cli("show", "scout", mid, denied=True)
        owner.grant(reader, READ)
        assert cli("show", "scout", mid) == shown
        return shown


def attach(owner, mid):
    reader = secrets.token_hex(32)
    ingress = secrets.token_hex(32)
    owner.grant(reader, READ)
    owner.client("read", mid, error="forbidden")
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        address = home / "preview.sock"
        env = dict(HOME=home, MEMORY_TEST_INGRESS=ingress, MEMORY_TEST_TOKEN=reader)
        with running([PROBE, owner.socket, AGENT, "attach", address], env, address) as audit:
            shown = daemon(owner, home, address, ingress, reader, mid)
            trace = os.pread(audit.fileno(), 4096, 0)
            assert b"memlib list 200" in trace and b"memlib read 200" in trace, trace
            assert b"memlib read 403" in trace, trace
            print("botd serve -> memlib -> memd", trace.decode().splitlines())
            return shown


def prime(owner):
    layers = owner.client("prime", "orchard")
    assert uuid.UUID(layers.pop("decision_id")).version == 7
    assert "oiled" in layers["cued"]["text"]
    return layers


def offline(owner, binary, mid):
    with owner.serve(binary):
        before = owner.client("read", mid)
        assert before == dict(id=mid, kind="fact", mind=AGENT, content=ORIGINAL)
        assert owner.client("recall", "sticks")["memories"] == [before]
        edited = owner.client("edit", mid, EDITED)
        assert edited == before | {"content": EDITED}
        assert not owner.client("recall", "sticks")["memories"]
        assert owner.client("recall", "oiled")["memories"] == [edited]
        layers = prime(owner)
        owner.grant(None, [])
        for args in [("read", mid), ("edit", mid, "denied"), ("recall", "orchard"), ("prime", "orchard")]:
            owner.client(*args, error="forbidden")
    with owner.serve(binary):
        owner.client("read", mid, error="forbidden")
        owner.grant(owner.token, WRITE)
        assert owner.client("read", mid) == edited
        assert prime(owner) == layers
        owner.grant(None, [])
    print(binary.name, "edit, recall, Priming, revocation and restart passed")
    return edited, layers


def copy_store(source, target, backup):
    for action, owner in (("backup", source), ("restore", target)):
        subprocess.run([RUST, action, backup], env={"HOME": owner.home}, cwd=owner.home,
                       check=True, timeout=10, umask=0o077)


def isolation(owner, mid):
    with tempfile.TemporaryDirectory() as temp:
        other = Owner(Path(temp))
        with other.serve(BLOOD):
            other.client("read", mid, error="not_found")
            other.client("read", mid, token=owner.token, error="forbidden")
            assert not other.client("recall", "orchard")["memories"]
            assert not other.client("prime", "orchard")["cued"]["text"]
            foreign = other.client("create", "cobalt")["id"]
            owner.client("read", foreign, error="not_found")
            owner.client("read", mid, token=other.token, error="forbidden")
            assert not owner.client("recall", "cobalt")["memories"]
    print("same agent, isolated owners passed")


def comparable_show(shown):
    # Rust prints .080Z where Blood prints .08Z. Preserve every significant digit.
    header, body = shown.split("\n\n", 1)
    return re.sub(r"^((?:recorded|updated): .+?)(?:\.(\d+))?Z$",
                  lambda m: m[1] + ("." + (m[2] or "")).rstrip("0").rstrip(".") + "Z",
                  header, flags=re.MULTILINE), body


def qualify(root):
    def fresh(name):
        path = root / name
        path.mkdir(mode=0o700)
        return Owner(path)

    original, reference, restored = fresh("original"), fresh("reference"), fresh("restored")
    with original.serve(BLOOD):
        mid = original.client("create", ORIGINAL)["id"]
        assert uuid.UUID(mid).version == 7
        isolation(original, mid)
    # Restore a common seed so IDs, recorded dates and rendered refs compare exactly.
    copy_store(original, reference, root / "seed")
    edited, layers = offline(original, BLOOD, mid)
    assert offline(reference, RUST, mid) == (edited, layers)
    with original.serve(BLOOD):
        shown = attach(original, mid)
    copy_store(original, restored, root / "committed")
    with restored.serve(BLOOD):
        assert restored.client("read", mid) == edited
        assert prime(restored) == layers
    with original.serve(RUST):
        original.grant(original.token, WRITE)
        assert original.client("read", mid) == edited
        assert prime(original) == layers
        reader = secrets.token_hex(32)
        original.grant(reader, READ)
        with tempfile.TemporaryDirectory() as temp:
            direct = daemon(original, Path(temp), original.socket, reader, reader, mid)
            assert comparable_show(direct) == comparable_show(shown), (direct, shown)
    print("restore and direct Rust daemon rollback passed")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Run without optimization to enable qualification assertions")
    PROBE, BLOOD, RUST, BOTD = [Path(arg).resolve(strict=True) for arg in sys.argv[1:]]
    with tempfile.TemporaryDirectory() as tmp:
        qualify(Path(tmp))
