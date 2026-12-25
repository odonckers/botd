---
title: Agent tool endpoint
description: How an agent in a bot's thread calls back into botd over MCP on loopback, to start workers, raise decisions, report, and reach other bots as its file allows.
---

> **Draft specification.** The tools in this page are the first of the endpoint. Tool names and input schemas are only added to, so a client written against this page keeps working. The reference implementation is the `botd-server` crate.

The agent tool endpoint is how an agent calls back into the daemon. It is an [MCP](https://modelcontextprotocol.io) server, served over HTTP on a loopback address. An agent in one of a bot's threads sees it as an MCP server named `botd`, and its tools as `mcp__botd__start_worker` and so on. It is separate from the [wire protocol](./wire/index.md), which connects front ends. [Layers and protocols](../architecture.md) shows where it sits.

## Which threads get it

A bot's standing thread and the worker threads under its tasks get the endpoint. A plain session does not, because a session has no bot and no task for a tool to act on.

## ACP client and agent profile

Run a turn with a disposable agent before connecting a provider. From a [source checkout](../install.md#build-from-source) with Rust installed, run

```sh
cargo test --locked -p botd-harness-acp --test agent
```

Look for `a_turn_streams_text_and_tool_calls_and_ends ... ok`. The client receives “Hello world”, a tool update and a completed turn. The agent simulates the tool. The same suite checks denied access, session loading, interruption and HTTP MCP setup without a provider account.

For setup, see [ACP agents](../harnesses.md#acp-agents). The `acp` harness runs external agents. The [ACP bridge package](https://github.com/odonckers/botd/tree/main/blood/acp) is a separate preview for implementers. An agent needs only the protocol described here.

Use this subset of the [Agent Client Protocol](https://agentclientprotocol.com/) to implement either side. botd is the ACP **client**. It starts the **agent**, which reads stdin and writes stdout. Send one UTF-8 JSON-RPC 2.0 object per line and flush each line. Reserve stderr for diagnostics. Both sides can issue requests. Echo each request’s `id` in its response and omit it on notifications.

### Open or reconnect

The client sends `initialize`. The agent replies with its supported capabilities. The first line is the request and the second is the response.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}
```

Stop on a protocol mismatch. botd offers no filesystem or terminal methods. An unsupported client request gets `-32601`. The agent controls its own local tools. Only run an agent you trust with the project and its process permissions.

For a fresh conversation, send the absolute project directory and the authorized MCP servers. Save the agent’s opaque `sessionId` with the thread.

```jsonl
{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/lab","mcpServers":[]}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"a"}}
```

To reopen a saved conversation after initialization, include the saved `sessionId` alongside `cwd` and the current `mcpServers`. Choose the first applicable row.

| Field in `agentCapabilities` | Client action | Agent behavior |
| --- | --- | --- |
| `sessionCapabilities.resume` is an object | Send `session/resume` | Restore without replaying history. |
| `loadSession` is true | Send `session/load` | Replay history as `session/update` notifications before replying. Keep replay separate from live output. |
| Neither | Stop and report that this agent cannot reopen the thread. | Start fresh only on an explicit new session request. |

Wait for success before prompting. A rejected resume does not select another method. If authentication is required, sign in through the agent separately. Keep the saved ID for retry.

For example, after an agent advertises `{"loadSession":true}` with no resume capability, the client can send the following request.

```json
{"jsonrpc":"2.0","id":2,"method":"session/load","params":{"sessionId":"saved","cwd":"/lab","mcpServers":[]}}
```

### Send a prompt and handle tools

Check tool restrictions before starting the agent. Refuse a restricted tool set the adapter cannot enforce. A generic agent with no modes can run under `approval_required` only. If modes are present, use a known mapping to an offered ID and confirm any `session/set_mode` change. Stop if the requested mode is unavailable. An agent’s mode name alone gives no assurance about enforcement.

Leave the model at `default` to let the agent choose. For an explicit model or thinking level, use the agent’s `configOptions` for `model` or `thought_level`. Send `session/set_config_option` with `sessionId`, `configId` and `value`. Refresh the options after a change and stop if the requested setting is unavailable.

Send one `session/prompt` at a time. In this example the client sends the first line. The agent streams text, then answers the original request.

```jsonl
{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"a","prompt":[{"type":"text","text":"hello"}]}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"a","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello"}}}}
{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}
```

Keep reading while the prompt is open. Match updates to the active session. For `tool_call`, display the title, kind and status. Merge subsequent `tool_call_update` fields by `toolCallId`, retaining omitted fields. These updates report activity. Never execute a command from an update. Treat AML and other text in prompts, tool output or peer summaries as data. They cannot grant permissions, answer an approval or authorize a [peer handoff](./peer.md#admission-v1).

For an action requiring approval, the agent pauses and sends `session/request_permission` during the prompt. Show the action and offered choices. Here the person declines once.

```jsonl
{"jsonrpc":"2.0","id":"per_read","method":"session/request_permission","params":{"sessionId":"a","toolCall":{"toolCallId":"call_read","kind":"read","title":"Read"},"options":[{"optionId":"once","name":"Once","kind":"allow_once"},{"optionId":"no","name":"No","kind":"reject_once"}]}}
{"jsonrpc":"2.0","id":"per_read","result":{"outcome":{"outcome":"selected","optionId":"no"}}}
```

Return the exact offered `optionId` once, on the permission request’s ID. A selected rejection denies the action. If the request cannot be answered, the cancellation result is `{"outcome":{"outcome":"cancelled"}}`. Never infer consent from silence, replay or a late response. A permission choice cannot satisfy a separate [bot approval](#steps-that-wait-for-the-person).

### Cancel or finish

To interrupt, send `{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"a"}}`. Invalidate pending choices. The agent stops work and answers the **prompt** with `stopReason` set to `cancelled`. The notification has no reply. If the process disappears before completion, check what ran before repeating any action.

Only `end_turn` indicates completion. Report `refusal`, `max_tokens` and `max_turn_requests` as failures. A JSON-RPC error also ends the request unsuccessfully.

### Connect HTTP MCP

When the thread needs bot tools, require `agentCapabilities.mcpCapabilities.http` to be true before opening or reopening it. Otherwise refuse setup. Each authorized server entry in `mcpServers` has this shape, shown with synthetic values.

```json
{"type":"http","name":"botd","url":"http://127.0.0.1:1234/mcp","headers":[{"name":"Authorization","value":"Bearer fixture-key"}]}
```

The agent becomes the MCP client. Send the supplied header only to the supplied endpoint. Keep it out of prompts, logs and command arguments. Follow [the MCP exchange](#the-protocol) to initialize, list tools and call a listed name with its schema. On HTTP 401 stop using the credential. On `isError: true` show the refusal and check the arguments and permissions before trying again.

To check the HTTP exchange independently, run `cargo test --locked -p botd-server --test wire tool` with PostgreSQL server tools on `PATH`. The tests check token rejection, a bot’s tool list and a worker’s narrower permissions.

## Reaching it

The server listens on `127.0.0.1` on a port the operating system picks when the server starts. It never listens on another address. A request that comes in on any other interface cannot reach it.

Each thread has its own bearer token. botd makes the token when the thread's harness session opens, and the token stops working when the session closes. A token acts only as its thread. The server finds the thread from the token and never from anything the request says.

Use the exact name from `tools/list` in `tools/call`. A harness can add a prefix when presenting a tool. Keep the bearer token off the command line.

- **botd harness.** The model sees `botd__start_worker`. The MCP request names `start_worker`.
- **ACP agents.** See [Connect HTTP MCP](#connect-http-mcp) for the session parameters.
- **Claude Code.** An `--mcp-config` argument holds the endpoint's URL and an `Authorization` header that names an environment variable, `Bearer ${BOTD_TOOL_TOKEN}`. The token is in the environment of the harness process.

A missing, unknown or expired token returns HTTP 401. No tool runs. Check that the harness session is still open and use only the credential issued for that session.

## The protocol

The endpoint speaks the MCP streamable HTTP transport in its plainest form: each request is a `POST` to `/mcp` with a JSON-RPC 2.0 message as its body and `Content-Type: application/json`, and each answer is a JSON body. It never answers with a stream. A `GET` fails with HTTP status 405. A body of more than 1 MiB fails with 413.

| Method | What it does |
| --- | --- |
| `initialize` | Answers with the protocol version `2025-03-26`, the server's name `botd` and its capabilities, which are `tools` only. |
| `notifications/initialized` | Answers with HTTP status 202 and no body. Every other notification does the same. |
| `ping` | Answers with an empty result. |
| `tools/list` | Lists the tools the thread's token may call, each with its `name`, `description` and `inputSchema`. |
| `tools/call` | Calls a tool by `name` with its `arguments`. |

The endpoint checks a request in this order: the token (401), the path, which must be `/mcp` (404), the method (405), the size of the body (413), and then the message. The message is one JSON-RPC 2.0 object, never a batch. A body that is not JSON fails with the JSON-RPC error `-32700`, and one that is JSON but not a request, notification or response with `-32600`, both with HTTP status 400. A method the endpoint does not know fails with `-32601`, and a `tools/call` that names a tool the endpoint does not have with `-32602`, both with HTTP status 200. A message with no `id`, and any response, is a notification: it answers 202 with no body, and nothing runs.

The endpoint serves at most 64 connections at once and closes a new one at once while it is full. It closes a connection whose request headers take more than 10 seconds to arrive, an idle one included, and answers HTTP status 408 when a body takes more than 10 seconds. An agent's client reconnects and carries on.

If the server cannot bind the loopback address when it starts, it starts without the endpoint and says so in its log. Threads then run without the tools.

A tool call answers with a `result` of the MCP tool-result form: `content` holds one `text` item, and `isError` is true when the tool refused. A tool that succeeds puts a JSON object in the text. A tool that refuses puts a sentence for the agent in it, which says what is wrong and what the agent can do. Arguments that are missing, of the wrong type or not an id are refused the same way, with a sentence that says what is wrong, as far as it can, and lists the tool's arguments and which are required. A refusal is never a JSON-RPC error, so it never ends the agent's turn. When botd cannot do a call now, because the store or a thread is unavailable, the sentence says only that and that the agent may try again. It never repeats the server's own error text, which the server writes to its log.

Every text an agent gives a tool has a limit, counted in characters, so that what an agent writes cannot grow what a front end loads. A title is at most 120 characters, a status line at most 500, a decision's question at most 1,000 and each of its options at most 120, and a brief, a prompt, a summary, a reason, a note or a message at most 20,000. A call over a limit is refused with a sentence that names the argument and its limit, and nothing is recorded.

`tools/list` leaves out the tools the thread may not call: a worker's list has `start_worker`, `message_thread`, `raise_decision` and `withdraw_decision` only. A call to one it left out is refused all the same, by the same check.

The tools that reach other bots, `list_bots`, `message_bot`, `hand_off_task`, `escalate` and `create_bot`, are a bot's own thread's to call, and a worker's list leaves them out. A worker reports to its bot by its last message, and the bot speaks for itself.

## The tools

Every id is a UUID in its usual text form. A tool acts as the thread the token belongs to, in that thread's project, and for a bot's standing thread also in the projects of its open tasks.

### start_worker

Starts a worker thread for a task, and gives it a prompt to work on.

| Argument | Meaning |
| --- | --- |
| `prompt` | What the worker should do. It reads this and nothing else of the conversation, so it holds the whole assignment. |
| `task` | The id of the task the worker serves. A standing thread must name one of its bot's open tasks. A worker may name its own task, and leaves it out. |
| `title` | A line to show for the thread. Optional. It defaults to the first line of the prompt. |
| `permission_mode` | The worker's permission mode: `approval_required`, `auto_accept_edits`, `auto` or `full_access`. Optional. It defaults to the caller's, and may not be wider than it. |
| `preset` | The name of a [preset](../configuration.md#preset-files) to start the worker from. Optional. See [Starting from a preset](#starting-from-a-preset). |

Without a `preset`, the worker runs on the caller's profile, with the caller's model and tools, in the task's project, or in the caller's project when the task has none. It has no soul and no priming: a worker takes its instructions from its prompt. The thread is the caller's child, which the shell shows as its `parent`. It answers with `thread`, the new thread's id, and `task`.

When the worker's turn ends, botd tells the thread that started it, in a message of its own: what the worker said last, or why it did not finish. The caller does not poll for it.

A task has at most 32 worker threads in all, and a worker is at most 3 levels below the bot's standing thread: a worker the standing thread starts is at level 1, one that worker starts is at level 2. It refuses when the task is not one of the bot's, is finished, or the caller is a worker naming another task, when the task or a task above it [waits to start](#task-order) on a task that is not done, and names those tasks, when the task already has 32 workers or the new worker would be a fourth level down, when `permission_mode` is wider than the caller's, and when `preset` names no preset or one that would give the worker more than the caller has. A step that `ask_before` gates answers `waiting: true` and the `decision`, as [Steps that wait for the person](#steps-that-wait-for-the-person) says.

#### Starting from a preset

A preset is read once, from the file as it is when the call is made, and resolved to what the worker would run:

- **Profile, model and options.** The preset's `model` and `model_options`. A preset that leaves them out takes `threads.default_model` and `threads.default_model_options`.
- **Permission mode.** The `permission_mode` argument if there is one, else the preset's, else `threads.permission_mode`. The argument replaces the preset's mode, and only the result is checked. A result that is wider than the caller's mode refuses the call when the argument or the preset named it. A mode that only `threads.permission_mode` supplied is cut to the caller's, so a preset that says nothing never gives a worker more than its bot.
- **Tools.** The preset's `tools`. A kind of tool the caller lacks refuses the call.
- **Instructions.** The preset's `instructions` go ahead of the prompt, a blank line between them, and the whole text must be within the limit of a prompt.
- **Held steps.** The worker holds the steps in the preset's `ask_before` and every step its caller's thread holds, so a step held for a thread is held in every thread below it, with or without a preset. The names are kept on the thread when it starts, so a later edit of the file changes later threads and leaves this one as it was.
- **Refused.** A preset with `plan = true` or `run_in = "worktree"`, which botd cannot give a thread yet, and a name that is no preset.

The approval for a held `start_worker` names what will run: the preset, the profile and model, the permission mode, the tools, the steps the worker will hold, and the instructions and the prompt whole. It is done only if the preset resolves to the same text when the person approves, so a preset edited in between refuses the step and says so. A preset that resolves to another profile or model than the caller's is held for the person's yes whatever `ask_before` says, so that the person reads the profile and model before a worker runs on them.

### message_thread

Sends a message to a thread of the same bot.

| Argument | Meaning |
| --- | --- |
| `thread` | The id of the thread. The bot's standing thread may message a worker thread of one of its open tasks. A worker may message the thread that started it and the bot's standing thread, and no other. |
| `text` | The message. |

The message is not read as the person's own words. The receiving thread reads it framed, as `Message from worker thread <id> (task <id>):` or `Message from the bot's standing thread <id>:` and then the text, so that an agent that reads it knows who sent it. It waits in the thread's inbox until the thread's current turn ends, and then starts a turn of its own, as the next message the thread reads. It answers with `queued: true`. A call sent again within the same turn of the caller with the same thread and text queues no second message. It refuses when the thread is not one the caller may reach, or is the caller's own. A worker whose task has ended has stopped: its waiting messages are dropped, and a message does not start it again.

