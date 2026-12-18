---
title: Agent tool endpoint
description: How an agent in a bot's thread calls back into botd, over MCP on loopback with a token per thread, to start workers, raise decisions, file captures and report.
---

> **Draft specification.** The tools in this page are the first of the endpoint. Tool names and input schemas are only added to, so a client written against this page keeps working. The reference implementation is the `botd-server` crate.

The agent tool endpoint is how an agent calls back into the daemon. It is an [MCP](https://modelcontextprotocol.io) server, served over HTTP on a loopback address. An agent in one of a bot's threads sees it as an MCP server named `botd`, and its tools as `mcp__botd__start_worker` and so on. It is separate from the [wire protocol](./wire/index.md), which connects front ends. [How botd fits together](../architecture.md) shows where it sits.

## Which threads get it

A bot's standing thread and the worker threads under its tasks get the endpoint. A plain session does not, because a session has no bot and no task for a tool to act on.

## Reaching it

The server listens on `127.0.0.1` on a port the operating system picks when the server starts. It never listens on another address. A request that comes in on any other interface cannot reach it.

Each thread has its own bearer token. botd makes the token when the thread's provider session opens, and the token stops working when the session closes. A token acts only as its thread. The server finds the thread from the token and never from anything the request says.

botd gives the endpoint to the provider in the way the provider takes it, and never puts the token on a command line, where another user could read it with `ps`:

- **Claude Code.** An `--mcp-config` argument holds the endpoint's URL and an `Authorization` header that names an environment variable, `Bearer ${BOTD_TOOL_TOKEN}`. The token is in the environment of the provider process.

A request without a token, or with a token that is unknown or void, fails with HTTP status 401, and nothing runs. The refusal does not fail the agent's turn: an agent that cannot reach the endpoint goes on with its other tools, and a turn never waits on one.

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

The worker runs on the caller's provider instance, with the caller's model and tools, in the task's project, or in the caller's project when the task has none. It has no soul and no priming: a worker takes its instructions from its prompt. The thread is the caller's child, which the shell shows as its `parent`. It answers with `thread`, the new thread's id, and `task`.

When the worker's turn ends, botd tells the thread that started it, in a message of its own: what the worker said last, or why it did not finish. The caller does not poll for it.

A task has at most 32 worker threads in all, and a worker is at most 3 levels below the bot's standing thread: a worker the standing thread starts is at level 1, one that worker starts is at level 2. It refuses when the task is not one of the bot's, is finished, or the caller is a worker naming another task, when the task already has 32 workers or the new worker would be a fourth level down, and when `permission_mode` is wider than the caller's.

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

The call returns at once with `decision`, the decision's id, and `task`. The decision is stored before the call returns. It stays open across restarts of the server and of the provider, and is in the decision queue for the person, who answers it with `bot decide`. A front end that lists the queue's `agent_decisions` answers it there too. The agent is not blocked: it may carry on with other work or end its turn.

The answer arrives later as a message in the thread's inbox, as the next message the thread reads, in the form `The person answered your decision <id> ("<question>"): <answer>`. It arrives whether or not the turn that raised the decision is still running. A decision that is open when its task ends is withdrawn, and one raised for a task that has ended is refused. When a bot's standing thread is replaced, because its provider changed, the questions the old thread had open are asked again on the new one, which reads each answer with the question's words in it.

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

It answers with `task`, the subtask's id. A subtask starts in the `working` phase, in the parent's project. A task is done only when every subtask is. Only a bot's standing thread may call it, and only on its own bot's tasks.

### report_task

Reports a task's progress or end.

| Argument | Meaning |
| --- | --- |
| `task` | The id of the task. |
| `report` | `status` for a line of progress, `done` when the work is complete or `failed` when it cannot be. |
| `text` | The status line, the summary of what was done, or the reason it failed. |

A `status` report is kept in the task's journal, and the latest one is the `doing` line the shell shows. A `done` report refuses while a subtask is open, and its message lists them. A report on a finished task refuses. Failing a task cancels every open subtask under it. Only a bot's standing thread may call it, and only on its own bot's tasks. It answers with the task's `phase` after the report.

## Not yet

The endpoint will also carry tools to attach a file, search and read tasks, run scripts, reach other bots and open sessions. They arrive with the milestones that build what they act on, and the page gains a section for each.
