---
title: Task order
description: A task can come after other tasks of its bot. It either starts only once they are done, or runs beside them and finishes only once they are done.
---

> **Built.** This page is the design behind task order. The reference is [Task order](../docs/concepts.md#task-order), [`order_task`](../docs/specs/agent-tools.md#order_task) and [`bot task`](../docs/commands.md#bot-task).

Work comes in order. A stack of pull requests is the common case: each one builds on the branch below it and merges only after that one merges. Today a task can have subtasks, and a parent finishes after its subtasks, but two tasks side by side cannot say which comes first. This page adds that.

A task can name other tasks of the same bot that it comes after. Each link says what the task waits for.

| Link | The task | Use it when |
| --- | --- | --- |
| `start_after` | starts only once the other task is done. Until then it gets no worker threads. | The work needs the other task's result before it can begin, such as a migration that needs the schema the other task decides. |
| `finish_after` | can be worked on at once, beside the other task, but can be reported done only once the other task is done. | The work can start early but must land second, such as a pull request stacked on another one's branch. |

"Done" means done. A task the link names that fails or is cancelled does not let the waiting task go. See [When the other task does not finish](#when-the-other-task-does-not-finish).

## An example: a stack of pull requests

You ask chief to ship file links. It splits the work into a parent task and four subtasks, and orders them.

```mermaid
flowchart LR
  schema["1. Store schema PR"]
  watcher["2. Watcher PR"]
  lookup["3. Lookup PR"]
  docs["4. Docs"]
  schema -- finish_after --> watcher
  watcher -- finish_after --> lookup
  lookup -- start_after --> docs
```

- **1. Store schema PR** waits on nothing. A worker starts on it at once.
- **2. Watcher PR** comes `finish_after` 1. A worker starts on it at once, on a branch stacked on 1's branch. When its pull request is ready, chief cannot report it done until 1 is done.
- **3. Lookup PR** comes `finish_after` 2, and works the same way.
- **4. Docs** comes `start_after` 3. It gets no worker until 3 is done, so the docs describe the code that merged.

Three workers run at once, and the pull requests still merge in order. When 1 is done, chief reads `Task 2 (Watcher PR) no longer waits to finish: task 1 (Store schema PR) is done.` in its inbox, and goes on.

## Order and subtasks

Order and nesting are separate. A parent finishes after its subtasks, as it does today. Order links tasks that sit side by side: siblings under one parent, top-level tasks, or tasks in different parts of the tree.

- **A start gate covers the tasks below.** While a task waits to start, so does every subtask under it, at any depth. A part of the work cannot begin before the whole may.
- **A finish gate does not.** Subtasks of a task that waits to finish can finish whenever they are done. Only the task itself waits, and since a parent finishes after its subtasks, the whole tree lands after the task it waits on.
- **No links up or down the tree.** A task cannot come after its own ancestor or one of its own subtasks. A subtask that came after its parent could never start, since its parent cannot finish before it. A parent that came after its own subtask says nothing nesting does not already say.

## What a waiting task can do

A task that waits is still open, in the phase it was in. The shell adds what it waits on, and the gates below hold.

| Step | Waits to start | Waits to finish |
| --- | --- | --- |
| `start_worker` for it or a task below it | Refused | Allowed |
| `hand_off_task` with it as the parent | Refused | Allowed |
| `create_subtask` under it | Allowed | Allowed |
| `report_task` with `status` | Allowed | Allowed |
| `report_task` with `done` | Refused | Refused |
| `report_task` with `failed`, or cancelling it | Allowed | Allowed |

The bot can plan a waiting task, split it into subtasks and note progress on it. It cannot put agents to work on a task that waits to start, and it cannot call any waiting task done. A refusal names the tasks it waits on, so the bot can tell why.

## When the other task ends

botd tells the bot, in its standing thread's inbox, so the bot never has to poll.

- **Done.** For each task that no longer waits on anything, the bot reads `Task <id> (<title>) can start now` or `Task <id> (<title>) no longer waits to finish`, with the task that freed it. A task that still waits on another task gets no message until the last one is done.
- **Failed or cancelled.** The bot reads `Task <id> (<title>) waits on task <id> (<title>), which failed: <reason>` or `which was cancelled`. Nothing else happens.

### When the other task does not finish

botd never ends or frees a waiting task by itself. The coordinator knows whether the work still makes sense, and it chooses: remove the link and go on, link the task to a new task that redoes the work, or fail or cancel the waiting task. If the bot goes idle and does nothing, the task is a task still open with no worker running, which is already an attention item in the [decision queue](../docs/specs/wire/frames.md#decisions-agents-raise).

Cancelling a parent cancels its subtasks, as it does today. Cancelling a task never cancels the tasks that wait on it.

## Rules

- **One bot.** A link joins two tasks of the same bot. A bot's tasks live on its own stream, which has one writer, so botd checks every link against every other in one place. Links across bots wait for [linked daemons and shared bots](./machines.md). A task handed off to another bot already holds its parent's finish, as `hand_off_task` says.
- **No loops.** botd refuses a link that would make a loop, whatever its kind. A loop of `finish_after` links would leave every task in it unable to finish.
- **Open tasks only.** Only an open task can be ordered. The task it comes after may be open or done, but not failed or cancelled. A link to a task that is already done holds from the start and only records the order.
- **At most 16.** A task comes after at most 16 tasks. A longer list is a sign the work wants a parent task instead.
- **Settled once.** Adding a link that exists, or removing one that does not, records nothing. Adding a link that exists with the other kind changes its kind.

## How to set it

### From the command line

```sh
bot run --after <task> "Write the docs for file links"
bot run --finish-after <task> "Add the watcher"
bot task <task> --after <other>
bot task <task> --finish-after <other>
bot task <task> --not-after <other>
```

`--after` and `--finish-after` can each be given more than once. `bot task <task>` lists what the task comes after, what it still waits on, and the tasks that come after it.

### Agent tools

The [agent tool endpoint](../docs/specs/agent-tools.md) gains one tool and one argument. Like `create_subtask`, both are a bot's standing thread's to call, on its own bot's tasks.

- **`order_task`** takes `task`, `after` (the task it comes after), `kind` (`start_after` or `finish_after`, default `start_after`), and `remove` (true to remove the link). It answers with the task's `after` and `waiting_on`, as the shell shows them.
- **`create_subtask`** takes `after`, a list of `{"task": id, "kind": …}`, so a bot can make and order a subtask in one call.

The botd skill tells a bot when to use them: when the brief or the person names an order, and when one piece of work builds on another.

### Wire protocol

These change the [wire protocol](../docs/specs/wire/frames.md) when the work is built:

- `submit_task` takes an optional `after`, a list of `{"task": id, "kind": "start_after" | "finish_after"}`.
- `bot_command` gains the command `order_task`, with `task`, `after`, `kind` and `remove`, as the agent tool has them. An operator may send it.
- A task summary in the shell gains `after`, the links the task holds, each `{"task": id, "kind": …}`, and `waiting_on`, the links that still hold it back, with the start links it takes from the tasks above it. Both are absent when empty, so a front end that does not know them shows the task as it does today.
- `read_task` gains `before`, the ids of the tasks that come after this one.
- The bot stream gains two events, `task_ordered` and `task_unordered`. Each names the task, the task it comes after and, for `task_ordered`, the kind.
- `report_task`, `start_worker` and `hand_off_task` refuse with `task_waiting`, which lists the tasks the task waits on.
- `order_task` refuses with `order_loop` and `too_many_links`.

## In the TUI

A task card in the task pane shows a line under its title while it waits: `waits to start on #3` or `waits to finish on #3`, with the other task's short title. A task that waits on nothing shows nothing new. The task details list what the task comes after and what comes after it, and each entry opens that task. The tree stays a tree of parents and subtasks. Order is shown on the cards, not as more lines in the tree.

## Not planned yet

- **Links across bots,** such as one bot's task waiting on a task another bot owns. These need a fact to cross two streams, and wait for linked daemons.
- **A task that starts when another starts,** or a delay after another task ends. Neither has come up in real work. `start_after` and `finish_after` cover the stack of pull requests and the plain "this, then that".
- **Moving work in order without a coordinator,** such as botd starting the next worker by itself when a task is done. The bot is told and decides. A [routine](https://github.com/odonckers/botd/blob/main/ROADMAP.md#milestones) can do it by script when you want it to.
