---
title: Tasks
description: A task is work you hand to a bot. This page says how to hand it over, what the bot does with it, and how to follow it with bot run, bot tasks and bot task.
---

> **What works today.** `bot run`, `bot tasks` and `bot task`, worker threads, and the task tree on the wire. Decisions, captures, files, archiving and search arrive later in milestone 3 and after. See the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md).

A task is a described chunk of work that one [bot](./bots.md) owns. You hand the bot the work in your own words. The bot files it as a task, starts threads to do it, and reports as it goes.

## Hand a bot work

```sh
bot run "Add a --json flag to bot bots."          # chief, in the folder you are in
bot run --bot writer --project notes "Draft the release post."
bot run --wait "Why does the build fail on main?"   # stay until it is over
echo "Rename the old API." | bot run -              # the prompt from standard input
```

`bot run` sends the prompt and prints the task's id, says on standard error which bot took it, then returns. The work goes on in the daemon. A bot that is busy takes the task when its turn ends.

| Option | Meaning |
| --- | --- |
| `--bot <name>` | The bot to hand the work to. The default is the bot `[bots] default` names, chief unless you changed it. |
| `--project <name or path>` | Where the work happens: the title of a project, or a path to a folder on the daemon's machine. A value with a `/` in it, or that starts with `.` or `~`, is a path. The default is the folder you ran `bot` in. |
| `--title <text>` | A line to show for the task. The default is the first line of the prompt. |
| `--wait` | Stay attached and print each status line as the bot reports it, one that it repeats included, then the summary when the task is done. The exit status is 0 when the task is done, and 1 when it failed or was cancelled, with the reason on standard error. |

A prompt is the rest of the command line joined with spaces. `-`, or no prompt on a command line whose input is not a terminal, reads it from standard input.

A task id is a UUID. Every command that takes one also takes a prefix of it, in either case and with or without the hyphens, when the prefix names one task. The lists show each id as the fewest digits, eight at least, that name one task: ids made close together in time, such as a bot's subtasks, start the same way.

## What the bot does with it

```mermaid
stateDiagram-v2
  [*] --> queued: bot run
  queued --> working: the bot starts the turn that reads it
  working --> done: the bot reports it done
  working --> failed: the bot reports it failed, or is removed
  queued --> failed: the bot is removed
  queued --> cancelled: you cancel it
  working --> cancelled: you cancel it
```

1. **Filed.** botd records the task on the bot, in the `queued` phase, and puts it in the inbox of the bot's standing thread. The inbox keeps it, in order, until the thread is free to read it. A restart does not lose it. The thread reads it as a turn of its own, which you see queued in the thread: cancel that turn, as you cancel any queued turn, and the task is dropped from the inbox instead of read.
2. **Taken.** When the standing thread starts the turn that carries the task, the task is `working`.
3. **Worked.** The bot reads the task like any message. It can start worker threads with `start_worker`, split the task with `create_subtask`, and report with `report_task`. See [the agent tool endpoint](./protocol/agent-tools.md). A worker thread is an ordinary agent thread of the task's project. It has no soul and no memory, and takes its instructions from its prompt.
4. **Reported.** When a worker's turn ends, the bot's thread is told what the worker said, in its inbox. The bot decides what comes next, and reports the task `done` or `failed`. A task is done only when every one of its subtasks is.

A task that fails or is cancelled cancels the subtasks under it, and its worker threads stop: their queued turns are cancelled, their running turn is interrupted, and whatever waited in their inboxes is dropped. A message or a worker's result that waits in the bot's inbox for a task that has ended is dropped too, and the bot is not told. A bot whose file is removed fails its open tasks.

A bot's threads are limited, so a runaway agent cannot fill the log: a task has at most 32 worker threads, a worker is at most 3 levels below the bot's thread, and each text an agent writes is capped (a title at 120 characters, a status line at 500, a brief, summary, reason or message at 20,000). [The agent tool endpoint](./protocol/agent-tools.md) says what happens at each limit.

## Follow it

```sh
bot tasks                  # open tasks as a tree, each with what it is doing now
bot tasks --all            # finished tasks too
bot tasks --json
bot task 0193b0a1          # one task in full: brief, journal, outcome, subtasks, threads
bot task 0193b0a1 --cancel
```

`bot tasks` shows each task on a line: the start of its id, its phase, its bot, its title and, for an open task, the latest status line the bot reported. The oldest task comes first. Subtasks are indented under their parent, and a task that is waiting on you is marked. `--bot <name>` shows one bot's tasks. `bot task` also lists the task's threads, each under the thread that started it and shown by the same rule as the tasks, and takes `--json`. Text the bot wrote is shown with its control characters, escape sequences among them, as spaces, so a task cannot move your cursor or retitle your window. The commands read tasks from the [wire protocol](./protocol/frames.md#tasks), so a front end of your own can show the same.
