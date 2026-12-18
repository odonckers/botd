---
title: Read the activity log
description: Read every step botd took with bot log. Filter, time, follow, query with SQL and prune it. An agent reads only its own session.
---

botd writes down each step it takes: a prompt it sends, a reply it receives, a tool call, a wait for the model, a decision, a memory call and a command it refuses. Each step is a row with a time. `bot log` reads the rows. The same database holds the domain events, so one listing shows both.

## List steps

```sh
bot log
```

This prints the newest 100 steps, oldest first, one line each:

```
e00e4b4b  2026-12-18 00:45:44.589    prompt.sent               68701036           say hello again
3d017218  2026-12-18 00:45:44.589  > model.wait                68701036           waiting for the model
8c8c3898  2026-12-18 00:45:44.590  < model.wait                68701036           the wait ended: item
6d43e19c  2026-12-18 00:45:44.593    reply.received            68701036           Hello from the stand-in.
3c707f73  2026-12-18 00:45:44.599  < turn                      68701036           turn completed
```

The columns are the end of the step's id, its time in UTC, a mark, its kind, whose it is (the bot's name, then the end of the thread's id), and a one-line summary of at most 120 characters. The mark is `>` on the first row of a span, `<` on its last row, and blank on a step that takes no time. Control characters in a summary print as spaces, so a prompt or a reply cannot move your cursor or set your window title.

When more steps match than fit, `bot log` prints the cursor of the next page on standard error. Pass it back with `--after`, and pass the same `--order`.

### Filters

Every filter you give must hold for a step to match.

| Flag | Matches |
| --- | --- |
| `--bot <name or id>` | Steps of this bot. A step holds the bot's id, which a rename leaves as it is, so give the name the server lists or the id, and a bot the server no longer lists by its id. A name no bot has matches nothing, and `bot log` says so. Events have no bot: ask for the events of a bot's thread with `--thread`. |
| `--session <id>` | Steps of this session. A session's id is its thread's id, and so is the session of every step in a bot's standing thread. |
| `--thread <id>` | Steps of this thread, by its full id. |
| `--task <id>` | Steps of this task. Nothing matches until tasks exist. |
| `--kind <pattern>` | Steps of this kind. `*` stands for any run of characters, as in `tool.*`. Repeat the flag to match any one of several. |
| `--since <when>` | Steps at or after this time. |
| `--until <when>` | Steps at or before this time. |
| `--grep <text>` | Steps whose summary or body holds the text, ignoring case. |
| `--limit <n>` | At most `n` steps, from 1 to 1000. The default is 100. |
| `--order asc` or `--order desc` | Oldest first from the oldest step, or newest first from the newest. The default is the newest steps, printed oldest first. |
| `--after <cursor>` | The page after the cursor an earlier answer printed. |

A time is a duration ago (`30s`, `15m`, `2h`, `7d` or `1w`), a date (`2026-12-18`, midnight UTC), or an RFC 3339 instant.

```sh
bot log --kind 'tool.*' --since 2h --grep cargo
```

### Kinds

| Kind | What it records |
| --- | --- |
| `prompt.sent` | A prompt reached the provider. The body holds the message, the model and the permission mode. |
| `reply.received` | A reply from the provider settled. |
| `model.wait` | A span. The time botd waited for the model after a prompt or an answer, until the next sign of life. |
| `tool.call` | A span. One tool call, from its request to its result. |
| `turn` | A span. A turn, from start to end. |
| `decision.raised`, `decision.answered`, `decision.withdrawn`, `decision.expired` | A span. A request that waits for you starts as `decision.raised`, and ends as one of the other three: you answered, the provider withdrew it, or the turn ended with it open. |
| `session.started`, `session.stopped` | botd opened or closed a provider session. |
| `memory.prime`, `memory.remember`, `memory.curate` | A call to the memory server. |
| `bot.soul_refused` | A turn of a bot ran with no soul, because its soul file is missing, too long or unreadable. The summary says why. |
| `bot.remember_dropped` | A turn of a bot was never recorded in its memory, because the memory server refused it in a way that asking again would not change. The summary says why. |
| `bot.access_refused` | An agent of a bot asked to reach another bot, or to write one, and its `[access]` table did not allow it, or a chain of bots passed `max_hops`. The summary says which key would allow it. |
| `command.refused` | A command the server did not accept, and why. |
| `log.pruned`, `log.dropped` | A prune, or steps dropped because the database stayed away. |
| `event.<type>` | A domain event, such as `event.turn_settled`. |

## See how long a step took

```sh
bot log --spans
bot log --open
```

`--spans` prints one line for each span in place of its two rows, with how long it ran. `--open` prints the spans that have started and not ended.

```
3deb1496  2026-12-18 00:45:44.533  turn                      68701036              66ms  turn started on claude
3d017218  2026-12-18 00:45:44.589  model.wait                68701036             0ms  waiting for the model
```

A length is shown as `250ms`, `1.25s`, `2m03s` or `1h05m`. A span that has no end row yet shows `open`.

## Open one step

```sh
bot log show e00e4b4b
```

`show` takes the end of an id from the listing, at least eight hex digits. It prints every field of the row and its body as JSON. A body too large for its row is kept in a file, and `show` reads it back. When the file is gone, `show` says so and prints the rest. Give the start id of a span to see the span, with the bodies of both ends.

## Query with SQL