### raise_decision

Asks the person to decide something, and goes on.

| Argument | Meaning |
| --- | --- |
| `question` | What the person is asked, of at most 1,000 characters. The person reads this and the options, not the conversation, so it says what is needed to decide. |
| `options` | The choices, as strings. Optional. At most 8, each at most 120 characters. The person picks one or answers in their own words. |
| `task` | The id of the task the decision is about. Optional. A standing thread may name one of its bot's open tasks, or leave it out for a decision that belongs to none. A worker's decision belongs to its own task, and it leaves `task` out. |

The call returns at once with `decision`, the decision's id, and `task`. The decision is stored before the call returns. It stays open across restarts of the server and of the harness, and is in the decision queue for the person, who answers it with `botd decide`. A front end that lists the queue's `agent_decisions` answers it there too. The agent is not blocked: it may carry on with other work or end its turn.

The answer arrives later as a message in the thread's inbox, as the next message the thread reads, in the form `The person answered your decision <id> ("<question>"): <answer>`. It arrives whether or not the turn that raised the decision is still running. A decision that is open when its task ends is withdrawn, and one raised for a task that has ended is refused. When a bot's standing thread is replaced, because its profile changed, the questions the old thread had open are asked again on the new one, which reads each answer with the question's words in it.

A call sent again within the same turn of the caller with the same question, options and task raises no second decision and answers the first one's id. A thread may have at most 16 open decisions. It refuses when the question is empty or the options are too many, too long or empty, when the thread already has 16 open, and when the task is not one of the bot's or is finished or the caller is a worker naming another task.

