---
title: Tasks
description: A task is work you hand to a bot. This page says how to hand it over, what the bot does with it, and how to follow it with bot run, bot tasks and bot task.
---

> **What works today.** `bot run`, `bot capture`, `bot decide`, `bot tasks` and `bot task`, worker threads, decisions an agent raises, and the task tree on the wire. Files, archiving and search arrive later in milestone 3 and after. See the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md).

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
| `--wait` | Stay attached and print each status line as the bot reports it, one that it repeats included, and each decision the task waits on, then the summary when the task is done. The exit status is 0 when the task is done, and 1 when it failed or was cancelled, with the reason on standard error. |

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
3. **Worked.** The bot reads the task like any message. It can start worker threads with `start_worker`, split the task with `create_subtask`, ask you something with `raise_decision`, and report with `report_task`. See [the agent tool endpoint](./protocol/agent-tools.md). A worker thread is an ordinary agent thread of the task's project. It has no soul and no memory, and takes its instructions from its prompt.
4. **Reported.** When a worker's turn ends, the bot's thread is told what the worker said, in its inbox. The bot decides what comes next, and reports the task `done` or `failed`. A task is done only when every one of its subtasks is.

A task that fails or is cancelled cancels the subtasks under it, and its worker threads stop: their queued turns are cancelled, their running turn is interrupted, and whatever waited in their inboxes is dropped. Every decision that is open for a task that ends is withdrawn, so a task can finish while one is open. A message or a worker's result that waits in the bot's inbox for a task that has ended is dropped too, and the bot is not told. A bot whose file is removed fails its open tasks.

A bot may also hand a task to another bot, if its [access](./configuration.md#access) says so. The other bot coordinates it like any task, under a hand-off that records the bot and the task it came from, and the bot that handed it off reads the outcome when it ends. A task cannot be reported done while a task handed off from it is open. Failing or cancelling a task does not end the tasks it handed off, which go on until their own bot or you end them. See [bots working together](./bots.md#bots-working-together).

A bot's threads are limited, so a runaway agent cannot fill the log: a task has at most 32 worker threads, a worker is at most 3 levels below the bot's thread, and each text an agent writes is capped (a title at 120 characters, a status line at 500, a brief, summary, reason or message at 20,000). [The agent tool endpoint](./protocol/agent-tools.md) says what happens at each limit.

## Hand a bot a thought

```sh
bot capture "the export button does nothing on Safari"
bot capture --bot writer --project notes "the intro needs a story, not a list"
echo "rename the old API" | bot capture -
```

`bot capture` is for a thought that is not yet work: you have it while doing something else and do not want to decide where it goes. It sends the thought, prints the capture's id and returns as soon as the daemon has stored it. `--bot` and `--project` mean what they do in `bot run`, and a thought is the rest of the command line, or standard input for `-`. `--command-id <id>` stores the thought under an id you choose, a UUID: sent again under the same id, whether by you or by `bot` after a connection dropped, it stores no second thought. When `bot` cannot tell whether the daemon stored the thought, it prints the id so you can send it again under it. A thought names no project unless you give `--project`, since it rarely belongs to the folder you happen to be in.

The bot reads the capture in its standing thread, in order with everything else it was handed, and files it with `file_capture`:

- as a **note** in the journal of an open task it belongs to, which `bot task` shows as a note;
- as a **subtask** of an open task, which starts working at once; or
- as a **task** of its own, which starts working at once and runs in the project you named.

The capture records where it went. A capture stays among the bot's unfiled captures from the moment the daemon stores it until the bot files it, whether or not the bot has read it yet, and a restart does not lose it. If the bot reads it, goes idle and files nothing, the decision queue shows it as something that needs you, and the item goes when the bot files the capture.

## Decisions

A bot or one of its workers asks you something with `raise_decision`. The question waits in the decision queue, with the other things that wait on you: a provider's approvals and questions in any thread, and the things botd itself tells you need an action. The agent is not held up. It goes on with other work or ends its turn, and your answer reaches it later as a message in its thread, even if the turn that asked has ended and the daemon has restarted since.

```sh
bot decide                       # the queue: every open decision, and what it is for
bot decide 0193b0a2 "ship it"    # answer one by the start of its id, with an option or your own words
```

`bot decide` with no id lists everything that waits on you, oldest first, each with its id, where it came from and the question and options. With an id and an answer it answers that item: an agent's decision takes one of its options or any words of yours, and a provider approval or question takes what it did before. `--command-id <id>` works as it does for `bot capture`, except that an answer which got through leaves nothing open, so a second try then says the decision is answered already. `bot decide` refuses to run inside a provider session, because an agent cannot answer. The terminal UI shows the same queue and answers the same decisions; until it does, `bot decide` is where you answer one an agent raised.

A bot's `ask_before` list can hold a step, such as messaging a bot, handing off a task or writing a new bot, until you say yes. The queue shows it as an approval of that step: what the step would do, whole, and the options `approve` and `deny`. A question an agent raised itself, even with those two options, shows as a question from the bot, since answering it does nothing but tell the agent. `bot decide <id> approve` lets it happen, `deny` or any words of yours refuse it, and the bot is told what came of it either way. Nothing happens before you answer, and an approval for a task that ends is withdrawn.

Some items have no answer, because they need an action rather than a choice: the memory server cannot be reached or refuses the bot's credentials, so a bot runs without its memory, or a capture was read and not filed. A memory server that is only slow raises nothing. `bot decide` lists them, marked as needing attention, and they leave the queue by themselves when the cause is gone: the memory item when the server next answers for the bot, even if the bot is idle, since a turn that was not recorded is tried again every minute. One item stays until you dismiss it, because its cause is over by itself: it says a chain of bots passed `max_hops`, and `bot decide <id> ok` clears it.

`bot run --wait` prints each decision its task waits on as it is raised, so a script that waits can say what it is waiting for. A decision belongs to the task it names, or to the task of the worker that raised it, and `bot tasks` marks a task that is waiting on you.

## Follow it

```sh
bot tasks                  # open tasks as a tree, each with what it is doing now
bot tasks --all            # finished tasks too
bot tasks --json
bot task 0193b0a1          # one task in full: brief, journal, outcome, subtasks, threads
bot task 0193b0a1 --cancel
```

`bot tasks` shows each task on a line: the start of its id, its phase, its bot, its title and, for an open task, the latest status line the bot reported. The oldest task comes first. Subtasks are indented under their parent, and a task that is waiting on you is marked. `--bot <name>` shows one bot's tasks. `bot task` also lists the task's threads, each under the thread that started it and shown by the same rule as the tasks, and takes `--json`. Text the bot wrote is shown with its control characters, escape sequences among them, as spaces, so a task cannot move your cursor or retitle your window. The commands read tasks from the [wire protocol](./protocol/frames.md#tasks), so a front end of your own can show the same.