```sh
bot log sql "select kind, count(*) as n from activity group by kind order by n desc"
```

`sql` runs one statement and prints a tab-separated table with a header line. The statement must be a `select`, `with`, `values` or `table` query. These are the relations to read:

| Relation | Holds |
| --- | --- |
| `activity` | Every step and every event, with `id`, `at`, `bot`, `session`, `thread`, `task`, `turn`, `kind`, `phase`, `span`, `origin`, `summary`, `body`, `body_attachment` and `written`, the time the row was written. |
| `spans` | One row for each span, with `span`, `kind`, `bot`, `session`, `thread`, `task`, `turn`, `origin`, `summary`, `started`, `ended`, `duration`, `open`, `start_id`, `end_id`, `start_body`, `end_body`, `start_attachment` and `end_attachment`. |
| `steps`, `events` | The tables behind `activity`. |

`bot` is a bot's id, not its name. `bot bots --json` lists both. `body` is `jsonb`, so a query can reach into it with `body->'message'->>'text'`. `--limit` sets the most rows to print, 1 to 1000. The default is 1000, and a note on standard error says when the statement had more.

A statement that tries to write, to change its role, or to run a second statement fails and does nothing. A statement that runs longer than 10 seconds is cancelled.

## Follow new steps

```sh
bot log -f
```

`-f` prints the last 100 steps, or `--limit`, and then each new step as botd records it. It asks the server once a second for the rows written after the last one it printed. It goes by when a row was written and not by when the step happened, so a step that reaches the database long after its time, as when the database was away, still prints. It does not use a subscription, because the server has no stream of steps.

`-f` takes the filters that choose steps. It does not take `--since`, `--until`, `--after`, `--order`, `--spans` or `--open`.

## Print JSON

`--json` prints one JSON object for each step or span on its own line, with the same fields the [wire protocol](./specs/wire/frames.md#reading-the-activity-log) names. `show --json` prints one object. `sql --json` prints one object with `columns`, `rows` and `truncated`.

## What an agent can read

You read everything. An agent that runs `bot log` from its shell reads the steps and events of its own session and nothing else. The server tells which session by the provider process the connection comes from. The process ledger records the thread each provider process serves, and a connection from that process group, or from a descendant of it, reads as that thread. When the server cannot tell the thread, it refuses the request with `forbidden`.

The agent of a bot's standing thread reads that thread's steps and events, as any session's agent does, because every step of a thread names the thread as its session. If the bot's `oversee` key names bots, the agent reads as the bot instead: the steps of the bot, all its threads included, and of every bot it oversees, and no events, which name a thread and no bot. A bot that oversees a bot that oversees a third does not read the third, and a worker thread's agent reads its own thread only. The access is read at the time of the request, so an edit to `oversee` applies to the next `bot log`. The database has one role for each bot, made with the list its bot oversees.

PostgreSQL enforces this, so a mistake in a query cannot show an agent another session's history. An agent's statement runs in a read-only transaction as a role that sees only its own rows, and stops after 10 seconds. It cannot write, switch to another role, run a second statement or commit, and nothing it can lock holds botd's own writes up. It can read the `activity` and `spans` views and the `events` and `steps` tables, and no other table. The mechanism is described once, in the module documentation of the `log` module of `botd-store`.

An agent cannot prune. An observer, which is a connection botd could not identify, cannot read the activity log or prune it.

botd needs a database user that can create roles. The database botd runs itself has one. For your own server, grant `CREATEROLE` to the user in `store.database`. Without it, your own `bot log` works and an agent's `bot log` fails with the reason in its message.

## Limits

| Limit | Value |
| --- | --- |
| Time one statement may run | 10 seconds. |
| Steps in a listing | 100 by default, at most 1000. |
| Rows in a `sql` answer | 1000 by default and at most. |
| Size of one answer | 8 MiB. A larger answer fails and asks for fewer rows. |
| Questions from agents at once | Eight, counting the one that runs. Agents' questions take turns, and one that finds the line full is refused with `log_unavailable` and can be asked again. Yours never wait behind them. |
| Summary | 120 characters. A body holds the rest. |

## Prune old steps

```sh
bot log prune --before 90d
```

`prune` deletes the steps recorded before the time. It never deletes an event, and only you can run it. Nothing is pruned unless you run it. botd records the prune as a `log.pruned` step, with how many steps and body files it removed.

The `steps` table refuses every other change. Its trigger lets a delete through only in a transaction that has set a flag, which the prune function does. Anyone who can run statements as the owner of the table can set it too, and botd trusts the owner: the guard stops a mistake and an agent, not you. A span cut by the time keeps its end row. `--spans` no longer lists that span, and `bot log` still lists the end row.

A body too large for its row is a file in `$XDG_DATA_HOME/botd/attachments/`, named by its content hash. `prune` removes the file of a body when no remaining step links it and no event names it. A file that another step or an event still uses stays. The files of the steps a prune deletes are queued in the same transaction, so a file that could not be removed, or a prune that stopped before it got to the files, is not lost: the next `prune` removes it, whether it deletes a step or not. The `log.pruned` step says how many files stayed queued.

## Not yet available

- `--task` matches no row until tasks exist.
- Events have no `bot`, so `--bot` lists steps only. A reader that wants a bot's events asks for the bot's standing thread with `--thread`.
- A step does not record which device or bot caused it. Its `origin` says only whether botd, you, or a provider's agent did it.