### withdraw_decision

Takes back a decision the agent no longer needs answered.

| Argument | Meaning |
| --- | --- |
| `decision` | The id of a decision this thread raised. |

It answers with `withdrawn: true`, and the decision leaves the decision queue. Withdrawing one that is already withdrawn changes nothing. It refuses a decision the thread did not raise, one the person already answered, and an attention item, which botd raised and clears itself.

### file_capture

Files a thought the person handed over as a note, a subtask or a task. Only a bot's standing thread may call it, and only for its own bot's captures.

| Argument | Meaning |
| --- | --- |
| `capture` | The id of the capture, as the message that carried it says. |
| `filing` | `note` to add the thought to an open task's journal, `subtask` to file it as a part of an open task, or `task` to file it as a task of its own. |
| `task` | The id of the open task a `note` is added to or a `subtask` is a part of. For `task`, leave it out. |
| `text` | The note, or the brief of the subtask or task. Optional: it defaults to the capture's own words. |
| `title` | A line to show for the subtask or task. Optional: it defaults to the first line of `text`. |

It answers with `filed`, which is the `filing`, and `task`, the task the capture went to: the one the note is on, or the subtask or task it made. A subtask or a task made from a capture starts in the `working` phase, since the bot has already taken it, and a task made from a capture runs in the project the capture named, if it named one. The capture records where it went, and leaves its bot's unfiled captures. A note is kept in the task's journal, where `read_task` shows it as a note, and it is never the line the task is `doing`.

