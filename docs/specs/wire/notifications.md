---
title: Wire notifications
description: How a front end reports presence, and how the server routes a notification to the front end in use, a registered notifier or a configured one.
---

When something waits on the person, the server decides where to tell them. A front end says whether it is in use ([Presence](#presence)), and the server tells the front ends in use. When none is, it tries the front ends that registered as notifiers, then the notifiers in the server's `[notify]` table ([Routing](#routing)). A notification never carries a way to answer ([What a notification carries](#what-a-notification-carries)).

## Presence

```json
{"type":"request","id":21,"body":{"method":"report_presence","presence":"focused","viewing":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01"}}
```

A front end tells the server how it is used, and sends it again when that changes. `presence` is one of:

| `presence` | Meaning |
| --- | --- |
| `focused` | The front end has focus and the person has just used it: focused it, typed or clicked. |
| `background` | The front end is open and does not have focus, such as a tab that is not shown. |
| `idle` | The front end knows the person is away. |

The server counts a connection as **in use** while its last report is `focused` and arrived less than `idle_after` ago, which is the server's `[notify] idle_after`. A front end that stays focused with no input is idle after that, so it sends `focused` again on input. Sending it more than once a second adds nothing. A connection that has never reported counts as idle.

`viewing` is optional: the id of the thread the front end shows. The server does not send a notification about that thread to a connection that is in use and shows it. A front end that wants every notification leaves `viewing` out.

Presence belongs to the connection. The server keeps it in memory, drops it when the connection closes, and never stores it. The answer is a `presence_reported` response with no fields.

A client that reconnects reports its last presence again, so the new connection starts as the old one was. A `focused` report that is more than 10 seconds old is reported as `idle` instead, since the person may have left while the client was disconnected, and the server would otherwise count the front end as in use for `idle_after`. The client reports `focused` again on the next input.

## Notifier registration

```json
{"type":"request","id":22,"body":{"method":"register_notifier","events":["decision","task_failed"]}}
```

A front end that is not in use but wants the notifications, such as a phone bridge or a launcher, registers its connection as a notifier. `events` lists the events it takes, from the list below, and a registration without it takes every event the server notifies about. A second `register_notifier` on the connection replaces the first. `unregister_notifier` ends it, and so does closing the connection. The answers are `notifier_registered` and `notifier_unregistered`, with no fields.

An operator may send all three requests. An observer and an agent may not: the server answers `forbidden`.

## What a notification carries

```json
{"type":"notification","notification":{"event":"decision","at":1780308001123,"title":"scout needs your answer","bot":"scout","thread":"0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01","task":"0193b0a1-5e2c-5d11-8a30-3c6f7d8e9a02","ask":{"kind":"decision","id":"0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01","question":"Publish the post now?","choices":["publish","hold"]}}}
```

A `notification` frame is sent by the server only. It is ephemeral: it has no sequence, is sent without credit, is never stored and is never sent again. A front end that misses one still finds what waits on the person in the [shell's decision queue](./frames.md#the-shell). `notification` holds:

| Field | Meaning |
| --- | --- |
| `event` | What happened: `decision` (something waits on the person), `task_finished`, `task_failed`, `turn_finished` or `turn_failed`. |
| `at` | When it happened, in milliseconds since the Unix epoch. |
| `title` | One line, in English, at most 120 characters. |
| `detail` | Optional. For `task_finished` the task's summary, for `task_failed` its reason and for `turn_failed` the message. At most 2,000 characters. |
| `bot` | Optional. The name of the bot the event is about. |
| `thread`, `task` | Optional. The ids of the thread and the task it is about. |
| `ask` | Present for `decision` only, with `kind`, `id`, `question` and `choices`. |

`ask.kind` is `decision`, for a decision an agent raised or an attention item, or `request`, for a harness approval or question. `ask.id` is the decision's id or the request's id, and the person answers it as the [shell](./frames.md#decisions-agents-raise) says. `ask.question` is at most 2,000 characters, and `ask.choices` are the labels of the options, possibly none.

A notification carries no token and no way to answer. Only an operator connection answers, with `thread_command`, whatever delivered the notification. A front end that shows a notification offers the answers and sends them on its own connection.

## Routing

The server notifies about an event only when it is in `[notify] events`. For each such event it picks the first of these that takes it:

1. **Front ends in use.** Every connection that is in use, except one that shows the event's thread, is offered the `notification` frame. When at least one took it, the server stops here. It also stops here when none took it but a connection in use shows the event's thread: the person is looking at it, and nothing is sent or recorded. When no connection in use took it and none shows the thread, because their queues are full, the server goes on to the next step.
2. **Registered notifiers.** Every connection registered as a notifier that takes the event is offered the frame. When at least one took it, the server stops here.
3. **Configured notifiers.** The server tries each table of `[notify] notifiers` in order, skipping a table whose `events` leaves the event out, until one succeeds. With `notifiers = []` the server tells only the front ends in use and the registered notifiers, and nothing is recorded when there is none.

A connection takes a frame when the server could queue it. A connection whose queue is full does not take it. A front end in use shows what it is sent as its own `[notifications]` table says: the bell, a desktop notification, and which events.

Configured notifiers run apart from the server's work on events and commands, so a slow one never delays a turn or an answer:

- `system` shows the title and the question or detail with the operating system's notifications: `osascript` on macOS and `notify-send` on Linux. It fails when the program is not installed. `notify-send` reads its text as markup, so the server escapes `&`, `<` and `>` in the title and the text first.
- `command` runs the `command` array as a program, with no shell, and writes the notification's JSON to its standard input. It runs in the server's environment, so it finds `PATH` and `HOME`, and in the person's home folder. It runs in a process group of its own. It succeeds when the program exits with status 0 within 10 seconds. After that, or when it fails, the server kills the whole group, so a program it started does not outlive it. The server reads at most 2,048 bytes of what the program writes to standard error, and does not wait for a program it started to close it.
- `webhook` sends an HTTP `POST` of the notification's JSON, with `Content-Type: application/json`, to `url`. The `url` is `https`, or `http` for a loopback address. It succeeds on a status of 200 to 299 within 10 seconds, and follows no redirect. When the notifier has a `secret`, the request carries `X-Botd-Signature: sha256=` and the lowercase hex of the HMAC-SHA256 of the body, made with the secret as the key. A receiver recomputes it over the bytes it received, and checks `at` for age. The server never sends a webhook it cannot sign when the notifier names a secret.

Every notification sent is written to the activity log as a `notify.sent` step, and every notifier that failed as a `notify.failed` step, with a reason that names the kind of notifier and never what the program said or the URL it posted to, since agents can read the log. The detail goes to the server's log files only. When notifiers are configured and none takes the event, one `notify.failed` step says so. A notification no notifier took is still in the decision queue.

## Compatibility

A client that does not know `notification` skips the frame, and a server that does not know `report_presence`, `register_notifier` or `unregister_notifier` answers `unknown_method`. A client then runs as it did, notifying from its own `[notifications]` table, and a server then never tells it anything.
