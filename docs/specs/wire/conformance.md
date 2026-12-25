---
title: Check a Wire implementation
description: Test a local Wire connection with Python. Send an unknown method, read the server description on the same socket and diagnose framing errors.
---

Run `botd status` and copy the running daemon's Unix socket path. Use the
[botd source build](../../install.md#build-from-source) under the same account.
The check below sends one unknown method, then reads the server description
on the same connection. It starts no work and prints no server data.

[Wire](./index.md) defines the open protocol. [Framing](./framing.md) and
[frames](./frames.md) define the exchange. These checks illustrate those
rules against botd. The [client](https://github.com/odonckers/botd/blob/main/crates/botd-protocol/schema/client-frame.json)
and [server](https://github.com/odonckers/botd/blob/main/crates/botd-protocol/schema/server-frame.json)
JSON Schemas describe the shapes known to the `botd-protocol` package.
Use the copies from the revision you test. A schema alone cannot check
ordering, authority or [compatibility with newer peers](./framing.md#compatibility).

## One connection, two requests

Save this as `check_wire.py`. The probe expects a local operator connection
and uses a short timeout. It checks the fields needed for this exchange.
For a general decoder, preserve unsigned 64-bit request and subscription
ids exactly, even above the range of consecutive integers in a double.

```python
import json
import socket
import sys


def exchange(conn, reader, frame):
    data = json.dumps(frame, separators=(",", ":")).encode("utf-8")
    conn.sendall(len(data).to_bytes(4, "big") + data)
    while True:
        header = reader.read(4)
        size = int.from_bytes(header, "big")
        if len(header) != 4 or not 0 < size <= 16777216:
            raise SystemExit("Missing or invalid length")
        data = reader.read(size)
        if len(data) != size:
            raise SystemExit("Incomplete frame")
        reply = json.loads(data.decode("utf-8"))
        if reply["type"] != "heartbeat":
            return reply


with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(5)
    conn.connect(sys.argv[1])
    with conn.makefile("rb") as reader:
        hello = exchange(conn, reader, {
            "type": "hello", "protocol": 1, "client": "wire-check"
        })
        if (hello["type"] != "hello" or hello["protocol"] != 1
                or hello["role"] != "operator"):
            raise SystemExit("Expected a local operator hello")
        error = exchange(conn, reader, {
            "type": "request", "id": 7, "body": {"method": "wire_probe_missing"}
        })
        if (error["type"], error["id"], error["code"]) != ("error", 7, "unknown_method"):
            raise SystemExit("Expected unknown_method for request 7")
        print(error["id"], error["code"])
        reply = exchange(conn, reader, {
            "type": "request", "id": 8, "body": {"method": "describe_server"}
        })
        if (reply["type"], reply["id"], reply["body"]["kind"]) != ("response", 8, "server"):
            raise SystemExit("Expected a server description for request 8")
        print(reply["id"], reply["body"]["kind"])
```

Run the probe in a Unix shell. Paste the socket path when `read` waits for input.

```sh
read -r socket
python3 check_wire.py "$socket"
```

Expected output

```text
7 unknown_method
8 server
```

For a byte comparison, the first payload is
`{"type":"hello","protocol":1,"client":"wire-check"}`.
Its [length prefix](./framing.md#frames) is `00 00 00 33` in hex.
Split the prefix across reads and try two frames in one write.
Check that each payload decodes once, in order. In a long-running
client, handle [heartbeats](./framing.md#heartbeats) independently of requests.

## Diagnose a failed exchange

Use a fresh local connection for each closing case. Match the
[error code and id](./frames.md#error) independently of the message text.

| Input to botd | Observable result | Next action |
| --- | --- | --- |
| Heartbeat before hello | `hello_required`, no id, close | Start with [hello](./framing.md#hello). |
| Hello with `protocol` set to 2 against protocol 1 | `version_mismatch`, no id, close | Check the versions each peer supports. |
| Unknown frame type after hello | No reply for that frame | Check that request 8 still succeeds. |
| Request 9 with only `{"method":"subscribe"}` in its body | `malformed` with id 9 | Correct the [request](./frames.md#request) and continue. |
| Request with string id `"7"`, incomplete credit object or second hello | `malformed` without an id, close | Fix the encoder and reconnect. |
| Length prefix `01 00 00 01` | Close without a payload read | Reject oversized lengths before allocating a buffer. |

If the socket closes before a greeting, check the socket path and the
[local account and process checks](./index.md#shape-of-a-connection).
For a remote connection, use [TCP authentication](./tcp.md) instead.

Once request 8 succeeds, [test how your client recovers](./recovery.md)
when updates arrive early, stall or cross a reconnect.
