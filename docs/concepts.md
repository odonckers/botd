---
title: Architecture
description: "The few things botd is made of: the daemon, bots, tasks, threads and sessions, the front ends that attach, and the words the rest of the docs use for them."
---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. This page names the parts you meet in every other page and says how they relate. Read it once before you start, or look a word up in the [glossary](./glossary.md) when it is new.

```mermaid
flowchart TB
  botd(["botd, the daemon"])
  botd --> chief["bot: chief"]
  botd --> writer["bot: writer"]
  botd --> session["plain session"]
  chief --> standing["standing thread: where you talk to it"]
  chief --> task["task: a brief and an outcome"]
  task --> subtask["subtask"]
  task --> t1["worker thread"]
  subtask --> t2["worker thread"]
  writer --> wtask["task"]
  wtask --> t3["worker thread"]
```

## The daemon

`botd` runs in the background on your machine as a user service, through launchd or systemd. It owns every bot, task, thread and session, and keeps working when nothing is attached. Everything it does is a step in the [activity log](./commands.md#botd-log).

## Front ends

A front end is anything that attaches to the daemon to show its work and send it requests. The command line, `botd`, works from any shell, as `botd run` and `botd ask` do, and [botui](https://github.com/odonckers/botd-tui) is the terminal UI. The [Raycast extension](https://github.com/odonckers/botd-raycast) is another. Front ends keep no state of their own, so you can close one and nothing stops, and several can attach at once. They all speak the [wire protocol](./specs/wire/index.md).

## Bots

A bot is a named agent that remembers. You declare it in a [bot file](./configuration.md#bot-files), give it a [soul](./souls.md) that says who it is, and talk to it in its standing thread, a conversation that never ends. The first time botd starts, it writes one bot, `chief`, and `botui` opens it. `botui attach <bot>` opens any other.

| Part | Where it lives | Who owns it |
| --- | --- | --- |
| Declaration: instructions, model, permission mode | `$XDG_CONFIG_HOME/botd/bots/<name>.toml` | You. |
| Soul | `bots/<name>.soul.md` | You. |
| Memory | The memory server, [botd-mem](https://github.com/odonckers/botd-mem) by default | The bot. |
| Home, where its threads run | `$XDG_DATA_HOME/botd/bots/<name>/` | botd. |
| Standing thread | Made by the server | botd. |

Before each turn in a bot's standing thread, botd builds the start of the prompt in this order: the soul, the instructions, the memory server's [priming](./specs/priming.md), then your message. After the turn, it records the turn in the bot's memory as one episode of at most 20,000 characters, which cites what the bot said it used.

Memory never holds a turn up. If the server does not answer in three seconds, the turn starts without it and the bot is told its memory could not be reached; the turn is recorded later, when the server is back, and a restart does not lose it. While the server cannot be reached, or refuses the bot's credentials, the decision queue holds one item that says so. A soul that cannot be used, because its file is too long or unreadable, leaves that turn with no soul, and the bot is told why.

## Bots working together

A bot can reach another bot only as far as its own file says, in its [`[access]` table](./configuration.md#access). Nothing is open by default: a bot with no `[access]` table cannot message, hand a task to or write another bot.

```mermaid
flowchart TD
    you([you]) --> chief
    chief -->|delegate_to| writer
    chief -->|delegate_to| editor
    writer -->|talk_to| editor
    writer -.->|escalate| chief
    chief -.->|escalate| you
```

Bots form a tree. A bot's `reports_to` names the bot above it, and a bot with none reports to you. Its manager, the bots that report to it (its reports), every bot below it (its team) and the bots with the same manager (its peers) are the groups that `talk_to` and `delegate_to` can name, and `oversee` reads as its reports or its team. botd refuses a file whose `reports_to` names no bot or closes a loop.

An agent in a bot's standing thread has four tools for this, besides `list_bots`, which shows the bots it may reach. Each is checked against the file of the bot that calls it, when the call arrives, so a change to the file applies at once, and an agent can never widen its own access.

| Tool | What it does | Needs |
| --- | --- | --- |
| `message_bot` | Puts a message in another bot's inbox. | The receiver in `talk_to`, or a reply to a message from it, or a shared task with its manager or a bot it oversees. |
| `hand_off_task` | Gives a task to another bot, which coordinates it. The outcome comes back as an inbox item. | The receiver in `delegate_to`. |
| `escalate` | Sends a question, a blocker or a result to the manager. | `escalate` is `true`, the default, and the bot has a manager. A bot that reports to you raises a decision instead. `ask_before = ["message_bot"]` holds it too. |
| `create_bot` | Writes a new bot file, never over one that exists. | `create_bots` is `"ask"` or `"yes"`. The new bot never outranks its maker. |

A bot's own thread can also open sessions, which is a command of `botd` and not a tool: `botd new --project <folder> <prompt>` opens a plain session and `botd sessions` lists them. It needs `sessions` to be `start` for the first and `manage` for the second, and `start_session` in `ask_before` holds it for your yes. With `start` the bot may also read, message and stop the sessions it opened, with `botd session show`, `send` and `stop`, and with `manage` any plain session, never a bot's standing thread or a worker. Each of the three can be held for your yes with `read_session`, `message_session` and `stop_session` in `ask_before`. The session runs in no wider a permission mode than the bot's own thread. See [Agents using `botd`](#agents-using-botd).

`escalate` and `oversee` give reach as well as their own powers: a bot may message the bot it reports to, with `escalate` on, and every bot it oversees, about a task they share, whatever its `talk_to` says. A worker thread has none of the tools: only the standing thread of a bot reaches other bots.

A refusal says which key would allow the request. It never says whether a bot exists that the caller may not reach in any way: the answer is that no bot the caller can reach has that name, the same as for a name no bot has.

## Agents using `botd`

An agent botd runs for a bot can run `botd` from its shell, and botd knows which bot is asking from the process the command runs in. It holds the request to that bot's `[access]` table, as it does a tool call. `configure` says what the bot may change, `soul` how its soul changes, and anything that widens access waits for your yes. Each agent is handed the built-in `botd` skill, built for its session when the session opens, which says what botd is, which bot it is and what it may change, and points it to `botd help --agent`, the command reference made from the CLI itself. See [Set up your bots](./setup.md) and [Changing settings](./configuration.md#access).

These rules bind botd's tools. They do not bind an agent that can write the folder the bot files are in, because botd reads such an edit as yours. Keep bots' projects and homes out of the configuration folder, and see [what the table binds](./configuration.md#access).

Every step one bot takes to reach another counts as one hop, and the count follows the work: a message from you starts at zero, the bot's message to another is step one, and what that bot does in the turn it starts is step two. The count goes through the threads a bot starts as well: a worker's result, and what a restarted thread reads of work under way, carry the count of the work, so a chain that goes through workers ends at the limit like any other. `[bots] max_hops` caps it, and a step past the cap is refused, so two bots cannot keep each other busy for ever. The refusal shows in the [decision queue](./commands.md#botd-decide), and you clear it with `botd decide <id> ok`.

Every step in such a chain names who wrote it and whom it acts for: a bot's reply to another bot's message is the bot's own, on behalf of the chain that message came through. Read it with [`botd log --from`](./commands.md#who-wrote-a-step).

`ask_before` holds a step until you say yes. The agent is told the step waits, and the [decision queue](./commands.md#botd-decide) shows the whole step: the message, the brief or the file. `botd decide <id> approve` does it, with access checked again and only if the step still reads as you read it, and anything else refuses it. That list holds an escalation to a bot too, under `message_bot`. [Agent tools](./specs/agent-tools.md#steps-that-wait-for-the-person) has the wire details.

## Tasks and threads

A task is a described chunk of work handed to one bot: a brief, a journal of what happened, and an outcome. You hand it over with [`botd run`](./commands.md#botd-run), or the bot makes one from a [captured](./commands.md#botd-capture) thought. The bot coordinates it. It can split the task into subtasks, start worker threads to do the work, and ask you for decisions.

```mermaid
stateDiagram-v2
  [*] --> queued: botd run
  queued --> working: the bot starts the turn that reads it
  working --> done: the bot reports it done
  working --> failed: the bot reports it failed, or is removed
  queued --> failed: the bot is removed
  queued --> cancelled: you cancel it
  working --> cancelled: you cancel it
```

1. **Filed.** botd records the task as `queued` and puts it in the inbox of the bot's standing thread, which keeps it, in order, until the thread is free. A restart does not lose it. Cancel the queued turn and the task is dropped.
2. **Taken.** When the thread starts the turn that carries it, the task is `working`.
3. **Worked.** The bot starts worker threads with `start_worker`, splits the task with `create_subtask`, asks you with `raise_decision`, and reports with `report_task`, all through [the agent tool endpoint](./specs/agent-tools.md). A worker thread is a plain agent thread of the task's project, with no soul and no memory, that takes its instructions from its prompt.
4. **Reported.** When a worker's turn ends, the bot is told what it said. The bot chooses what comes next, and reports the task `done` or `failed`. A task is done only when every subtask is.

A task that fails or is cancelled cancels its subtasks and stops its worker threads, and its open decisions are withdrawn. A task has at most 32 worker threads, a worker is at most 3 levels below the bot's thread, and each text an agent writes is capped, so a runaway agent cannot fill the log.

A bot may also hand a task to another bot, if its [access](./configuration.md#access) says so. The other bot coordinates it like any task, under a hand-off that records the bot and the task it came from, and the bot that handed it off reads the outcome when it ends. A task cannot be reported done while a task handed off from it is open. Failing or cancelling a task does not end the tasks it handed off, which go on until their own bot or you end them. See [bots working together](#bots-working-together).

A thread is one agent conversation. Every thread, whoever started it, runs one turn at a time.

### Task order

Tasks can come in order. A task can name other tasks of its bot that it comes after, and each link says what it waits for:

| Link | The task |
| --- | --- |
| `start_after` | starts only once the other task is done. Until then the bot can start no worker for it, or for its subtasks, and cannot hand it off. |
| `finish_after` | can be worked on at once, beside the other task, but can be reported done only once the other task is done. A stack of pull requests is the common case. |

Only `done` frees a task. When a task that others wait on ends, the bot gets a message saying which tasks can start or finish now, or which wait on a task that failed or was cancelled. botd never frees or cancels a waiting task by itself: the bot chooses, or you do. Waiting is not a phase: a waiting task stays `queued` or `working`, and `botd task` and the TUI say what it waits on. Links join tasks of one bot, never a task to its own parent or subtask, and never in a loop. A bot sets them with [`order_task`](./specs/agent-tools.md#order_task) or `after` on `create_subtask`, and you with [`botd run --after`](./commands.md#botd-run) or [`botd task --after`](./commands.md#botd-task). [The design](https://github.com/odonckers/botd/blob/main/plans/task-order.md) says why it works this way.

## Sessions

A session is one agent on one project, with no bot, task or memory. Use one for ordinary work in a folder, or for a quick question with `botd ask`. Every session is recorded, and you can come back to any of them.

## Harnesses, profiles and providers

Each bot or session runs on a harness, the program that runs an agent. The botd harness is the main one: botd runs the agent loop itself and sends model calls to a provider you choose, with your API key, so any model that can call tools works, hosted or on your own network. It can also drive any agent that speaks the open Agent Client Protocol, such as Mistral Vibe. Claude Code, Codex and pi, which bring their own loop and sign-in, are fallbacks for one person on their own machine. A profile is one setup of a harness, so a bot can run on one provider and another bot on a second.

```mermaid
flowchart LR
  bot[bot or session] --> profile[profile]
  profile --> botdh[The botd harness]
  botdh --> provider[provider: an API and your key]
  profile --> acp[ACP agent: Mistral Vibe, Goose, Gemini CLI]
  profile -.-> harness[fallback: Claude Code, Codex, pi]
```

[Harnesses](./harnesses.md) lists every harness, and the [glossary](./glossary.md) defines every word botd uses.

## Next

- [Why a daemon](./why.md): the case for agents as a service of the operating system.
- [Layers and protocols](./architecture.md): how front ends, the daemon, agents and memory connect, and the crates behind them.
- [Work with bots](./working-with-bots.md): how working with bots feels day to day.
- [Glossary](./glossary.md): every word botd gives a meaning to, defined once.
