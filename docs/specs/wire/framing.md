---
title: Wire framing
description: How frames are encoded on the wire, the hello exchange that opens a connection, heartbeats, and the rules that keep versions compatible.
---

## Frames

The sender writes a four-byte unsigned big-endian length followed by that many bytes of UTF-8 JSON. Count bytes in the payload only. Each payload is an object with a `type` field. Here the first four bytes appear in hex.

```
00 00 00 14  {"type":"heartbeat"}
```

A frame is at most 16 MiB (16,777,216 bytes) of JSON. The receiver MUST close the connection when the length exceeds that limit.

A frame that is not a JSON object, has no `type`, or has a known `type` whose fields do not fit it, is malformed.

## Hello

The client sends `hello` before any request. The server waits for this frame before sending its own greeting. On the local socket a different first frame gets `hello_required`. [TCP authentication](./tcp.md#the-hello-on-tcp) has its own refusal rules.

```json
{"type":"hello","protocol":1,"client":"bot 0.1.0"}
```

| Field | Meaning |
| --- | --- |
| `protocol` | The protocol version the client speaks. |
| `client` | The client's name and version, for the server's log. |
| `token` | On TCP, the device token of a paired device. See [Wire over TCP](./tcp.md#the-hello-on-tcp). |
| `pair` | On TCP, the proof of a device that is pairing, in place of `token`. See [Pairing](./tcp.md#pairing). |

If the server cannot identify a local process or read the process ledger, it sends `forbidden` without a request id and closes the connection before returning any log metadata. An authenticated observer on TCP keeps read access.

The server answers an accepted client with its own `hello`:

```json
{"type":"hello","protocol":1,"server":"laptop","log_id":"0190a000-0000-7000-8000-000000000000","high_water":42,"role":"operator","heartbeat_ms":10000}
```

| Field | Meaning |
| --- | --- |
| `protocol` | The protocol version. A peer on another version is refused with `version_mismatch`. |
| `server` | The name clients show for this server. |
| `log_id` | The id of the server's event log. A client discards any state it kept from a log with another id. |
| `high_water` | The highest committed sequence. Absent for an empty log. A client whose cursor is beyond it discards its state. |
| `role` | The authenticated role. See [device roles](./tcp.md#roles) and [agent commands](./frames.md#commands-of-a-bots-agent). Local operator permissions differ from paired permissions. |
| `heartbeat_ms` | The heartbeat interval. |
| `paired` | Only in answer to a hello with `pair`: the new device's name, its token and the server's proof. See [Pairing](./tcp.md#pairing). |

## Reconnecting a client

In protocol 1, a client can reuse a thread cursor only for the same authenticated server, log and role, and only through the new high water mark. Compare the server name as well as the transport binding. A name alone cannot authenticate a peer. Discard incompatible views and cursors before announcing the new connection. A reconnect that changes the server, log or role must not replay presence from the prior connection. A role is current only while connected.

If the server refuses a subscription, remove its cached view and cursor together with marking it failed. If authentication fails or the pinned certificate changes, clear cached views before asking for pairing. A temporary transport outage may retain a visibly stale view. Reject a command queued for an earlier connection before writing it on a new one. An automatic retry must retain the original command id and stop when the route, server, log or role changes. Report an uncertain outcome with the original id so the caller can reconcile it on the original server. Neither the cursor nor a previous subscription authorizes a read or a command. The server checks each request again.

## Heartbeats

Each side sends `{"type":"heartbeat"}` when it has sent nothing else for `heartbeat_ms`. A server that hears nothing from a client for three intervals closes the connection. A client that hears nothing for three intervals reconnects.

## Compatibility

Within one protocol version, fields, frame types, methods and enum values are only added. A receiver skips what it does not know:

1. It ignores an unknown field.
2. It skips a frame of an unknown `type`.
3. A server answers a request of an unknown `method` with an `unknown_method` error under the request's id, and keeps the connection open.
4. It reads an unknown error code, resync reason, role or thread status as unknown. It treats an unknown role as `observer`.
5. It folds an unknown shell change as no change.
6. It folds a thread event it cannot read as an event that changed nothing, so the event still takes its version.
