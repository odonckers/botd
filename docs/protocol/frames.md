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
| `query_activity` | `query` | Reads the activity log as the connection's role: filtered rows or spans, one row in full, or read-only SQL. See [Reading the activity log](#reading-the-activity-log). |
| `prune_activity` | `before` | Deletes the steps recorded before an instant, which is a duration ago, a date or an RFC 3339 instant, and the body files no step or event names any more. Never events. An operator only. See [Reading the activity log](#reading-the-activity-log). |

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

### Reading the activity log

```json
{"type":"request","id":9,"body":{"method":"query_activity","query":{"by":"filter","kind":["tool.*"],"since":"2h","grep":"cargo","limit":50}}}
{"type":"request","id":10,"body":{"method":"query_activity","query":{"by":"show","id":"3f2a9c01"}}}
{"type":"request","id":11,"body":{"method":"query_activity","query":{"by":"sql","statement":"select kind, count(*) from activity group by 1"}}}
{"type":"request","id":12,"body":{"method":"prune_activity","before":"2026-01-01"}}
```

The server answers as the connection's role. An operator reads everything. An agent reads only the rows of its own session, or of its own bot and the bots it oversees. The [activity log](../log.md) describes the rows and what the commands print. `query.by` names the form:

| `by` | Fields | What it asks |
| --- | --- | --- |
| `filter` | `bot`, `session`, `thread`, `task`, `kind`, `since`, `until`, `grep`, `order`, `order_by`, `limit`, `after`, `select`, all optional | The rows, or the spans `select` names, that match every field given. |
| `show` | `id` | One row in full, or one span when `id` is a span id. |
| `sql` | `statement`, `limit` (optional) | One read-only SQL statement. |

The fields of `filter`:

| Field | Meaning |
| --- | --- |
| `bot`, `session`, `thread`, `task` | The row has this id. `task` matches nothing until tasks exist. |
| `kind` | A list of kinds. A row matches when its kind matches any of them. `*` stands for any run of characters, as in `tool.*`. |
| `since`, `until` | The first and last instant to match. Each is a duration ago (`30s`, `15m`, `2h`, `7d` or `1w`), a date (`2026-12-18`, midnight UTC), or an RFC 3339 instant. Text that is none of these makes the frame `malformed`, and nothing reaches the log. |
| `grep` | The row's summary or body contains this text, ignoring case. |
| `order` | `asc` or `desc`, by the time `order_by` names. Default `asc`. |
| `order_by` | What `order` and `after` go by. `at`, the default, is the time a step happened. `written` is the time its row was written. Rows are written in that order, so a client that follows the log by it, asking again after the cursor of the last row it has, misses none, however late a step was written. Only rows go by `written`: with `select` set to `spans` or `open_spans` it is refused. |
| `limit` | The most rows in the answer, from 1 to 1000. Default 100. |
| `after` | The `next` cursor of an earlier answer, to continue after its last row, or the cursor of any row: its time, going by `order_by`, and its `id`, joined by `\|`. Anything else makes the frame `malformed`. |
| `select` | `rows`, the default, answers one row for each step and event. `spans` answers one row for each span, with its duration, in place of its two rows. `open_spans` answers only the spans that have started and not ended. |

The answer is an `activity` response. Its `answer.answer` names the shape:

| `answer` | Answers | Fields |
| --- | --- | --- |
| `rows` | `filter` | `rows`, each with `id`, `at`, `written`, `kind`, `phase`, `origin`, `summary`, `has_body` and, when the row has them, `bot`, `session`, `thread`, `task`, `turn` and `span`; and `next`, the cursor of the next page, absent on the last. A listing leaves bodies out. The cursor that continues after a row, going by `written`, is its `written` and its `id` joined by `|`. A domain event is a row whose kind is `event.` and its type. |
| `spans` | `filter` with `select` of `spans` or `open_spans` | `spans`, each with `span`, `kind`, `origin`, `summary`, `started`, `open`, `start_id` and, when it has them, `bot`, `session`, `thread`, `task`, `turn`, `ended`, `duration_ms` and `end_id`; and `next`. |
| `row` | `show` | `row`, as above, with its `body`, read back from the attachment file when the body was too large for its row, and `body_attachment`, the file's hash. When the file cannot be read, `body_unreadable` says why. |
| `span` | `show` | `span`, as above, with `start_body` and `end_body`, and `start_attachment`, `end_attachment`, `start_body_unreadable` and `end_body_unreadable` as a row has them. |
| `sql` | `sql` | `columns`, the column names, `rows`, each an array of values in column order, and `truncated`, true when the statement had more rows than `limit`. |

Times in an answer are RFC 3339 in UTC, to the microsecond, as `2026-06-01T10:00:01.123456Z`. Every statement runs in a read-only transaction with a statement timeout of 10 seconds, and a `sql` statement returns at most 1000 rows. A statement that is not a `select`, `with`, `values` or `table` query, or that tries to write or to change its role, fails with `not_read_only` and nothing runs. One that runs past its timeout fails with `timed_out`. A filter or statement that does not parse fails with `invalid_query`, and the message says where. When the database cannot give a connection's role a login, the request fails with `log_unavailable`. So does an agent's request that finds eight questions from agents already waiting; asking again a moment later can succeed.

An operator may send both requests. An observer may send neither. An agent may send `query_activity`, and the server answers as the role of the session the agent runs in; it fails with `forbidden` when the server cannot tell which session that is. An agent cannot send `prune_activity`. The `pruned` response says how many steps `prune_activity` deleted.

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
| `server` | `describe_server` | The server, its provider instances, the defaults a new thread takes, and `default_bot`, the name of the bot a client attaches to when the person names none. `default_bot` is the server's `[bots] default` and absent when that is empty. The server may have no bot of that name. The defaults and `default_bot` change when the server's configuration is loaded again. |
| `outcome` | `thread_command`, `project_command` | `result` is `accepted`, with `events`, the number of events recorded, and `through`, the highest committed sequence after them (absent for an empty log). Or `result` is `rejected`, with the `rejection`. The server keeps a rejection, so a retry under the same id gets it again. |
| `item_output` | `item_output` | `result`, the item's output. Absent when the thread or item is unknown, or the item has no result yet. |
| `memory` | `curate_memory` | `answer`, what the memory server answered. See below. |
| `activity` | `query_activity` | `answer`, what the activity log holds for the query. See [Reading the activity log](#reading-the-activity-log). |
| `pruned` | `prune_activity` | `steps`, how many steps were deleted. |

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
| `malformed` | A frame that is not valid JSON or does not fit its type. A time or a cursor that is none does not fit. |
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
| `invalid_query` | An activity filter or statement is not valid. The message says which and where. |
| `not_read_only` | The SQL tried to write or to change its role. Nothing ran. |
| `timed_out` | The query ran past its statement timeout and was cancelled. |
| `log_unavailable` | The activity log cannot be read as the connection's role now: the database does not let botd make the role's login, or eight questions from agents are already waiting. |

### snapshot

```json
{"type":"snapshot","subscription":1,"sequence":42,"body":{"kind":"shell", …}}
```

A subscription's state at `sequence`, which is absent for an empty log. Every event frame that follows on the subscription comes after it. `body.kind` is `shell` or `thread`.

A thread snapshot holds the thread's latest turns, their items and requests. A turn in a bot's standing thread that the memory server primed carries `priming`, with the memory server's `decision_id` and the `refs` it offered, which is what the server reports back when it records the turn. Every turn that is not over is in it. The first turn's `ordinal` says how many earlier turns it leaves out. It carries no output: every command result's `output` is empty and every tool result's is null. Fetch output with `item_output`.

### The shell

A `shell` snapshot's body holds what a front end needs to draw its pickers and queues. Every field is a list, in the order given, and every item has an `id` or another key that a change replaces it by.

| Field | Holds |
| --- | --- |
| `projects` | Each project that is not removed: `id`, `title`, `root`, `created_at`. |
| `threads` | Each thread, archived ones included: `id`, `project`, `title`, `provider`, `model`, `permission_mode`, `tools`, `origin`, `status`, `archived`, `turns`, `queued_turns`, `open_decisions`, `created_at`, `last_activity_at`, and `bot`. |
| `decisions` | Each open provider approval or question, oldest first. |
| `bots` | Each configured bot: `id`, `name`, `description` (what its file says it is for, empty when it says nothing), and `standing_thread`, the id of its one current standing thread, absent until the server has made it. |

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
