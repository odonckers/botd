---
title: Frames
description: Every frame type, request method and error code in protocol version 1.
---

Each section names one frame by its `type`. Fields marked optional are left out when absent.

## Client to server

### hello

The client's first frame. See [Framing](./framing.md#hello).

### request

```json
{"type":"request","id":7,"body":{"method":"describe_server"}}
```

The client picks `id`, and must not reuse it on a connection while that request is open. The server answers with a `response` or an `error` under the same `id`, in any order relative to other requests. `body.method` names the request:

| Method | Fields | What it does |
| --- | --- | --- |
| `subscribe` | `subscription`, `target`, `after` (optional) | Starts a subscription. The client picks the subscription id, so frames for it can arrive before the response. Without `after`, or when the server cannot resume from it, a snapshot follows. Otherwise only the events after `after` follow. |
| `unsubscribe` | `subscription` | Ends a subscription. No frame for it follows the response. |
| `describe_server` | | Asks what the server is and what it offers. |
| `thread_command` | `thread`, `command_id`, `command` | Sends a command to a thread. |
| `project_command` | `project`, `command_id`, `command` | Sends a command to a project. |
| `item_output` | `thread`, `item` | Fetches the output of a command or tool item, which a thread snapshot leaves out. |

A command id the server has already seen returns the first outcome and changes nothing. A client whose command has an unknown outcome sends it again under the same id.

A subscription's `target` is one of:

- `{"kind":"shell"}`: the summary of everything, meaning projects, thread summaries and the decision queue. It carries summary changes only, never transcripts.
- `{"kind":"thread","thread":"…"}`: one thread's latest turns with their items and requests, then every event of the thread.

### credit

```json
{"type":"credit","subscription":1,"frames":64}
```

Lets the server send `frames` more ephemeral frames on a subscription. The server drops an ephemeral frame it has no credit for. It never queues one.

### heartbeat

See [Framing](./framing.md#heartbeats).

## Server to client

### hello

The server's answer to the client's hello. See [Framing](./framing.md#hello).

### response

```json
{"type":"response","id":7,"body":{"kind":"unsubscribed"}}
```

`body.kind` matches the request's method:

| Kind | Answers | Contents |
| --- | --- | --- |
| `subscribed` | `subscribe` | `resumed`: true when the events after `after` follow, false when a snapshot follows. |
| `unsubscribed` | `unsubscribe` | Nothing. |
| `server` | `describe_server` | The server, its provider instances and the defaults a new thread takes. |
| `outcome` | `thread_command`, `project_command` | `result` is `accepted`, with `events`, the number of events recorded, and `through`, the highest committed sequence after them (absent for an empty log). Or `result` is `rejected`, with the `rejection`. The server keeps a rejection, so a retry under the same id gets it again. |
| `item_output` | `item_output` | `result`, the item's output. Absent when the thread or item is unknown, or the item has no result yet. |

### error

```json
{"type":"error","id":7,"code":"forbidden","message":"An observer cannot send commands."}
```

A request that failed. Without an `id`, a problem with the connection itself, after which the server closes it. `message` is a sentence for the user.

| Code | Meaning |
| --- | --- |
| `version_mismatch` | The two sides speak different protocol versions. The message says which side must update. |
| `hello_required` | The first frame was not a hello. |
| `not_ready` | The server is still starting. Retry shortly. |
| `forbidden` | The connection's role does not allow the request. |
| `malformed` | A frame that is not valid JSON or does not fit its type. |
| `unavailable` | The outcome is unknown. Retry with the same command id. |
| `command_id_taken` | The command id was already used on another stream. Nothing was written. Send the command again under a new id. |
| `reserved_command_id` | The command id is a version 5 UUID, which the server keeps for ids it derives. Use a version 7 UUID. |
| `thread_stopped` | The thread takes no commands until the server restarts. |
| `subscription_exists` | The subscription id is already in use on this connection. |
| `unknown_subscription` | No subscription has this id on this connection. |
| `internal` | The server failed in a way the client cannot fix. |
| `unknown_method` | The request's method is one this server does not know. The connection stays open. |
| `too_large` | The answer or snapshot does not fit in one frame. |

### snapshot

```json
{"type":"snapshot","subscription":1,"sequence":42,"body":{"kind":"shell", …}}
```

A subscription's state at `sequence`, which is absent for an empty log. Every event frame that follows on the subscription comes after it. `body.kind` is `shell` or `thread`.

A thread snapshot holds the thread's latest turns, their items and requests. Every turn that is not over is in it. The first turn's `ordinal` says how many earlier turns it leaves out. It carries no output: every command result's `output` is empty and every tool result's is null. Fetch output with `item_output`.

### event

```json
{"type":"event","subscription":1,"sequence":43,"previous":42,"body":{"kind":"shell","changes":[…]}}
```

One change on a subscription. `sequence` is the log sequence of the event that caused it. `previous` is the sequence of the previous event on this subscription, of its snapshot, or the `after` it resumed from. It is absent when that snapshot was of an empty log. A client whose last applied sequence differs from `previous` has missed an event, and subscribes again.

A thread event's body is the event as the log recorded it: its `version` in the thread's stream from 1, the `command` that caused it, `recorded_at`, the `event`, and `output_elided` when its output was left out because the frame would have been too large.

### delta

```json
{"type":"delta","subscription":1,"delta":{…}}
```

Streaming output on a thread subscription. Best effort: the server sends it only against credit and never stores it. The settled item replaces it.

### resync

```json
{"type":"resync","subscription":1,"reason":"behind"}
```

The server ended a subscription, and the client must take it again from a snapshot. No frame for it follows.

| Reason | Meaning |
| --- | --- |
| `behind` | The client fell too far behind, and the server stopped buffering for it. |
| `too_large` | An event did not fit in a frame. A new snapshot leaves out what did not fit, or the subscribe request fails with `too_large`. |

### heartbeat

See [Framing](./framing.md#heartbeats).
