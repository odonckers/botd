---
title: Wire frames
description: Look up Wire requests and replies, match command IDs, follow subscription events and handle errors on a client or daemon.
---

Use the [Wire schema](./index.md) to encode each frame. Match `type` first, then `body.method` for requests or `body.kind` for responses. Fields marked optional are left out when absent. In examples with several messages, each line is a separate payload. [Frame each payload](./framing.md#frames) before sending it.

## Client to server

### hello

The client's first frame. See [Wire framing](./framing.md#hello).

### request

```json
{"type":"request","id":7,"body":{"method":"unsubscribe","subscription":1}}
```

The client picks `id`, and must not reuse it on a connection while that request is open. The server answers with a `response` or an `error` under the same `id`, in any order relative to other requests. `body.method` names the request:

| Method | Fields | What it does |
| --- | --- | --- |
| `subscribe` | `subscription`, `target`, `after` (optional) | Starts a subscription. The client picks the subscription id, so frames for it can arrive before the response. Without `after`, or when the server cannot resume from it, a snapshot follows. Otherwise only the events after `after` follow. |
| `list_contacts` | none | Lists only public bots for an authenticated reader. |
| `resolve_contact` | `address` | Looks up one exact address. See [bot contacts](./contacts.md). |
| `subscribe_management` | `subscription` | Starts the [operator inventory](./contacts.md#administrative-inventory). |
| `configure` | `change` | Applies a single [settings change](#changing-settings). |
| `read_bot_settings` | `bot` | Opens a [conditional form](./bot-editor.md#conditional-form-v1) for a managed bot UUID. |
| `preview_bot_model` | `bot`, `expected_revision`, `choice` | [Checks the effect](./bot-editor.md#previewing-a-model-change) on the standing thread. |
| `save_bot_settings` | `bot`, `expected_revision`, `edits` | Submits a conditional edit. A save attempt consumes the revision. |
| `unsubscribe` | `subscription` | Ends a subscription. No frame for it follows the response. |
| `inspect_turn` | `thread` | Read the current observation of a plain session. See [Turn observations](#turn-observations). |
| `describe_server` | `project` (optional) | Asks what the server is and what it offers. With `project`, the defaults it answers are the ones a new thread in that project takes. See [Defaults by project](#defaults-by-project). |
| `thread_command` | `thread`, `command_id`, `command` | Sends a command to a thread. |
| `project_command` | `project`, `command_id`, `command` | Sends a command to a project. |
| `bot_command` | `bot`, `command_id`, `command` | Sends a command to a bot. See [Tasks](#tasks). |
| `submit_task` | `command_id`, `prompt`, `bot` (optional), `project` (optional), `title` (optional), `after` (optional) | Hands a bot work, which the bot files as a task. See [Tasks](#tasks). |
| `read_task` | `task` | Reads one task in full. See [Tasks](#tasks). |
| `capture` | `command_id`, `text`, `bot` (optional), `project` (optional) | Hands a bot a loose thought, which the bot files. See [Captures](#captures). |
| `item_output` | `thread`, `item` | Fetches the output of a command or tool item, which a thread snapshot leaves out. |
| `curate_memory` | `bot`, `mind`, `call` | Passes a curation call to the memory server as the bot's agent. See [Curating memory](#curating-memory). |
| `query_activity` | `query` | Reads the activity log as the connection's role: filtered rows or spans, one row in full, or read-only SQL. See [Reading the activity log](#reading-the-activity-log). |
| `agent_command` | `tool`, `arguments` | An agent runs one of the commands of `botd` as the bot it runs for. See [Commands of a bot's agent](#commands-of-a-bots-agent). |
| `prune_activity` | `before` | Deletes the steps recorded before an instant, which is a duration ago, a date or an RFC 3339 instant, and the body files no step or event names any more. Never events. A local operator only. See [Reading the activity log](#reading-the-activity-log). |
| `report_presence` | `presence`, `viewing` (optional) | Tells the server whether this front end is in use. See [Wire notifications](./notifications.md#presence). |
| `register_notifier` | `events` (optional) | Registers the connection to receive notifications when no front end is in use. See [Wire notifications](./notifications.md#notifier-registration). |
| `unregister_notifier` | | Ends the registration. |
| `run_proposal` | `reviewed`, `model` | Local operator approves one [reviewed text run](./tcp.md#reviewed-text-runs) for the exact submitted proposal. |
| `release_proposal` | `reviewed` | Local operator approves delivery of the exact completed answer. |
| `read_proposal_answer` | `command`, `bot` | Only the original guest device may fetch a released answer. |
| `grant_proposal` | `command`, `device`, `person`, `bot` | Reserve one [proposal](./tcp.md#single-use-task-proposals). Local operator only. |
| `read_proposal`, `revoke_proposal` | `command` | Inspect or permanently close a slot. Local operator only. |
| `propose_task` | `command`, `bot`, `prompt` | Submit untrusted text as the authorized guest. Never starts work. |
| `create_guest_code` | `person`, `bots`, `expires_at`, optional `label` | Local operator only. Creates a [directory guest invitation](./tcp.md#directory-guests). |
| `create_pairing_code` | `role` (optional), `label` (optional) | Makes a one-time code a device pairs with over TCP. An operator only. See [Wire over TCP](./tcp.md#create_pairing_code). |
| `list_devices` | | Lists the paired devices. An operator or an observer. See [Wire over TCP](./tcp.md#list_devices). |
| `revoke_device` | `device` | Forgets a device and closes its connections. An operator only. See [Wire over TCP](./tcp.md#revoke_device). |

A command id the server has already seen returns the first outcome and changes nothing. A client whose command has an unknown outcome sends it again under the same id.

A request never names its author. The server writes the [origin](#origins) of everything it commits from what it knows of the connection, and ignores an `origin`, `author`, `via` or `on_behalf_of` field a client sends, in a frame or in a command, as it ignores any field it does not know.

A subscription's `target` is one of:

- `{"kind":"shell"}`: the [shell visible to this connection](./contacts.md#administrative-inventory). The full management inventory includes projects, threads, bots, tasks and decisions. The general paired view omits bot-owned records. It carries summary changes only, never transcripts.
- `{"kind":"thread","thread":"…"}`: one thread's latest turns with their items and requests, then every event of the thread.

Local operator requests for [peer task review](#local-peer-task-review), [dispatch](#dispatch-a-child-handoff-from-an-active-local-task), [link revocation](#live-peer-revocation) and [worker results](#presenting-work-and-receiving-a-reviewed-summary) have separate authorization rules. The [peer protocol](../peer.md) defines what travels between daemons.

### Curating memory

```json
{"type":"request","id":8,"body":{"method":"curate_memory","bot":"scout","mind":"bot","call":{"call":"pin","id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"}}}
```

The server passes the call to the [memory server](../memory.md) it is configured with, as the agent named `bot`, and answers with what the memory server said. `bot` is 1 to 64 lowercase letters, digits and `-`, and never `person`. `mind` is `bot` for the bot's own mind or `person` for the person's, and defaults to `bot`.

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

### Changing settings

```json
{"type":"request","id":9,"body":{"method":"configure","change":{"change":"set","file":"bot","name":"writer","key":"description","value":"Drafts posts."}}}
```

`change` is one of: `{"change":"set","file":…,"key":…,"value":…}`, `{"change":"unset","file":…,"key":…}` or `{"change":"soul","bot":…,"text":…}`. `file` is `{"file":"settings"}` for `config.toml`, `{"file":"bot","name":…}` for a bot's file or `{"file":"preset","name":…}` for a preset. `value` is read as the key's type, as `botd config set` reads it. A `key` is at most 200 characters, a `value` 8,000 and a soul 16,000. The answer is `configured` with an `outcome` of `{"result":"changed","diff":…}`, `{"result":"unchanged"}` or `{"result":"waiting","decision":…}`: the change waits for the person's yes in the [decision queue](#decisions-agents-raise) and the file is not written. A change that is not valid, such as an unknown key, a value of the wrong type or a file that is not there, fails with `invalid_config` and the message says why, naming the file and line when it can.

An operator may send it, and the server makes the change as asked. An agent and an observer may not: an agent changes settings with the [`configure` command](#commands-of-a-bots-agent). Every change writes a `config.changed` step, with the file, the key and the diff in its body, and the [origin](#origins) is the person's for an operator and the bot's, `via` `tool`, for an agent's.

### Turn observations

An operator or observer can ask for a plain session already visible in the shell. Agents cannot. The server neither starts a session nor probes a provider. Absent, inaccessible, idle and unobserved sessions all give `{"status":"unavailable"}`. An older server can return `unknown_method`. Treat either as unavailable.

An observed result looks like this.

```json
{"status":"observed","turn":"0190a000-0000-7000-8000-000000000001","observation":{"offered":{"Ok":["read"]},"enforcement":{"Err":"unobserved"},"provider":{"Ok":["tool_call"]}}}
```

Each field contains `Ok` with a set or `Err` with `unsupported`, `unobserved` or `handshake_failed`. Offered kinds are built-ins in the actual catalog (`read`, `edit`, `shell`, `web`). Enforcement records pairs such as `["edit","asked"]`, with `allowed` and `refused` for decisions. Provider features are `tool_call`, `streaming` and `usage` witnessed directly. Absence proves no restriction. A decision about one call grants no rights over another. Never include names, arguments or diagnostics.

Use only for the returned thread and turn. Discard on mismatch, cancellation, turn end, session loss or disconnect. The server keeps no history. Keep recorded settings and advertised profile capabilities separate.

### Defaults by project

```json
{"type":"request","id":8,"body":{"method":"describe_server","project":{"kind":"path","path":"/home/me/work/shop"}}}
```

A new thread takes its profile, model, model options and permission mode from the server's configuration, and a configuration can set the first three for one project: a `[[folders]]` entry of `config.toml` holds the projects under its folder, and a project's own `.botd.toml` sets keys for itself. `describe_server` answers the global `defaults` unless it names a project. `project` has the shape of `submit_task`'s: `{"kind":"name","name":"…"}`, the title of a project the server knows (the oldest such project when several share it), or `{"kind":"path","path":"…"}`, an absolute path to a directory on the server's machine.

With `project`, the `defaults` in the response are the ones a new thread in that project takes. The server layers `config.toml`, the `[[folders]]` entries that hold the project's root from the widest to the narrowest, and the project's `.botd.toml`, project-scoped keys only. A `.botd.toml` the server rejects is ignored, as it is when a thread starts. Environment variables and the flags the server was started with apply over all of them. The server reads the files for each request, so a change to one shows in the next answer. Nothing else in the response changes, and a path that no project has yet opens no project. The answer is `project_not_found` when `project` names a project the server does not know or a path that is not a directory on the server's machine, When the configuration does not load, the server answers the global defaults it last loaded, as it keeps its last valid configuration for everything else. Only an operator may name a project, since the answer says which directories exist on the server's machine. An observer or an agent gets `forbidden`, and may still ask without one.

A client that starts a thread in a project asks with `project` and takes `defaults` from the answer. A server that does not know the field ignores it and answers its global defaults, so a client can send it to any server.

### Tasks

```json
{"type":"request","id":13,"body":{"method":"submit_task","command_id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f","bot":"chief","project":{"kind":"path","path":"/home/me/botd"},"prompt":"Add a --json flag to botd bots."}}
{"type":"request","id":14,"body":{"method":"read_task","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01"}}
{"type":"request","id":15,"body":{"method":"bot_command","bot":"0193a1c0-0d44-5b2e-9f10-4a5b6c7d8e9f","command_id":"01938a6e-8d3c-7a4e-8f52-3b6c7d8e9f01","command":{"command":"cancel_task","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01"}}}
```

A task is a described chunk of work that one bot owns. [Architecture](../../concepts.md#tasks-and-threads) says what the bot does with it. The server keeps a task on its bot's own stream, so a task's events are the bot's events.

`submit_task` hands work to a bot. The server returns `task_submitted` with the task and bot IDs. It derives the task ID from `command_id`. Retrying with the same command ID returns the same task and files it once.

| Field | Server behavior |
| --- | --- |
| `bot` | Select the named bot or the configured default if omitted. Outside local administration, `describe_server` omits a private default. |
| `project` | For `{"kind":"name","name":"shop"}`, select the oldest project with that title. For `{"kind":"path","path":"/home/me/shop"}`, use the absolute directory on the server. Open a project there if none exists. Without a project, workers run in the bot's home. |
| `prompt` | Accept up to 20,000 characters of work in the person's words. Return `malformed` for a longer prompt. |
| `title` | Default to the first line of the prompt cut at 120 characters. Return `malformed` for a supplied title over 120 characters. |
| `after` | List dependencies on tasks of the same bot. Each entry has `task` and a `kind` of `start_after` or `finish_after`. Omit when empty. See [task order](../agent-tools.md#task-order). |

A submitted task starts `queued`. Tasks from filed captures and subtasks start `working` because the bot has already taken them. Read the phase in the shell to learn whether the bot picked up a submission.

`read_task` returns a `task` response with these fields inside `task`.

- `summary` is the shell summary. `brief` is the original prompt.
- `journal` lists entries oldest first. Each has `at` and `line`. Notes add `"kind":"note"`. An absent kind means a status line.
- `outcome` is absent while open. A closed task has `{"result":"done","summary":"…"}`, `{"result":"failed","reason":"…"}` or `{"result":"cancelled"}`.
- `subtasks` lists direct subtask IDs. `before` lists open tasks that depend on this one and is absent when none do.

`bot_command` sends a command to a bot, answered with an `outcome` as `thread_command` is. There are two commands. `order_task` links `task` to come after the task `after`, with a `kind` of `start_after` (the default) or `finish_after`. With `"remove":true` it drops the link instead. Linking twice changes only the kind, and removing a link that is not there records nothing. It is rejected with `order_loop` when the link would make a task wait on itself, through links, subtasks or parents, with `too_many_links` when the task already comes after 16 others, and with `task_not_open` when either task is finished, or `after` failed or was cancelled. `cancel_task` names the `task` to cancel. It cancels the task and every open subtask under it, and the bot's open worker threads for them stop their turns. Cancelling a task that is already cancelled is accepted and records nothing, so a retry under a new id converges. Cancelling one that is done or failed is rejected with `task_not_open`, which names the task's phase. The other rejection is `no_such_task`.

An operator may send all three. An observer may send `read_task` only. An agent may send none of them. The requests fail with `no_such_bot` when `bot` names no bot the server has, `no_default_bot` when `bot` is absent and the server has no default bot, `project_not_found` when `project` names no project or a path that is not a directory, and `no_such_task` when `read_task` names no task. A `submit_task` whose prompt is empty fails with `malformed`, one whose `command_id` an earlier command on another stream used, or an earlier `submit_task` used for another prompt, title or project, fails with `command_id_taken`, and one for a bot that has no standing thread yet fails with `unavailable`, and can be sent again. A `bot_command` for a bot id the server does not know fails with `no_such_bot`.

### Captures

```json
{"type":"request","id":16,"body":{"method":"capture","command_id":"01938a6e-9e4d-7b5f-a063-4c7d8e9f0a12","text":"the export button does nothing on Safari","bot":"chief","project":{"kind":"name","name":"botd"}}}
```

A capture is a thought handed to a bot without saying where it belongs. The bot reads it and files it as a note in the journal of an open task, as a subtask of one, or as a task of its own, and the capture records where it went. [`botd capture`](../../commands.md#botd-capture) says what the person sees.

`capture` hands the bot the thought. `bot` and `project` mean what they do in `submit_task`. `text` is the thought, in the person's words, of at most 20,000 characters. A text that is empty or over the limit fails with `malformed`. The answer is `capture_stored`, with the `capture` id and the `bot` id. The capture id is derived from `command_id`, so a client that sends the request again under the same id gets the same capture, and the server stores one. The capture is in its bot's set of unfiled captures from the commit that stores it, and the response says nothing about whether the bot has read it. A capture that names a `project` keeps it, and the task the bot files it as runs there.

An operator may send it. An observer and an agent may not. It fails with the codes `submit_task` fails with: `no_such_bot`, `no_default_bot` and `project_not_found`, and with `unavailable` for a bot that has no standing thread yet, which can be sent again, and `command_id_taken` for a `command_id` that an earlier command on another stream used, or an earlier `capture` used for another text or project.

### Commands of a bot's agent

```json
{"type":"request","id":18,"body":{"method":"agent_command","tool":"start_session","arguments":{"project":"/home/user/code/shop","title":"Fix the checkout test","prompt":"Find why checkout_total fails on Safari and fix it."}}}
{"type":"request","id":19,"body":{"method":"agent_command","tool":"list_sessions","arguments":{}}}
{"type":"request","id":21,"body":{"method":"agent_command","tool":"message_session","arguments":{"session":"4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b","text":"Also check the Firefox build."}}}
{"type":"request","id":20,"body":{"method":"agent_command","tool":"configure","arguments":{"change":"set","file":"settings","key":"schedule.missed","value":"false"}}}
```

An agent runs a command of `botd` as the bot it runs for. `tool` names one of the [tools that `botd` reaches](../agent-tools.md#tools-through-botd): `configure`, `start_session`, `list_sessions`, `read_session`, `message_session` or `stop_session`. `arguments` is the object the tool takes, as the agent tool endpoint would take it, and the tool is the same one: the server answers it as the bot's own thread, through the same code the endpoint calls, so a command has the same rules, refusals and held steps whichever way an agent reaches it. A tool that is on the endpoint is not a command: naming one fails with `malformed`.

The answer is `command_result` with the tool's `result`, the object the tool answers with: for `configure` the `outcome` of the change (`changed`, `unchanged` or `waiting`), for `start_session` `{"result":"started","thread":…}` or `{"result":"waiting","decision":…}`, for `list_sessions` `{"sessions":[…]}`, for `read_session` `{"result":"read","session":{…},"messages":[…],"omitted":n}`, for `message_session` `{"result":"queued"}` and for `stop_session` `{"result":"stopped"}` or `{"result":"nothing_to_stop"}`. The three that reach a session answer `{"result":"waiting","decision":…}` when `ask_before` holds them, as `start_session` does. A call the person must say yes to first answers `waiting` with the `decision`, and the step is done when the person approves, with access checked again.

Only an agent that the server can tie to a bot's own thread may send it, as for any agent: a worker may not, and neither may an operator or an observer, who change settings with `configure` and open a session with a thread command. Every refusal is an `error` whose `message` is the sentence the tool would give an agent, and whose `code` is one of: `forbidden` (the bot's access, or the kind of thread, does not allow it, naming the key that would), `malformed` (a value or text over its limit, an empty prompt, a project that is not an absolute folder path, or arguments that do not fit the tool), `project_not_found` (a `start_session` for a folder that does not exist), `invalid_config` (a `configure` change that is not valid, as for the `configure` request) and `unavailable` (botd could not do it now: send it again).

The server refuses a direct `configure` request from an agent. Use the `configure` tool through `agent_command`.

### Decisions agents raise

```json
{"type":"request","id":17,"body":{"method":"thread_command","thread":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01","command_id":"01938a6e-aa1e-7c60-b174-5d8e9f0a1b23","command":{"type":"answer_decision","decision":"0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01","answer":{"kind":"choose","option":"ship it"}}}}
```

An agent raises a decision with the [`raise_decision` tool](../agent-tools.md#raise_decision). The decision is an event on the stream of the thread that raised it, and stays open across restarts until it is answered or withdrawn. Its answer reaches the thread as a message in its inbox, whether or not the turn that raised it is still running. A decision has a `question`, `options` (strings, possibly none) and, when it belongs to a task, the `task`. Its `kind` is `{"kind":"question"}` for one an agent raised. A step an agent's bot gates with `ask_before` is an approval, of the kind `{"kind":"approval","gate":{…}}`. The `gate` holds the `tool` that is held (`start_worker`, `start_session`, `read_session`, `message_session`, `stop_session`, `message_bot`, `hand_off_task`, `escalate`, `create_bot` or `configure`, or `unknown` for a tool this botd does not know, which a newer botd wrote and which is only shown), its `arguments` as the agent sent them, and the `hops` of the step, left out when it is 0. An approval's `question` says what the step would do, in the words and with the text the agent gave, whole, which can run to the length of a message, and its `options` are `approve` and `deny`, so a client that does not read `gate` still shows two options that answer it correctly. Any answer but the option `approve` is a `deny`, and a text answer says why. Only `approve` lets the step happen, and an approval queues no message for the thread at once: botd does the step and tells the thread what came of it. A question that an agent raised itself, with the options `approve` and `deny`, is still a question and no approval: answering it does nothing but tell the agent. A decision that botd raised itself to say something needs the person to act has the kind `{"kind":"attention","cause":"…"}`, and cannot be answered, except an attention item of the cause `hop_limit`, which offers the option `ok` and goes when it is answered. Its `cause` is `memory_unreachable`, `capture_unfiled`, which names the `capture` that the bot went idle without filing, or `hop_limit`, which names the `bot` whose chain of bot-to-bot steps passed `max_hops` and was stopped. `memory_unreachable` says that the memory server could not be reached for a turn of a bot, or refused the bot's credentials, so the turn ran without its memory. It is raised when the server fails, and not when the server is only slow, since a slow server's answer is missed and the turn goes on. There is at most one open for a thread, and it leaves the queue when the server next answers that thread. Such an item leaves the queue when the cause is gone.

The person answers a decision with `thread_command` on `thread`, the thread that raised it, as the shell's `agent_decisions` entry says, exactly as for a harness request. The command is `answer_decision`, with the `decision` and an `answer`. `answer` is `{"kind":"choose","option":"…"}`, which must be one of the decision's options, or `{"kind":"text","text":"…"}`, of at most 20,000 characters, which a decision with options takes too. The answer is an `outcome`. Sending the same answer again holds, and the answer is recorded in the same commit as the message that carries it to the thread.

The server rejects an answer, and keeps the rejection: `no_such_decision` when the thread has no such decision, `decision_not_open` when it was answered another way or withdrawn (the rejection says which), `decision_not_answerable` for an attention item that has no option, `option_not_offered` for a choice that is not one of the options, and `empty_message` or `too_long` for the text. An operator may send it. An observer and an agent may not, so an agent cannot answer a decision, its own or another's.

### Reading the activity log

Only the local operator may query the full log or prune it. Paired connections cannot query or prune the log. Agents on the local socket retain their scoped queries.

```json
{"type":"request","id":9,"body":{"method":"query_activity","query":{"by":"filter","kind":["tool.*"],"since":"2h","grep":"cargo","limit":50}}}
{"type":"request","id":10,"body":{"method":"query_activity","query":{"by":"show","id":"3f2a9c01"}}}
{"type":"request","id":11,"body":{"method":"query_activity","query":{"by":"sql","statement":"select kind, count(*) from activity group by 1"}}}
{"type":"request","id":12,"body":{"method":"prune_activity","before":"2026-01-01"}}
```

The server answers as the connection's role. A local operator reads everything. An agent reads only the rows of its own session, or of its own bot and the bots it oversees. The [activity log](../../commands.md#botd-log) describes the rows and what the commands print. `query.by` names the form:

| `by` | Fields | What it asks |
| --- | --- | --- |
| `filter` | `bot`, `session`, `thread`, `task`, `from`, `kind`, `since`, `until`, `grep`, `order`, `order_by`, `limit`, `after`, `select`, all optional | The rows, or the spans `select` names, that match every field given. |
| `show` | `id` | One row in full, or one span when `id` is a span id. |
| `sql` | `statement`, `limit` (optional) | One read-only SQL statement. |

The fields of `filter`:

| Field | Meaning |
| --- | --- |
| `bot`, `session`, `thread`, `task` | The row has this id. `task` matches nothing until tasks exist. |
| `from` | The row's [origin](#origins) names this address as its `author`. A row written before origins has no author and never matches. A text that is not an address makes the frame `malformed`. |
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
| `rows` | `filter` | `rows`, each with `id`, `at`, `written`, `kind`, `phase`, `origin`, `summary`, `has_body` and, when the row has them, `bot`, `session`, `thread`, `task`, `turn` and `span`, and `next`, the cursor of the next page, absent on the last. A listing leaves bodies out. The cursor that continues after a row, going by `written`, is its `written` and its `id` joined by `|`. A domain event is a row whose kind is `event.` and its type. |
| `spans` | `filter` with `select` of `spans` or `open_spans` | `spans`, each with `span`, `kind`, `origin`, `summary`, `started`, `open`, `start_id` and, when it has them, `bot`, `session`, `thread`, `task`, `turn`, `ended`, `duration_ms` and `end_id`, and `next`. |
| `row` | `show` | `row`, as above, with its `body`, read back from the attachment file when the body was too large for its row, and `body_attachment`, the file's hash. When the file cannot be read, `body_unreadable` says why. |
| `span` | `show` | `span`, as above, with `start_body` and `end_body`, and `start_attachment`, `end_attachment`, `start_body_unreadable` and `end_body_unreadable` as a row has them. |
| `sql` | `sql` | `columns`, the column names, `rows`, each an array of values in column order, and `truncated`, true when the statement had more rows than `limit`. |

Times in an answer are RFC 3339 in UTC, to the microsecond, as `2026-06-01T10:00:01.123456Z`. Every statement runs in a read-only transaction with a statement timeout of 10 seconds, and a `sql` statement returns at most 1000 rows. A statement that is not a `select`, `with`, `values` or `table` query, or that tries to write or to change its role, fails with `not_read_only` and nothing runs. One that runs past its timeout fails with `timed_out`. A filter or statement that does not parse fails with `invalid_query`, and the message says where. When the database cannot give a connection's role a login, the request fails with `log_unavailable`. So does an agent's request that finds eight questions from agents already waiting. Asking again a moment later can succeed.

A local operator may send both requests. An observer may send neither. An agent may send `query_activity`, and the server answers as the role of the session the agent runs in. It fails with `forbidden` when the server cannot tell which session that is. An agent cannot send `prune_activity`. The `pruned` response says how many steps `prune_activity` deleted.

### credit

```json
{"type":"credit","subscription":1,"frames":64}
```

Lets the server send `frames` more ephemeral frames on a subscription. The server drops an ephemeral frame it has no credit for. It never queues one.

### heartbeat

See [Wire framing](./framing.md#heartbeats).

## Server to client

### hello

The server's answer to the client's hello. See [Wire framing](./framing.md#hello).

### response

```json
{"type":"response","id":7,"body":{"kind":"unsubscribed"}}
```

`body.kind` matches the request's method:

| Kind | Answers | Contents |
| --- | --- | --- |
| `configured` | `configure` | `outcome` as defined under [Changing settings](#changing-settings). |
| `bot_settings` | `read_bot_settings` | `settings` holds the authorized projection and revision. |
| `bot_model_impact` | `preview_bot_model` | `bot` and `replace_thread`. |
| `bot_settings_saved` | `save_bot_settings` | Confirms persistence. Check reload separately. |
| `contacts` | `list_contacts`, `resolve_contact` | `entries` holds the ID, name and optional standing thread of each match. |
| `subscribed` | `subscribe`, `subscribe_management` | `resumed`: true when the events after `after` follow, false when a snapshot follows. |
| `unsubscribed` | `unsubscribe` | Nothing. |
| `turn_observation` | `inspect_turn` | The requested `thread` and its `result`, described below. |
| `server` | `describe_server` | The server, its profiles (`profiles`, each with its `profile` name and the `capabilities` of its harness), the defaults a new thread takes (`defaults`, with its `profile`), and `default_bot`, the name of the bot a client attaches to when the person names none. `default_bot` is the server's `[bots] default` and absent when that is empty. The server may have no bot of that name. The defaults and `default_bot` change when the server's configuration is loaded again. With `project` in the request, `defaults` are the project's. |
| `outcome` | `thread_command`, `project_command`, `bot_command` | `result` is `accepted`, with `events`, the number of events recorded, and `through`, the highest committed sequence after them (absent for an empty log). Or `result` is `rejected`, with the `rejection`. The server keeps a rejection, so a retry under the same id gets it again. |
| `task_submitted` | `submit_task` | `task`, the id of the task the bot will file, and `bot`, the id of the bot that took it. |
| `task` | `read_task` | `task`, the task's detail. See [Tasks](#tasks). |
| `capture_stored` | `capture` | `capture`, the id of the capture, and `bot`, the id of the bot that took it. |
| `item_output` | `item_output` | `result`, the item's output. Absent when the thread or item is unknown, or the item has no result yet. |
| `memory` | `curate_memory` | `answer`, what the memory server answered. See below. |
| `activity` | `query_activity` | `answer`, what the activity log holds for the query. See [Reading the activity log](#reading-the-activity-log). |
| `pruned` | `prune_activity` | `steps`, how many steps were deleted. |
| `command_result` | `agent_command` | `result`, what the tool answered. See [Commands of a bot's agent](#commands-of-a-bots-agent). |
| `presence_reported`, `notifier_registered`, `notifier_unregistered` | `report_presence`, `register_notifier`, `unregister_notifier` | Nothing. |
| `proposal_answer` | `read_proposal_answer` | `command`, `bot`, `answer`. Treat the text as untrusted. |
| `proposal` | `run_proposal`, `release_proposal`, `grant_proposal`, `read_proposal`, `revoke_proposal` | `proposal` contains command, device, person, bot, created_at, expires_at, submitted_at, revoked_at, prompt and optional run. A run contains model, started_at, finished_at, answer and released_at. Omit run before the first claim. Other unset values are null. Times are Unix milliseconds. |
| `proposal_received` | `propose_task` | `command` only. Retry with identical bytes if the response is lost. |
| `pairing_code` | `create_guest_code`, `create_pairing_code` | `code`, `fingerprint`, `addresses`, `role`, `expires_at` and `notice`. See [Wire over TCP](./tcp.md#create_pairing_code). |
| `devices` | `list_devices` | `devices`, each paired device. See [Wire over TCP](./tcp.md#list_devices). |
| `device_revoked` | `revoke_device` | `device`, and `closed`, how many of its connections were closed. |

In a `server` response, each profile carries `sessions`, optional: `running`, how many sessions the profile runs now, and `max`, how many it may run at once (`profiles.<profile>.max_sessions`). A server that does not report them leaves it out.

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
| `no_such_bot` | `submit_task` or `bot_command` names a bot the server does not have. The message lists the bots it has. |
| `no_default_bot` | `submit_task` named no bot, and the server has no default bot. |
| `project_not_found` | `submit_task` named a project the server does not know, or a path that is not a directory on the server's machine, or `start_session` named a folder that does not exist. |
| `no_such_task` | `read_task` named a task the server does not have. |
| `invalid_config` | `configure`, as a request or as an agent command, named a file or key that does not exist, a value that does not fit the key, a text over its limit, or a file that changed while the change was made, whoever asked. Nothing was written. |
| `config_conflict` | The form is out of date. Read it again before saving. |
| `invalid_query` | An activity filter or statement is not valid. The message says which and where. |
| `not_read_only` | The SQL tried to write or to change its role. Nothing ran. |
| `timed_out` | The query ran past its statement timeout and was cancelled. |
| `unauthenticated` | On TCP, the hello carried no token, or one that is unknown or revoked. Sent after a fixed delay, without an `id`, and the connection closes. |
| `invalid_code` | On TCP, the pairing proof matched no open code. Sent after a fixed delay, without an `id`, and the connection closes. |
| `not_listening` | `create_guest_code` or `create_pairing_code` on a server with no TCP listener: `[server] listen` is empty. |
| `no_such_device` | `revoke_device` named a device the server does not have. |
| `log_unavailable` | The activity log cannot be read as the connection's role now: the database does not let botd make the role's login, or eight questions from agents are already waiting. |

### snapshot

```json
{"type":"snapshot","subscription":1,"sequence":42,"body":{"kind":"shell","projects":[],"threads":[],"decisions":[]}}
```

A subscription's state at `sequence`, which is absent for an empty log. Every event frame that follows on the subscription comes after it. `body.kind` is `shell` or `thread`.

A thread snapshot holds the thread's latest turns, their items and requests. A turn in a bot's standing thread that the memory server primed carries `priming`, with the memory server's `decision_id` and the `refs` it offered, which is what the server reports back when it records the turn. Every turn that is not over is in it. The first turn's `ordinal` says how many earlier turns it leaves out. It carries no output: every command result's `output` is empty and every tool result's is null. Fetch output with `item_output`.

### The shell

A `shell` snapshot's body holds what a front end needs to draw its pickers and queues. Every field is a list, in the order given, and every item has an `id` or another key that a change replaces it by.

| Field | Holds |
| --- | --- |
| `projects` | Each project that is not removed: `id`, `title`, `root`, `created_at`. |
| `threads` | Each thread, archived ones included: `id`, `project`, `title`, `profile`, `model`, `permission_mode`, `tools`, `origin` (how the thread began, `session` or `ask`, which is not a message [origin](#origins)), `status`, `archived`, `turns`, `queued_turns`, `open_decisions`, `created_at`, `last_activity_at`, `bot`, `task` and `parent`. |
| `tasks` | Each task, finished ones included: `id`, `bot`, `title`, `phase`, `doing`, `parent`, `project`, `open_decisions`, `needs_user`, `threads`, `created_at`, `updated_at`. |
| `decisions` | Each open harness approval or question, oldest first: `request`, `thread`, `project`, `turn`, `details`, `task` (see below) and `raised_at`, the time of the event that opened it. |
| `agent_decisions` | Each open decision an agent raised, and each open attention item botd raised, oldest first: `decision`, `thread`, `project`, `task` (see below), `kind`, `question`, `options` and `raised_at`. See [Decisions agents raise](#decisions-agents-raise). |
| `bots` | In the management shell, each configured bot: `id`, `name`, `description` (what its file says it is for, empty when it says nothing), and `standing_thread`, the id of its one current standing thread, absent until the server has made it. |

`bot` on a thread summary is the id of the bot the thread belongs to, and is absent for a plain session. A bot's standing thread is the thread whose id is its `standing_thread`. A front end that lists sessions skips every thread with a `bot`. The `thread_created` event, and so a thread snapshot, says it with a `role` of `{"type": "standing", "bot": id}`, and leaves `role` out for a session. A front end shows a bot by the `name` of the entry in `bots` that has its id, so a rename changes one entry and no thread summary.

`open_decisions` on a thread summary counts the thread's open harness requests, and its open decisions and attention items too. `decisions` and `agent_decisions` together are the decision queue: everything that waits on the person is in one of them, once, and leaves it when it is answered, withdrawn or expired. A front end that shows one queue lists both, and answers an entry of `decisions` with `thread_command` as `answer_request`, and one of `agent_decisions` as `answer_decision`. A client that has not learned `agent_decisions` shows none of the second kind, and the person answers them with `botd decide`.

The `task` of an entry of `decisions` or `agent_decisions` is the task the entry waits for, and is absent when it belongs to none. The server works it out once, when the entry opens: a decision names its task, a request or decision on a worker thread is the task the worker serves, and a request on a bot's standing thread is the task of the item the turn that asked was reading. An attention item belongs to no task. A front end that lists what a task waits on filters the entries by `task`, and gets the same count the task's `open_decisions` holds.

`task` on a thread summary is the id of the task a worker thread serves, and `parent` is the id of the thread that started it. Both are absent on a session and on a standing thread. A front end draws a task's thread tree from them: the threads whose `task` it is, each under its `parent`. A worker thread has `bot` as well, so a front end that lists sessions skips it. The `thread_created` event says it with a `role` of `{"type": "worker", "bot": id, "task": id, "parent": id}`. The thread stream also carries `inbox_queued` for an item that waits for the thread to read it and `inbox_dropped` for one that was given up, and a `turn_queued` that delivers an item names it in `carries`. An item in a thread snapshot's `inbox` that was given up has `dropped` set to true, and one that was not has no `dropped`. An item's `source` is `{"type":"task","task":id}`, `{"type":"capture","capture":id}` for a thought the person handed over, `{"type":"answer","decision":id}` for the person's answer to a decision, `{"type":"worker_result","task":id,"thread":id}`, `{"type":"message","from":id}`, `{"type":"task_order","task":id}` for a task that a task it waits on freed or let down, or `{"type":"restart"}`. The thread stream carries `decision_raised`, `decision_answered` and `decision_withdrawn` for the decisions the thread raised, and a thread snapshot lists them in `decisions`, each with its `state`, which is `open`, `answered` with the `answer`, or `withdrawn`. The `decision_answered` event is followed in the same batch by the `inbox_queued` that carries the answer to the thread. A client that meets a role it does not know reads it as `unknown`, a thread with no bot and no task that it does not list among sessions.

A task summary is derived from the bot's and the task's threads' events, and is never written by a command. `phase` is `queued`, `working`, `done`, `failed` or `cancelled`. `doing` is the latest status line the bot reported while the task is open, and is absent before the first and once the task is finished. `parent` is the id of the task this one is a subtask of. `project` is the id of the project the task's worker threads run in, absent when the task has none. `open_decisions` is the number of entries of `decisions` and `agent_decisions` whose `task` is this task, and is zero once the task is done, failed or cancelled. `needs_user` is true when it is more than zero. `after` holds the task's links, as `submit_task` takes them, and `waiting_on` the links still holding it back: those whose task is not done, together with the start links of the task's parents. Both are absent when empty, and `waiting_on` is absent once the task has ended. `threads` holds the ids of the threads whose `task` it is, in the order they were created. `updated_at` is the time of the task's latest event or of the latest event of one of its threads. The additive `journal_len` field counts entries in the task journal. Older senders omit it and readers default it to zero. An identical status repeated in the same millisecond still grows this count and produces a change. A worker's events move the timestamp without a `task_upserted` of their own: the shell sends the task again when the task's own record changes, or when any other field of the summary does.

The shell's changes are `project_upserted`, `project_removed`, `thread_upserted`, `decision_opened`, `decision_closed`, `agent_decision_opened` (`decision`, the whole entry, which joins the end of `agent_decisions`), `agent_decision_closed` (`decision`, an id), `bot_upserted` (`bot`, the whole entry, which replaces any with its id), `bot_removed` (`bot`, an id), `task_upserted` (`task`, the whole entry, which replaces any with its id) and `task_removed` (`task`, an id). Handle `task_removed` for archived tasks even if the server never emits it. A bot is removed from the shell when its file is gone and its threads stay in `threads`. A change of a kind a client does not know folds as nothing.

### Origins

Every event and every step of the activity log carries an origin, which says who wrote it, how it came in, and whom it acts for. The server fills it in, from what it knows of the connection or the call, and never from a field the sender gave.

```json
{"author":"owen@home-mac","via":{"type":"device","device":"local"},"on_behalf_of":[]}
{"author":"chief@home-mac","via":{"type":"tool"},"on_behalf_of":["owen@home-mac"]}
```

| Field | Meaning |
| --- | --- |
| `author` | The address of whoever wrote it, as `name@daemon`. A name is 1 to 64 lowercase letters, digits and `-`, and so is a daemon's name. A person's address names the daemon's owner, and a bot's names the bot. The address `botd@<daemon>` stands for the daemon itself, and for the agent of a session that has no bot. `botd` is never a bot's name, and nor is the name of the person who runs the daemon, so no bot has the address of the daemon or of the person. |
| `via` | How it came in, an object whose `type` is one of: `device`, typed in a front end, with `device` naming where (`local` for a front end on the server's own socket, or the name of a [paired device](./tcp.md#roles)). `tool`, the call of a bot's agent to the [agent tool endpoint](../agent-tools.md). `harness`, what a thread's agent wrote or did in its own turn. `daemon`, the server itself acted, as it does when it starts a turn or settles one. A reader skips a `type` it does not know. |
| `on_behalf_of` | The people and bots the author acts for, the first one a person, in the order the work passed through them. Empty for a person typing and for the daemon's own housekeeping. A bot that answers what a person typed acts for that person. A bot that answers another bot's message acts for the chain that message acted for, and for that bot. An address is in the list once: a bot that answers a message that came through it closes the loop, and the list goes back to where that bot stood. The list holds at most 16 addresses, keeping the first and the latest. |

A fact the server carries from one stream to another, such as a message one bot sent to another or a task it handed over, keeps the origin of the fact it carries: the receiving bot's event names the sending bot as its author, not the daemon. A fact the server adds on its own, such as the start of a turn, has the daemon as its author and acts for the chain of the fact that led to it.

Three rules keep the chain true:

- The author is never in its own `on_behalf_of`, and the daemon is never in anyone's. A bot's tool call acts for the chain of the turn it is made in, and a hand-off from the person to `alice` to `bob` reads `owen`, then `owen, alice`, whatever `bob` does with it after.
- A turn works for the chain of the message or inbox item it answers, fixed when the turn starts. A request that arrives while the turn runs, from another bot or from the person, waits for the next turn and does not change whom this one works for. Everything the daemon and the agent write in the turn, a worker's turns included, acts for that chain. A refused request starts no turn and so changes no chain.
- Work that waits keeps its chain. An effect the server owes, such as starting a turn or carrying a message to another bot, is stored with the origin it will act by, so a restart does not change it. A step the person approves acts for the chain the bot had when it asked, not the chain of whatever it was doing at the time of the approval. An event written before origins existed has no origin, and what follows from it acts for the person who runs the daemon.

`on_behalf_of` says who the work acts for, by address, and is what a reader filters and reads. The count and the loop checks of bot-to-bot work go by the hand-off chain a task carries, which names bots by id, and not by `on_behalf_of`: a task never goes to a bot it has already come through, whatever the addresses say. The two can differ, since a person's message in the middle of a chain starts the count again but not the loop check of a task.

A row written before origins existed has no author. Its step has `{"via":"daemon"}`, `{"via":"user"}` or `{"via":"harness"}`, and its event has `{}`.

### event

```json
{"type":"event","subscription":1,"sequence":43,"previous":42,"body":{"kind":"shell","changes":[{"kind":"task_removed","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a01"}]}}
```

One change on a subscription. `sequence` is the log sequence of the event that caused it. `previous` is the sequence of the previous event on this subscription, of its snapshot, or the `after` it resumed from. It is absent when that snapshot was of an empty log. A client whose last applied sequence differs from `previous` has missed an event, and subscribes again.

A thread event's body is the event as the log recorded it: its `version` in the thread's stream from 1, the `command` that caused it, `recorded_at`, the `event`, its `origin`, and `output_elided` when its output was left out because the frame would have been too large. `origin` is absent on an event written before origins. A shell change and a snapshot carry no origins: a front end that shows who wrote something reads the thread's events.

### delta

```json
{"type":"delta","subscription":1,"delta":{"thread":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01","turn":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a02","item":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a03","channel":"assistant_text","text":"Hello"}}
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

### notification

```json
{"type":"notification","notification":{"event":"decision","at":1780308001123,"title":"scout needs your answer"}}
```

Something waits on the person, or another event they asked to hear about happened. Ephemeral: never stored or sequenced. See [Wire notifications](./notifications.md).

### heartbeat

See [Wire framing](./framing.md#heartbeats).

### Local peer task review

Only a local operator can request these methods. Paired connections, observers and harness agents are forbidden. A local socket bridge has the same trust as its local process. This identifies a local account and does not establish independent human presence. Neither method initiates a handoff or executes work.

* `review_peer_task` takes the full `task` ID. For a staged, live, queued handoff, return `peer_task_review` with `task`, a single-use `review` UUID, `from` (the ordered addresses beginning with the sender's person), `recipient`, optional remote `parent`, `title` and `brief`. Display all content as untrusted text. Keep it out of shell snapshots and notifications.
* `decide_peer_task` takes `task`, `review` and a required boolean `approve`. Use only the same connection after inspecting this exact request. Replace the challenge on another review and invalidate it after one decision attempt, expiry, access change or disconnect. Recheck live authority and durable task state. Return `peer_task_decision` with `task` and `approved` only once the local decision is recorded. Never retry a decision automatically. A lost answer requires reconciliation.

These decisions record operator intent only. No tool, model, memory, result disclosure or execution permission is conveyed.

A decision storage failure returns `internal` with no work content. Its outcome is unknown. Check the local journal before taking any further action. A refusal before recording returns `forbidden`.

### Reconciling a peer decision

Use `read_peer_decision` with a full task UUID on a new or existing local operator connection. It reads the authenticated operator's own final journal entry. The `peer_decision_status` response contains only `task`, `review`, `approved` and `at` (Unix milliseconds). Compare the review UUID with the one shown before deciding to identify the exact answer. A different UUID identifies a different review of this task. No caller can supply the operator address. A missing or inaccessible record returns the same generic refusal as unavailable review. If the journal cannot be read reliably, report an unknown outcome. Absence or an error never establishes denial or permits a retry.

This read neither creates nor spends a challenge. It works after restart without a live link and reveals no task content or current access. It does not permit dispatch. As with review, refuse all paired TCP, observer and agent connections.

### Dispatch a child handoff from an active local task

On a local operator connection only, `review_peer_send` takes two full UUIDs, `parent` (an open, directly submitted local task) and `command` (a stable caller-chosen identifier for one handoff). No request supplies a path, owner, bot chain, destination or work text. The server resolves these from its live directory, task attribution and owner-controlled sender profile. It returns `peer_send_review` with `parent`, `command`, a fresh `review` UUID and a locally formatted `summary`. Treat the summary as untrusted text. A matching local confirmation may instead return `peer_sent` with `parent`, `command` and the receiving `task` UUID. That response means queued only. Only a fresh review request may read a cached receipt. If another connection confirms the command first, refuse the outstanding send challenge.

After explicit operator confirmation, `send_peer_task` supplies the same `parent`, `command` and `review`. Each connection holds at most one pending dispatch review. A new review replaces the prior challenge, even if the new request is refused. An attempt consumes the challenge even on mismatch. It expires after 60 seconds and cannot cross a reconnect. Refuse changed identity, scope, policy or work. Recheck the parent after authentication and before releasing the work. Return `peer_sent` only after the receipt is durable. A failure after dispatch begins leaves the outcome unconfirmed. Never automatically resend. Reconcile by reviewing the original pair again while the parent remains eligible. A closed parent does not authorize disclosure of cached receipts.

### Live peer revocation

Only the local Unix operator may request `revoke_peer_link`. Its fields are receiver_name, receiver_issuer, receiver_key, sender_name, sender_issuer, sender_key, enrollment and revision. Names and UUIDs are strings. Each key is a 32-element byte array containing the SHA-256 fingerprint. Revision is a positive integer. Both bindings and the enrollment version must match the attached receiver. Success returns `peer_link_revoked` with enrollment and revision. Refuse missing, stale or unauthorized targets generically. A lost response or internal error leaves the result uncertain. There is no automatic retry.

### Scoped Unix memory curation

When botd uses a scoped memory socket, only its local operator can curate through `curate_memory`, including reads. Use a current bot name and the bot mind. An unavailable or unbound identity returns a generic forbidden refusal before the store call. A successful record may show a stable UUID-based agent in its mind field. See [stable bot identities](../memory.md#stable-bot-identities-on-a-scoped-socket).

### Directory guest invitation

The local operator may request `create_guest_code` with `person` (canonical lowercase UUID string), `bots` (array of bot UUIDs), `expires_at` (exclusive access deadline, Unix milliseconds) and optional `label`. Return the usual pairing code with role `guest`. The shorter normal one-time code lifetime also applies. Reject guest in `create_pairing_code`. The device member address uses `guest-` followed by the person UUID at the issuing daemon. This address is administrative metadata only. See [directory guests](./tcp.md#directory-guests).

### Refresh a confirmed peer handoff for review

On one local owner connection, `review_peer_restage` supplies the original `parent`, `command` and confirmed receiver `task`. Return a `peer_send_review` challenge describing the exact saved content and confirmed task. The challenge belongs only to this operation. After explicit review, `restage_peer_task` takes those same three IDs plus the single-use `review` ID. Never substitute a send for a review refresh or accept a challenge across operations. Both operations share the one pending challenge per connection and the 60-second deadline.

A `peer_restage_attempted` response echoes `parent`, `command` and `task` after a local write. It says nothing about remote state. When either endpoint lacks support, leave the receipt unchanged and check with the receiving owner. Never fall back to a new submission.

### Presenting work and receiving a reviewed summary

On a single local operator connection, `review_peer_worker` takes the UUIDs `parent`, `command` and confirmed receiver `task` plus `action` (`present` or `receive`). Require an open original parent, the authenticated owner, a confirmed unspent return path, the pinned receiver and current grants. The server returns `peer_worker_review` with the same four fields, a fresh `review` UUID and a nonblank `summary` of the exact work, actors, pins and destination. Treat all text as untrusted. This local step never dials a peer.

After explicit owner confirmation, send `confirm_peer_worker` with the same four fields and `review`. Share the same single pending challenge with sends and review refreshes. Require the same connection, action, unmodified profile and work within 60 seconds. A confirmation attempt consumes the challenge. Reject paired connections, agents and observers. Never substitute a cached receipt, another operation or a new submission.

- For `present`, return `peer_worker_presented` with `parent`, `command` and `task` after the dedicated write. This says nothing about receiver approval or execution.
- For `receive`, return `peer_worker_result` with `parent`, `command`, `task`, the distinct start and release UUIDs `start` and `release`, and `text`. Display this untrusted text once as inert data. Apply the peer summary limits. Do not store it, interpret it as a command or forward it to a model.

Use the [peer exchange](../peer.md#presenting-an-existing-assignment-for-a-worker) and reviewed result procedures. No error, disconnect or missing response permits automatic retry. After an uncertain result the durable reservation may already be spent.