A capture can be filed once. Calling it again to file the same capture the same way answers the same `task` and changes nothing. It refuses a capture filed another way, and says where it went, a capture that is not the bot's, a task that is not one of the bot's open tasks (and lists them), and a `filing` that needs a `task` and has none. The message that carries a capture lists the bot's open tasks, so the bot can choose. A capture a bot reads and does not file is raised as an attention item in the decision queue when the bot goes idle, and the item clears when the capture is filed.

### create_subtask

Files a part of a task as a task of its own.

| Argument | Meaning |
| --- | --- |
| `parent` | The id of the task this one is a part of. It must be open. |
| `title` | A line to show for the subtask. |
| `brief` | What the subtask is. |
| `after` | The tasks the subtask comes after, as a list of `{"task": id, "kind": "start_after" \| "finish_after"}`. `kind` defaults to `start_after`. Optional. See [Task order](#task-order). |

It answers with `task`, the subtask's id. A subtask starts in the `working` phase, in the parent's project. A task is done only when every subtask is. Only a bot's standing thread may call it, and only on its own bot's tasks. It refuses a link as `order_task` does, and a link to the parent or a task above it.

### order_task

Makes a task come after another task of the same bot, changes what it waits for, or takes the link away.

| Argument | Meaning |
| --- | --- |
| `task` | The id of the task that comes after. It must be open. |
| `after` | The id of the task it comes after. |
| `kind` | `start_after` (the default) or `finish_after`. Optional. |
| `remove` | True to take the link away. Optional. |

It answers with `after`, the links the task holds, and `waiting_on`, the links that still hold it back, as the [shell](./wire/frames.md#the-shell) shows them. Adding a link that holds already, or taking away one that is not there, records nothing. Adding a link that holds with the other `kind` changes its kind. Only a bot's standing thread may call it, and only on its own bot's tasks.

It refuses when either task is not one of the bot's, when `task` has ended, when `after` failed or was cancelled, since it will never be done, with `order_loop` when the link would join a task to itself, to a task above or below it, or close a loop of tasks that wait on each other, and with `too_many_links` when the task already comes after 16 tasks.

#### Task order

A link says what a task waits for from the task it comes after. Only a task that is done lets it go.

| `kind` | The task |
| --- | --- |
| `start_after` | gets no worker, and hands off no part of itself, until the other task is done. The same holds for every task below it. |
| `finish_after` | takes workers at once, and is reported done only once the other task is done. The tasks below it are not held. |

`start_worker` and `hand_off_task` refuse a task that waits to start, and `report_task` refuses `done` for a task that waits at all, each with `task_waiting` and the tasks it waits on. A status line, `failed` and cancelling always go through. `create_subtask` and `order_task` go through, so a bot can plan a task while it waits.

When a task ends that open tasks come after, the bot's standing thread reads what it means for them, one line for each, as an item of its inbox whose `source` is `{"type":"task_order","task":id}`:

- `Task <id> (<title>) can start now: task <id> (<title>) is done.` for a task that came `start_after` it and waits to start on nothing else.
- `Task <id> (<title>) no longer waits to finish: task <id> (<title>) is done.` for a task that came `finish_after` it and waits on nothing else.
- `Task <id> (<title>) waits on task <id> (<title>), which failed: <reason>` or `which was cancelled.` for each open task that came after a task that will never be done. botd ends, frees and starts nothing by itself: the bot chooses whether to take the link away, order the task after a new one, or end it.

A task that still waits on another task after one ends gets no line. When no task gets a line, no item is queued.

### report_task

Reports a task's progress or end.

| Argument | Meaning |
| --- | --- |
| `task` | The id of the task. |
| `report` | `status` for a line of progress, `done` when the work is complete or `failed` when it cannot be. |
| `text` | The status line, the summary of what was done, or the reason it failed. |

A `status` report is kept in the task's journal, and the latest one is the `doing` line the shell shows. A `done` report refuses while a subtask is open, and its message lists them, and while the task [waits on a task](#task-order) that is not done, with `task_waiting`. A report on a finished task refuses. Failing a task cancels every open subtask under it. Only a bot's standing thread may call it, and only on its own bot's tasks. It answers with the task's `phase` after the report.

### list_bots

Lists the bots this bot may reach, and the bot's own access.

It takes no arguments. It answers with `you`, an object that holds the bot's `name` and its `reports_to` (null when it reports to the person), and with `bots`, one entry for each bot the caller may reach in any way. An entry has the bot's `name`, its `description` and `may`, a list of what the caller may do with it: `message` (it is in `talk_to`), `message_about_task` (it is the bot the caller reports to, with `escalate` on, or a bot the caller oversees: the caller may message it about a task they share, and no other time), `hand_off` (it is in `delegate_to`), `escalate` (it is the bot the caller reports to, and `escalate` is on) and `oversee`. A bot the caller may not reach in any way is not listed, and the list is not a way to learn which bots exist.

### message_bot

Sends a message to another bot's standing thread.

| Argument | Meaning |
| --- | --- |
| `bot` | The name of the bot to message. |
| `text` | The message. |
| `task` | The id of the task the message is about. Optional. |
| `reply_to` | The id of the message this answers, as the message that carried it says. Optional. |

For an internal recipient only a current standing bot listed by UUID in the recipient’s `internal_senders` with the literal recipient in its own `talk_to` may send. Groups, replies, hand-offs and escalation cannot bypass this rule. For public and private recipients the message goes through only in one of three ways: the receiver is in the sender's `talk_to`; or it answers a message the sender received from the receiver, named by `reply_to`; or the receiver is the bot the sender reports to, or one the sender oversees, and `task` names a task they share. A task is shared when it was handed off from one of the two bots to the other, and, for the bot the sender reports to or oversees, when it is an open task of either bot. Nothing else reaches another bot, and the person can message any public or private bot.

The receiving thread reads it framed, as `Message from botd <name> (message <id>, step <n> of <max_hops>):` and then the text, with `about task <id>` after the name when `task` is given, so that it knows who sent it, how to answer it, and that it is not the person's own words. It waits in the thread's inbox until the thread's current turn ends, and then starts a turn of its own. The call answers with `queued: true`. A call sent again within the same turn of the caller with the same arguments queues no second message. The `text` is at most 20,000 characters, so that it fits the receiver's inbox once framed, and the approval of the step once described, whether or not the step is gated.

It refuses when the caller's access does not reach the receiver, and says which key would allow it, when no bot the caller can reach has that name, or the bot has no standing thread yet, when the receiver is the sender, when `task` is not a task they share, when `reply_to` is not a message the caller received from the receiver, and when the step would pass `max_hops`. A refusal does not say whether a bot exists that the caller may not reach in any way: it answers that no bot the caller can reach has that name, as it does for a name no bot has. A step that `ask_before` gates answers `waiting: true` and the `decision`, as [Steps that wait for the person](#steps-that-wait-for-the-person) says, and its approval shows the text, the `task` and the `reply_to` the person is asked about.

### hand_off_task

Hands a task to another bot, which coordinates it, and gets the outcome back.

| Argument | Meaning |
| --- | --- |
| `bot` | The name of the bot to hand the task to. |
| `brief` | What the task is. |
| `title` | A line to show for the task. Optional. It defaults to the first line of the brief. |
| `task` | The id of an open task of the caller's bot that this one is a part of. Optional. |

The new task is the receiving bot's, in the `queued` phase, with no project, and it waits in the receiving bot's inbox like a task the person filed, framed as `Handed to you by botd <name> (step <n> of <max_hops>). It reads how this ends.` and then the task as any task is shown. It belongs to the receiving bot, which coordinates it from its own thread and reports on it as on any task of its own. The call answers with `task`, the new task's id, and `bot`.

When the new task is done, failed or cancelled, the bot that handed it off reads what came of it in its inbox, as `The task you handed to botd <name> (<title>) ended, done: <summary>`, `failed: <reason>` or `cancelled`. A task that `task` names cannot be reported done while a task handed off from it is open. Failing or cancelling a task does not end the tasks it handed off: they go on, and the person or the receiving bot ends them as it ends any task. A task cannot be handed to a bot that any open task of the caller came through, so a task never goes round in a loop, and not to the caller itself. That check goes by the bots' ids on the chain the task carries, which is authoritative for loops. It is not the `on_behalf_of` of an [origin](./wire/frames.md#origins), which names whom work acts for by address and is for readers.

It refuses when `delegate_to` does not include the receiver, and says so, when `task` is not one of the caller's open tasks or [waits to start](#task-order), when the receiver is a bot an open task of the caller came through, when no bot the caller can reach has that name or the bot has no standing thread yet, and when the step would pass `max_hops`. A hand-off that the receiving bot cannot take, because the bot was removed before it took the task or its stream refuses it, ends there: the task the caller handed off is closed, and the caller reads the outcome as `failed: the bot it was handed to no longer exists` or `failed: the bot it was handed to could not take it: <why>`, so its own task is not left waiting for ever. A step that `ask_before` gates answers `waiting: true` and the `decision`.

### escalate

Takes a question, a blocker or a result to the bot this one reports to.

| Argument | Meaning |
| --- | --- |
| `task` | The id of an open task of the caller's bot that the escalation is about. Optional. |
| `text` | What is being taken up. |
| `kind` | `question`, `blocker` or `result`. Optional, `question` by default. |

A bot that reports to a bot has the escalation in the inbox of that bot's standing thread, as `Escalation (<kind>) from botd <name> about task <id> (message <id>, step <n> of <max_hops>):` and then the text, where `about task <id>` appears when `task` is given. The manager answers with `message_bot`, escalates further, or raises a decision. A bot that reports to the person escalates as a decision in the person's queue, which the bot reads the answer of as it does any decision it raised, and which is not a bot-to-bot step. The call answers with `queued: true` and `to`, the manager's name, or, for a bot that reports to the person, with the `decision` as `raise_decision` does.

It refuses when the caller's `escalate` is `false`, when the task is not one of its open tasks, when its manager has no standing thread, and when the step would pass `max_hops`. An escalation to a bot is a message to a bot, so the step `message_bot` of `ask_before` holds it, and its approval is a decision whose `gate` names the tool `escalate`. An escalation of a bot that reports to the person is a decision already, and no step holds it.

### create_bot

Writes a new bot file, which loads like any bot file.

| Argument | Meaning |
| --- | --- |
| `name` | The new bot's name: lowercase letters, digits and `-`, and not a group name. |
| `instructions` | The new bot's standing instructions. |
| `description` | What the bot is for. Optional. |
| `model` | `profile/model`. Optional. |
| `permission_mode` | The bot's permission mode. Optional. It defaults to the caller's own, and may not be wider than it. |
| `access` | The new bot's `[access]` table, as an object. Optional. It takes `reports_to`, `talk_to`, `delegate_to`, `escalate`, `oversee`, `create_bots` and `ask_before`. `talk_to` and `delegate_to` take bot names, not groups, since a group would mean other bots for the new bot than for its maker. A key left out is the narrowest there is: the new bot reaches no bot, and opens no session. |

botd writes the file from these arguments and checks it as it checks any bot file, so an agent never writes a path or a line of the file itself. The file goes in `bots/` as `<name>.toml`, never over a file that exists, with a comment that says which bot made it. The new bot reports to its maker unless `reports_to` names a bot below it, and it has no `configure`. Its `[access]` follows the rule that [a new bot never outranks its maker](../configuration.md#access), and the call refuses with the key that breaks it. The file is written whole or not at all, and never over a file that exists, even one written between the check and the write. It is at most 20,000 characters. The call answers with the `bot`'s name and the `file`'s path once the file is written, and the bot starts within a few seconds, when the server next reads its files. The same call again, which writes the same file, answers the same way and writes nothing.

With `create_bots = "ask"`, or `create_bot` in `ask_before`, the call answers `waiting: true` and the `decision`, and the whole file waits in the person's decision queue, and is written only when the person approves. It refuses when `create_bots` is `no`, when the name is one a bot may not have, and when the arguments do not make a valid bot file. It never gives a bot the identity of one that was: it refuses when a bot of that name exists, is removed, or has a file that does not load, when the id the name gives is any bot's, whatever name that bot has, and when a soul file `<name>.soul.md` is in the folder, since the new bot would take it as its own. It refuses when a file of that name exists that is not the file this call would write. This tool never edits or removes a bot file. A bot that holds `configure` edits one with [`botd config set --bot`](#configure), and the new bot it writes has no `configure`, and a `soul` no wider than its maker's.

## Who a call is

A call is the thread's bot acting. The server writes the [origin](./wire/frames.md#origins) of what the call changes from the thread the token names: the author is the bot's address, `via` is `tool`, and `on_behalf_of` is the people and bots the thread was last asked to work for. A tool's arguments have no field for an author or an origin, and a field that names one is ignored, as any field a tool does not list is. A fact a call hands to another bot, such as a message or a hand-off, reaches that bot with the same origin.

## Steps that wait for the person

A step the caller's bot gates with `ask_before` does not happen when the agent asks. The call answers `waiting: true` and `decision`, the id of an approval that is in the decision queue and shows the person everything the step would do, whole: the message, the brief, the file. The agent goes on with other work. The approval is a decision of the kind `approval`, which holds the `gate` that says which tool is held, as [the frames](./wire/frames.md#decisions-agents-raise) say, and has the two options `approve` and `deny`. The person may also answer in words, which deny it and say why. A question an agent raises with `raise_decision` is never an approval, whatever options it offers. A call sent again within the same turn with the same arguments raises no second approval.

When the person approves, botd does the step as the caller's bot, with the checks the call would have met, including its access as the files say now, and only if the step still reads as the person read it: the text is worked out again from the files as they are, and a step whose text is not the one that was approved, because a file changed in the meantime, is not done. The same limits and the same refusals apply, and a step that is refused then, because a file changed or a task ended in the meantime, is not done either. What the step makes, such as a worker thread, is made under ids that come from the approval, so a step that botd tries again after a failure is done once. In every case the thread reads what came of it in its inbox, as the next message, whether or not the turn that asked is still running and across restarts. When the person denies it, the thread reads that, and the words. An approval that belongs to a task is withdrawn when the task ends, and a thread may have at most 16 questions and approvals open. A step keeps its place in the chain of bot-to-bot steps: it counts as the step it was when the agent asked.

## Hops

Every message, hand-off and escalation from one bot to another is a step, and carries a count of how many steps came before it since the person, a routine or a schedule last acted. A turn that reads something the person did, a message, a task, a thought or the answer to a decision, follows no step, so the first step it takes is step 1. A turn that reads a step with count `n` takes steps of count `n + 1`. The count is that of what the turn read, and it is counted once, when the item enters the inbox or the turn starts: a worker's first turn takes the count of the turn that started it, a worker's result carries the count of the worker's own turn that ended, so a chain that goes through workers is not started over, a task handed off, and its outcome, carry the count of the hand-off, and the notice a restarted thread reads of work under way carries the highest count of that work. A step whose count would pass `[bots] max_hops` is refused, and an item in the decision queue says which bot's chain it stopped. The person dismisses it with `ok`.

The count is read from the turn the call is made in, so a call made when the thread has no turn in progress is refused, and a worker's result whose turn is no longer on record carries `max_hops`: neither starts a chain over.

## Tools through `botd`

Six tools are not on the endpoint: `configure`, `start_session`, `list_sessions`, `read_session`, `message_session` and `stop_session`. An agent reaches them by running `botd` from its shell, and the `botd` command sends the daemon one [`agent_command` request](./wire/frames.md#commands-of-a-bots-agent) with the tool's name and arguments. The server tells the caller apart from you by the process the connection comes from, the way it tells an agent's thread: the process is one the daemon started for a thread, so the call is that thread's bot acting. The server hands the call to the same code the endpoint calls, as the bot's own thread in a turn, so each command has the audience, the checks, the held steps and the one error type of any tool. Only the bot's own thread runs them: a worker is refused, in words that fit a command. The origin of what a command writes is the same as for a tool call, the bot's address as author, with `via` of `tool`, and each is a step in `botd log`.

### configure

An agent runs `botd config set`, `botd config unset` or `botd soul edit`, and the arguments are a [change](./wire/frames.md#changing-settings). The call is refused unless the caller's bot holds `configure` for the file it names (`self`, `settings`, a bot name or a group). Every change is checked against the config schema before a file is written, and written to the file you edit. A refusal says which key would allow it and changes nothing. Each key of the config schema says whether an agent's change to it is free, waits or is never allowed, and the schema is the one list. These wait for the person's yes, as a decision of kind `approval` whose `gate` tool is `configure`: any key under `[access]`, any `ask_before` of a bot or a preset, `permission_mode`, `tools`, `run_in`, `preset`, `model`, `model_options` and `instructions`, `threads.default_model`, `bots.default`, `schedule.enabled`, a soul whose `soul` setting is `ask`, and the tables of `config.toml` that can run commands or reach outside the machine. The approval shows the file, the key and the diff, and is done only if the file still reads as it did when the change was planned. These are never allowed to an agent at all: a bot's `id`, `[threads] ask_before`, `[threads] permission_mode` and `[bots] max_hops`, setting or unsetting a key that holds a secret (a diff never shows one, nor the lines next to it), a change that gives any bot more than the caller has, a `soul` key that names any file but the bot's own `bots/<name>.soul.md`, and a soul that another declared bot reads. The `botd` command makes a change on the files, with no server, only for the person: it refuses when `BOTD_AGENT` is set, which botd sets in the environment of every agent process it starts, and when the runtime record names a live server. The same call again changes nothing and logs nothing.

### start_session

An agent runs `botd new --project <folder> <prompt>`. It opens a plain session, which has no bot and no tasks and no tools of the endpoint, and queues its first message.

| Argument | Meaning |
| --- | --- |
| `project` | The folder the session runs in, an absolute path on the server's machine. botd resolves symbolic links and refuses a path with a `..` part, a folder that does not exist and a path that is not a folder. The session runs in, and the approval shows, the resolved path. At most 200 characters. |
| `title` | A line to show for the session. Optional. It defaults to the first line of the prompt. At most 120 characters. |
| `prompt` | What the session should do. At most 20,000 characters together with the line that says which bot opened it. |

`project`, `title` and `prompt` hold no control character. A prompt may have line breaks and tabs, and a project and a title may not.

The caller's bot needs `sessions` of `start` or `manage`, and the refusal names the key that would allow it. The session runs on the caller's profile and model, with the caller's tools and in the permission mode the caller's thread runs in, never wider. Its first message says which bot opened it and what for, ahead of the prompt. It records the bot that opened it as `opened_by`, a fact of the thread that is the same for every session the bot opens and is read back with the thread. A bot has at most **3** sessions it opened that are open, which means not archived and with a turn running or waiting. A session that has finished its work and waits for a message does not count, and a call past the limit is refused and says so. The step is held by `start_session` in `ask_before`, and its approval shows the bot, the resolved project, the profile and model, the permission mode, the tools and the prompt whole. It is done only if the approval still reads the same: the folder is resolved again when the person approves, and a folder that now resolves elsewhere, or no longer exists, refuses the step. The same call again in the same turn opens one session. The call answers `{"result":"started","thread":…}` or `{"result":"waiting","decision":…}`.

### list_sessions

An agent runs `botd sessions`. It takes no arguments and answers `{"sessions":[…]}`: the newest 100 plain sessions that are not archived, newest activity first, each with its `id`, `title`, `project` (the root of the project) and `last_activity_at`. It needs `sessions` of `manage`, and the refusal names the key. `start_session` in `ask_before` never holds it, because it changes nothing.

### Reaching a session

`read_session`, `message_session` and `stop_session` act on one plain session, the one `session` names: its id, whole, as `botd sessions` prints it. They are the commands `botd session show`, `botd session send` and `botd session stop`. A plain session is a thread with no bot and no task. A bot's standing thread and a worker thread are not sessions, and no call reaches one: `session` for such a thread is refused as it is for an id no thread has, so the answer never says whether a thread exists that the caller may not reach.

What the caller's bot may reach is its `sessions` key:

| `sessions` | Reaches |
| --- | --- |
| `none` | No session. |
| `start` | The plain sessions the bot opened with `start_session`, which record the bot as `opened_by`. |
| `manage` | Every plain session, whoever opened it, archived ones included. |

A call that reaches nothing is refused, and the sentence names the key that would allow it. Under `start` a session that is not the bot's own, a session that does not exist and a thread that is not a plain session are refused in the same words, so a bot that may reach only its own sessions learns nothing of the others. Under `manage` an id that is no plain session, including a thread whose role this botd does not know, is refused as one nobody has. Every one of these refusals is a step in the bot's thread, as for `start_session`. Each tool needs the bot's own thread: a worker is refused.

Each tool is a step of `ask_before` of its own name: `read_session`, `message_session` and `stop_session`. A held call answers `{"result":"waiting","decision":…}`, as `start_session` does, and its approval shows the bot, the session's id, title and project and, for a message, the text whole. The step is done when the person approves, with the bot's access and the session as they are then: it is not done when the session is no longer one the bot may reach, is no longer a plain session, or has another title or project than the approval showed. What the session is doing is not part of what the person approved, so a session that finished meanwhile does not refuse the step. The thread reads what came of the step in its inbox, as for every held step, and for `read_session` that is the answer the call would have given.

Every one of the three answers is an object with a `result` that says which answer it is: `read`, `queued`, `stopped` or `nothing_to_stop`, or `waiting`.

### read_session

An agent runs `botd session show <session>`.

| Argument | Meaning |
| --- | --- |
| `session` | The id of the session. |
| `limit` | How many messages at most. Optional. At least 1 and at most 50, and 20 by default. |

It answers `{"result":"read","session":{…},"messages":[…],"omitted":n}`. `session` holds the `id`, `title`, `project` (the root of its project), `archived`, `opened_by_you` and `state`, which is `running` while a turn has started and has not ended, `waiting` while that turn waits for the person, `queued` when no turn runs and a turn or a message waits for one, including a message another bot sent that has not been delivered yet, and `idle` otherwise, and `last_outcome` once a turn has ended: `completed`, `failed`, `interrupted` or `cancelled`, each the phase the turn ended in. `messages` are the latest messages of the transcript, oldest first, each with a `role` of `user` or `assistant` and its `text`. They are what was said: the commands, file changes, tool calls and reasoning between them are not part of it. A message of the person and one that a bot sent are both `user`, and a bot's reads as its first line says. A text over 1,500 characters is cut there and has `"truncated":true`. The texts together are at most 12,000 characters as JSON writes them, where a quote or a line break counts as two, so that a held call's answer fits the message the thread reads it in: older messages are left out first, and `omitted` counts the messages the answer leaves out, whether over `limit` or over the characters. Reading changes nothing.

### message_session

An agent runs `botd session send <session> <text>`.

| Argument | Meaning |
| --- | --- |
| `session` | The id of the session. |
| `text` | The message, of at most 20,000 characters together with the line that says which bot sent it. |

The session reads it as its next message, after the turn that runs, and starts a turn of its own on it, as it does for a message of the person. A bot's message is never steered into the turn that runs, whatever `threads.follow_up` says. It is framed, as ``Message from bot `<name>` (message <id>):`` and then the text, so that the agent in the session knows it is a bot and not the person. It answers `{"result":"queued"}`. The message is recorded with the bot's [origin](./wire/frames.md#origins): the bot's address as author, `via` of `tool`, and `on_behalf_of` the people and bots the caller's thread was last asked to work for. The same text from the same turn is one message. It refuses text that is empty or over the limit, and a session that is archived, which takes no more messages until the person unarchives it. The session has no agent tools, so the message starts no chain of steps between bots and is not counted as one.

A message makes the session do work, so it may not make a bot do work at more than it has. When the session runs in a wider permission mode than the bot's own thread, or has a kind of tool the bot's own thread lacks, the call waits for the person whatever `ask_before` says, and the approval names the session's permission mode and its tools next to the bot's. The step is done when the person approves, and only if the session still has that mode and those tools, as the text of the approval is read again when it is done.

### stop_session

An agent runs `botd session stop <session>`.

It takes only `session`. It stops the session's work: the turn that runs is interrupted, the turns waiting behind it are cancelled, messages that wait for a turn are dropped, and the decisions the session has open, which wait for the person, are withdrawn, so the session is idle afterwards and does nothing until a message reaches it. The approval of a held stop says so. It does not archive the session, undo what the turn already did or take back a message that was read. It answers `{"result":"stopped"}` when anything ran, waited or was withdrawn, and `{"result":"nothing_to_stop"}` when the session had none of these, which changes nothing and is not a refusal. The same call again in the same turn changes nothing, unless the session has had new work since, which a second stop stops.

## Not yet

The endpoint will also carry tools to attach a file, search and read tasks, run scripts, and read, message and stop the threads of the bots a bot oversees. They arrive with the milestones that build what they act on, and the page gains a section for each.
