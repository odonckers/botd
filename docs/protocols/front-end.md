---
title: Read the bot directory
description: Use Python to connect to a local botd socket, check the Wire greeting and count public bots without starting a task.
---

Build a small [Wire](../specs/wire/index.md) client. It prints the daemon name, your role and the number of public bots. It sends no message to a bot.

## What you need

Use Python 3 on a Unix system. Run the example under the account that runs [botd](../install.md#build-from-source). Check that your server supports [directory requests](../specs/wire/contacts.md#choose-a-bot).

## 1. Find the socket

Run `botd status`. Under `botd`, check that the daemon is running and copy its socket path. The memory socket speaks HTTP. If botd is stopped, [start the daemon](../install.md#run-the-daemon) before continuing.

## 2. Read and write frames

Save this as `directory.py`. The reader checks the [length prefix](../specs/wire/framing.md#frames) before decoding the payload as UTF-8 JSON.

### The script

```python
import json
import re
import socket
import sys


def uint(value):
    return type(value) is int and 0 <= value < 2**64


def uuid(value):
    pattern = r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}"
    return isinstance(value, str) and re.fullmatch(pattern, value, re.I)


def contact(entry):
    if not isinstance(entry, dict) or not uuid(entry.get("id")):
        return False
    name = entry.get("name")
    thread = entry.get("standing_thread")
    return (isinstance(name, str) and name != "person"
            and re.fullmatch(r"[a-z0-9-]{1,64}", name)
            and (thread is None or uuid(thread))
            and (entry.get("avatar") is None or isinstance(entry["avatar"], str)))


def send(conn, frame):
    data = json.dumps(frame).encode("utf-8")
    conn.sendall(len(data).to_bytes(4, "big") + data)


def reject_constant(value):
    raise ValueError(value)


def receive(stream):
    header = stream.read(4)
    size = int.from_bytes(header, "big")
    if len(header) != 4 or not 0 < size <= 16 * 1024 * 1024:
        sys.exit("Invalid frame length")
    data = stream.read(size)
    if len(data) != size:
        sys.exit("Incomplete frame")
    try:
        frame = json.loads(data.decode("utf-8"), parse_constant=reject_constant)
    except (ValueError, RecursionError):
        sys.exit("Invalid frame")
    if not isinstance(frame, dict) or not isinstance(frame.get("type"), str):
        sys.exit("Invalid frame")
    if frame["type"] == "error":
        if not (isinstance(frame.get("code"), str)
                and isinstance(frame.get("message"), str)
                and (frame.get("id") is None or uint(frame["id"]))):
            sys.exit("Invalid frame")
        sys.exit(f"{frame['code']}: {frame['message']}")
    return frame


with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(5)
    conn.connect(sys.argv[1])
    with conn.makefile("rb") as stream:
        send(conn, {"type": "hello", "protocol": 1, "client": "directory 1"})
        hello = receive(stream)
        water = hello.get("high_water")
        if not (hello["type"] == "hello"
                and uint(hello.get("protocol")) and hello["protocol"] == 1
                and isinstance(hello.get("server"), str)
                and isinstance(hello.get("role"), str)
                and uuid(hello.get("log_id")) and uint(hello.get("heartbeat_ms"))
                and (water is None or uint(water))):
            sys.exit("Expected Wire v1 hello")
        send(conn, {"type": "request", "id": 1,
                    "body": {"method": "list_contacts"}})
        while True:
            frame = receive(stream)
            if frame["type"] == "heartbeat":
                send(conn, {"type": "heartbeat"})
            elif frame["type"] == "response":
                if not uint(frame.get("id")) or frame["id"] != 1:
                    sys.exit("Unexpected response ID")
                body = frame.get("body")
                if not isinstance(body, dict) or body.get("kind") != "contacts":
                    sys.exit("Expected contacts")
                entries = body.get("entries")
                if not isinstance(entries, list) or not all(map(contact, entries)):
                    sys.exit("Invalid contacts")
                count = len(entries)
                label = "bot" if count == 1 else "bots"
                print(f"{hello['server']} ({hello['role']}): {count} public {label}")
                break
```

## 3. Say hello

Replace the path with the one you copied. Run the script once.

```sh
python3 directory.py /path/to/server.sock
```

The script checks the [server hello](../specs/wire/framing.md#hello) and sends `list_contacts` on the same connection. It waits for the response to request `1`. On a local server named `home` with one public bot, an operator sees

```text
home (operator): 1 public bot
```

## What you built

This is a one-request client. A count of zero means the server returned an empty list. Private bots can still accept an exact address. An internal bot stays out of both lookups.

If you see `unknown_method`, this server lacks directory support. If you see `forbidden`, check the connection role. Neither error is an empty list. Keep the directory unavailable in both cases. The administrative shell can contain private records.

[Open a conversation](../specs/wire/contacts.md#open-an-existing-conversation) to follow a single contact. For a persistent connection, implement the [heartbeat timer](../specs/wire/framing.md#heartbeats) even when the server sends no traffic.

## Next

### 4. Hand over the work

For a client that also sends work, see [Tasks](../specs/wire/frames.md#tasks). Keep the command ID across retries of the same submission.

### 5. Follow the task

Use the [appropriate shell](../specs/wire/contacts.md#administrative-inventory) for your role. Apply the snapshot and subsequent events for that subscription. See [Wire frames](../specs/wire/frames.md) for ordering and recovery.
