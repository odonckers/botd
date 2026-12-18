---
title: Frames
description: Every frame type, request method and error code in version 1 of the botd wire protocol, with the fields each one carries and its rules.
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
| `curate_memory` | `bot`, `mind`, `call` | Passes a curation call to the memory server as the bot's agent. See [Curating memory](#curating-memory). |

A command id the server has already seen returns the first outcome and changes nothing. A client whose command has an unknown outcome sends it again under the same id.

A subscription's `target` is one of:

- `{"kind":"shell"}`: the summary of everything, meaning projects, thread summaries and the decision queue. It carries summary changes only, never transcripts.
- `{"kind":"thread","thread":"…"}`: one thread's latest turns with their items and requests, then every event of the thread.

### Curating memory

```json
{"type":"request","id":8,"body":{"method":"curate_memory","bot":"scout","mind":"bot","call":{"call":"pin","id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"}}}
```

The server passes the call to the [memory server](../memory/protocol.md) it is configured with, as the agent named `bot`, and answers with what the memory server said. `bot` is 1 to 64 lowercase letters, digits and `-`, and never `person`. `mind` is `bot` for the bot's own mind or `person` for the person's, and defaults to `bot`.

`call.call` names the call. Its other fields are the call's arguments:

| `call` | Fields | Reads only | Answer |
| --- | --- | --- | --- |
| `capabilities` | | yes | `capabilities` |
| `list` | `kinds` (optional), `pinned` (optional), `text` (optional), `limit` (optional, 1 to 500), `cursor` (optional) | yes | `page` |
| `read` | `id` | yes | `memory` |
| `export` | | yes | `exported` |
| `edit` | `id`, `change`: any of `content`, `kind`, `subject_ids`, `valid_to` (`null` clears it) | no | `memory` |
| `pin`, `unpin` | `id` | no | `memory` |
| `forget` | `id` | no | `forgotten` |
| `import` | `files`, each a `path` and its `content` | no | `imported` |

An observer may send the calls that read only. Only an operator may send the others. An agent may send none. A call that is not in the memory server's capabilities fails with `unsupported`, and nothing reaches the memory server. A memory server that is not configured, cannot be reached, or does not answer in time fails the request with `memory_unavailable`.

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
| `memory` | `curate_memory` | `answer`, what the memory server answered. See below. |

A `memory` response's `answer.answer` names the answer:

| `answer` | Fields |
| --- | --- |
| `capabilities` | `protocol`, `priming`, `server` (`name` and `version`) and `calls`, as the memory server's `GET /v1/capabilities` answers. |
| `page` | `memories`, newest first or best match first, and `next`, the cursor of the next page, absent on the last. |
| `memory` | `memory`, the memory object of the memory protocol. |
| `forgotten` | Nothing. |
| `exported` | `files`, each a `path` and its `content`. |
| `imported` | `imported`, how many files were imported, and `refused`, each a `path` and its `message`. |
| `refused` | `code`, one of `bad_request`, `unauthorized`, `forbidden`, `not_found` and `conflict`, and `message`, the memory server's sentence for a person, to show as it is. |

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
| `unsupported` | The memory server does not offer the call, by its capabilities. |
| `memory_unavailable` | No memory server is configured, or it cannot be reached or did not answer in time. |

### snapshot

```json
{"type":"snapshot","subscription":1,"sequence":42,"body":{"kind":"shell", …}}
```

A subscription's state at `sequence`, which is absent for an empty log. Every event frame that follows on the subscription comes after it. `body.kind` is `shell` or `thread`.

A thread snapshot holds the thread's latest turns, their items and requests. Every turn that is not over is in it. The first turn's `ordinal` says how many earlier turns it leaves out. It carries no output: every command result's `output` is empty and every tool result's is null. Fetch output with `item_output`.

### The shell

A `shell` snapshot's body holds what a front end needs to draw its pickers and queues. Every field is a list, in the order given, and every item has an `id` or another key that a change replaces it by.

| Field | Holds |
| --- | --- |
| `projects` | Each project that is not removed: `id`, `title`, `root`, `created_at`. |
| `threads` | Each thread, archived ones included: `id`, `project`, `title`, `provider`, `model`, `permission_mode`, `tools`, `origin`, `status`, `archived`, `turns`, `queued_turns`, `open_decisions`, `created_at`, `last_activity_at`, and `bot`. |
| `decisions` | Each open provider approval or question, oldest first. |
| `bots` | Each configured bot: `id`, `name`, and `standing_thread`, the id of its one current standing thread, absent until the server has made it. |

`bot` on a thread summary is the id of the bot the thread belongs to, and is absent for a plain session. A bot's standing thread is the thread whose id is its `standing_thread`. A front end that lists sessions skips every thread with a `bot`. The `thread_created` event, and so a thread snapshot, says it with a `role` of `{"type": "standing", "bot": id}`, and leaves `role` out for a session. A front end shows a bot by the `name` of the entry in `bots` that has its id, so a rename changes one entry and no thread summary.

The shell's changes are `project_upserted`, `project_removed`, `thread_upserted`, `decision_opened`, `decision_closed`, `bot_upserted` (`bot`, the whole entry, which replaces any with its id) and `bot_removed` (`bot`, an id). A bot is removed from the shell when its file is gone and its threads stay in `threads`. A change of a kind a client does not know folds as nothing.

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
