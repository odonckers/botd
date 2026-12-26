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
rules against botd. The [client](https://github.com/odonckers/botd/blob/3eefb3f3a98175a7f85b19324947e1a8164025bd/crates/botd-protocol/schema/client-frame.json)
and [server](https://github.com/odonckers/botd/blob/3eefb3f3a98175a7f85b19324947e1a8164025bd/crates/botd-protocol/schema/server-frame.json)
JSON Schemas describe the shapes known to the `botd-protocol` package.
These links pin the source used for the probe. For other builds, use their schemas. A schema alone cannot check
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
        kind = reply.get("type") if isinstance(reply, dict) else None
        if not isinstance(kind, str):
            raise SystemExit("Missing or invalid frame type")
        if kind == "error" and reply.get("id") is None:
            raise SystemExit(f"Connection error: {reply.get('code', 'unknown')}")
        if kind in ("hello", "response", "error"):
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
        if (error["type"] != "error" or error.get("id") != 7
                or error.get("code") != "unknown_method"):
            raise SystemExit("Expected unknown_method for request 7")
        print(error["id"], error["code"])
        reply = exchange(conn, reader, {
            "type": "request", "id": 8, "body": {"method": "describe_server"}
        })
        if (reply["type"] != "response" or reply.get("id") != 8
                or reply["body"]["kind"] != "server"):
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
The probe waits for each reply. To test pipelining separately, split the
prefix across reads, then write both requests together after hello.
Decode frames once in stream order. Match replies by [request id](./frames.md#request)
even if 8 finishes before 7. Dispatch [subscription updates](./recovery.md#exercise-a-subscription-under-load)
as they arrive and handle [heartbeats](./framing.md#heartbeats) independently of requests.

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

For [activity filters](./frames.md#reading-the-activity-log), send a real
calendar date or a full RFC 3339 timestamp with an offset when specifying
an instant. In a local operator test, the source daemon accepted
`2026-12-18 00:00` as `query.since` in a `query_activity` filter. Use
`2026-12-18T00:00:00Z` for midnight UTC across implementations.
`not-a-date` failed decoding with `malformed`. The date-shaped
`2026-02-30` reached the database and returned `invalid_query`.

If the socket closes before a greeting, check the socket path and the
[local account and process checks](./index.md#shape-of-a-connection).
For a remote connection, use [TCP authentication](./tcp.md) instead.

Once request 8 succeeds, [test how your client recovers](./recovery.md)
when updates arrive early, stall or cross a reconnect.
