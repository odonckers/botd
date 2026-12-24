---
title: Read the bot directory
description: Use Python to connect to a local botd socket, check the Wire greeting and count public bots without starting a task.
---

Build a small [Wire](../specs/wire/index.md) client. It prints the daemon name, your role and the number of public bots. It sends no message to a bot.

## What you need

Use Python 3.9 or later on a Unix system. Run the example under the account that runs [botd built from source](../install.md#build-from-source). The daemon needs to support [directory requests](../specs/wire/contacts.md#choose-a-bot). No SDK or model account is needed for this read.

## 1. Find the socket

Run `botd status`. Under `botd`, check that the daemon is running and copy its socket path. The memory socket speaks HTTP. If botd is stopped, [start the daemon](../install.md#run-the-daemon) before continuing.

## 2. Read and write frames

Save this as `directory.py`. The reader checks the [length prefix](../specs/wire/framing.md#frames) before reading the payload. A buffered read can collect bytes from several socket writes.

### The script

```python
import json
import socket
import sys


def send(conn, frame):
    data = json.dumps(frame).encode("utf-8")
    conn.sendall(len(data).to_bytes(4, "big") + data)


def receive(stream):
    header = stream.read(4)
    size = int.from_bytes(header, "big")
    if len(header) != 4 or not 0 < size <= 16 * 1024 * 1024:
        sys.exit("Invalid frame length")
    data = stream.read(size)
    if len(data) != size:
        sys.exit("Incomplete frame")
    frame = json.loads(data)
    if not isinstance(frame, dict) or not isinstance(frame.get("type"), str):
        sys.exit("Invalid frame")
    if frame["type"] == "error":
        sys.exit(f"{frame['code']}: {frame['message']}")
    return frame


with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(5)
    conn.connect(sys.argv[1])
    with conn.makefile("rb") as stream:
        send(conn, {"type": "hello", "protocol": 1, "client": "directory 1"})
        hello = receive(stream)
        if hello["type"] != "hello" or hello.get("protocol") != 1:
            sys.exit("Expected Wire v1 hello")
        send(conn, {"type": "request", "id": 1,
                    "body": {"method": "list_contacts"}})
        while True:
            frame = receive(stream)
            if frame["type"] == "heartbeat":
                send(conn, {"type": "heartbeat"})
            elif frame["type"] == "response" and frame.get("id") == 1:
                body = frame["body"]
                if body.get("kind") != "contacts" or not isinstance(body.get("entries"), list):
                    sys.exit("Expected contacts")
                print(f"{hello['server']} ({hello['role']}): {len(body['entries'])} public bots")
                break
```

## 3. Say hello

Replace the path with the one you copied. Run the script once.

```sh
python3 directory.py /path/to/server.sock
```

The script checks the [server hello](../specs/wire/framing.md#hello) and sends `list_contacts` on the same connection. It waits for the response to request `1`. For an observer on a server called `home` with no public bots, the result is

```text
home (observer): 0 public bots
```

## What you built

This is a one-request client. A count of zero means the server returned an empty list. Private bots can still accept an exact address. An internal bot stays out of both lookups.

If you see `unknown_method`, this server lacks directory support. If you see `forbidden`, check the connection role. Neither error is an empty list. Keep the directory unavailable in both cases. The administrative shell can contain private records.

## Next

[Open a conversation](../specs/wire/contacts.md#open-an-existing-conversation) to follow a single contact. For a persistent connection, implement the [heartbeat timer](../specs/wire/framing.md#heartbeats) even when the server sends no traffic.

## 4. Hand over the work

For a client that also sends work, see [Tasks](../specs/wire/frames.md#tasks). Keep the command ID across retries of the same submission.

## 5. Follow the task

Use the [appropriate shell](../specs/wire/contacts.md#administrative-inventory) for your role. Apply the snapshot and subsequent events for that subscription. See [Wire frames](../specs/wire/frames.md) for ordering and recovery.
