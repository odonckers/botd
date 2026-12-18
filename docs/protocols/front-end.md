---
title: Write a front end
description: "Build a small botd client in Python that says hello, hands a bot a task over the wire protocol, and follows the task until it is done."
---

In this tutorial you write a front end of your own: a Python script of under 100 lines that connects to botd, hands the default bot a task, and prints the task's phase as it changes. It uses nothing but the [wire protocol](../specs/wire/index.md) and Python's standard library, so the same steps work in any language.

## What you need

- botd running on this machine, with a default bot that can work, as [Install botd](../install.md) says: Claude Code installed and signed in is enough.
- Python 3.9 or later.

## 1. Find the socket

botd listens on a Unix socket at `$XDG_RUNTIME_DIR/botd/server.sock`, or at `$XDG_STATE_HOME/botd/run/server.sock` when `XDG_RUNTIME_DIR` is unset. `botd status` prints the path.

## 2. Read and write frames

Every frame is a 4-byte big-endian length, then that many bytes of one JSON object, as [Wire framing](../specs/wire/framing.md#frames) says. `send` and `receive` in the script below do that, and nothing else.

## 3. Say hello

Your first frame is a `hello` with the protocol version. botd answers with its own, which names the server and your connection's role. Until then, botd answers nothing.

## 4. Hand over the work

A `submit_task` request hands a bot work, as [Tasks](../specs/wire/frames.md#tasks) says. Leave out `bot`, and the server's default bot takes it. The request carries a `command_id`, a version 7 UUID you make, so that sending it again after a dropped connection files no second task. The response names the task.

## 5. Follow the task

A `subscribe` request on the `shell` target sends a snapshot of everything the server holds, then each change as an event. The script looks for its task in the snapshot's `tasks`, then in each `task_upserted` change, and prints the phase and what the bot says it is doing. It answers heartbeats, so botd keeps the connection open while the bot works.

## The script

Save this as `hand_over.py`:

```python
import json, os, secrets, socket, struct, sys, time, uuid

def socket_path():
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if runtime:
        return os.path.join(runtime, "botd", "server.sock")
    state = os.environ.get("XDG_STATE_HOME", os.path.expanduser("~/.local/state"))
    return os.path.join(state, "botd", "run", "server.sock")

def uuid7():
    ms = time.time_ns() // 1_000_000
    raw = bytearray(ms.to_bytes(6, "big") + secrets.token_bytes(10))
    raw[6] = (raw[6] & 0x0F) | 0x70  # version 7
    raw[8] = (raw[8] & 0x3F) | 0x80  # the RFC 9562 variant
    return str(uuid.UUID(bytes=bytes(raw)))

def send(conn, frame):
    data = json.dumps(frame).encode()
    conn.sendall(struct.pack(">I", len(data)) + data)

def read_exactly(conn, n):
    data = b""
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            sys.exit("botd closed the connection")
        data += chunk
    return data

def receive(conn):
    (length,) = struct.unpack(">I", read_exactly(conn, 4))
    return json.loads(read_exactly(conn, length))

def answer(conn, request_id):
    while True:
        frame = receive(conn)
        if frame.get("id") == request_id and frame["type"] in ("response", "error"):
            if frame["type"] == "error":
                sys.exit(frame["message"])
            return frame["body"]

conn = socket.socket(socket.AF_UNIX)
conn.connect(socket_path())

# 1. Say hello.
send(conn, {"type": "hello", "protocol": 1, "client": "hand-over 0.1"})
hello = receive(conn)
print(f"connected to {hello['server']} as {hello['role']}")

# 2. Hand the default bot some work.
prompt = " ".join(sys.argv[1:]) or "Say hello."
send(conn, {"type": "request", "id": 1, "body": {
    "method": "submit_task",
    "command_id": uuid7(),
    "prompt": prompt,
    "project": {"kind": "path", "path": os.getcwd()},
}})
task = answer(conn, 1)["task"]
print(f"task {task}")

# 3. Follow the shell, and print the task's phase as it changes.
send(conn, {"type": "request", "id": 2, "body": {
    "method": "subscribe", "subscription": 1, "target": {"kind": "shell"},
}})
last = None
while True:
    frame = receive(conn)
    if frame["type"] == "heartbeat":
        send(conn, {"type": "heartbeat"})
        continue
    if frame["type"] == "snapshot":
        tasks = [t for t in frame["body"]["tasks"] if t["id"] == task]
    elif frame["type"] == "event":
        tasks = [c["task"] for c in frame["body"]["changes"]
                 if c["kind"] == "task_upserted" and c["task"]["id"] == task]
    else:
        continue
    for t in tasks:
        line = f"{t['phase']}: {t.get('doing', '')}".rstrip(": ")
        if line != last:
            print(line)
            last = line
        if t["phase"] in ("done", "failed", "cancelled"):
            sys.exit(0 if t["phase"] == "done" else 1)
```

Run it in a folder you want the work done in:

```sh
python3 hand_over.py "List the five largest files here and say what each one is for."
```

It prints the server's name, the task's id, then a line each time the task changes, and exits when the task is done, failed or cancelled. Your lines will differ, but look like this:

```
connected to laptop as operator
task 0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01
queued
working: reading the folder
done
```

The same task shows in `bot tasks`, in the TUI and in every other front end attached to botd, because they all read the same shell.

## What you built

A front end that speaks the wire protocol: framing, the hello, a request with a command id, and a subscription. Everything else a front end does is more requests and more of the shell.

## Next

- [Wire frames](../specs/wire/frames.md): every request, response and change, and the thread subscription that streams a conversation.
- [Wire framing](../specs/wire/framing.md#compatibility): how to stay compatible as the protocol grows.
- The [Raycast extension](https://github.com/odonckers/botd-raycast): a full front end in TypeScript.
- [Client packages](https://github.com/odonckers/botd/blob/main/plans/sdks.md): planned packages in Rust, TypeScript, Python and Go that do this work for you.
