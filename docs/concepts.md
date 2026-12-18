---
title: Architecture
description: "The few things botd is made of: the daemon, bots, tasks, threads and sessions, the front ends that attach, and the words the rest of the docs use for them."
---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. This page names the parts you meet in every other page and says how they relate. Read it once before you start, or come back to the [glossary](#glossary) when a word is new.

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

`botd` runs in the background on your machine as a user service, through launchd or systemd. It owns every bot, task, thread and session, and keeps working when nothing is attached. Everything it does is a step in the [activity log](./commands.md#bot-log).

## Front ends

A front end is anything that attaches to the daemon to show its work and send it requests. `bot` is the front end botd ships: with no command it opens the TUI, and its commands, such as `bot run` and `bot ask`, work from any shell. The [Raycast extension](https://github.com/odonckers/botd-raycast) is another. Front ends keep no state of their own, so you can close one and nothing stops, and several can attach at once. They all speak the [wire protocol](./specs/wire/index.md).

## Bots

A bot is a named agent that remembers. You declare it in a [bot file](./configuration.md#bot-files), give it a [soul](./souls.md) that says who it is, and talk to it in its standing thread, a conversation that never ends. The first time botd starts, it writes one bot, `chief`, and `bot` opens it. [`bot attach`](./commands.md#bot-attach) opens any other.

| Part | Where it lives | Who owns it |
| --- | --- | --- |
| Declaration: instructions, model, permission mode | `$XDG_CONFIG_HOME/botd/bots/<name>.toml` | You. |
| Soul | `bots/<name>.soul.md` | You. |
| Memory | The memory server, [botmemd](./botmemd.md) by default | The bot. |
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

`escalate` and `oversee` give reach as well as their own powers: a bot may message the bot it reports to, with `escalate` on, and every bot it oversees, about a task they share, whatever its `talk_to` says. A worker thread has none of the tools: only the standing thread of a bot reaches other bots.

A refusal says which key would allow the request. It never says whether a bot exists that the caller may not reach in any way: the answer is that no bot the caller can reach has that name, the same as for a name no bot has.

## Agents using `bot`

An agent botd runs for a bot can run `bot` from its shell, and botd knows which bot is asking from the process the command runs in. It holds the request to that bot's `[access]` table, as it does a tool call. `configure` says what the bot may change, `soul` how its soul changes, and anything that widens access waits for your yes. Each agent is handed the built-in `botd` skill, built for its session when the session opens, which says what botd is, which bot it is and what it may change, and points it to `bot help --agent`, the command reference made from the CLI itself. See [Set up your bots](./setup.md) and [Changing settings](./configuration.md#access).

These rules bind botd's tools. They do not bind an agent that can write the folder the bot files are in, because botd reads such an edit as yours. Keep bots' projects and homes out of the configuration folder, and see [what the table binds](./configuration.md#access).

Every step one bot takes to reach another counts as one hop, and the count follows the work: a message from you starts at zero, the bot's message to another is step one, and what that bot does in the turn it starts is step two. The count goes through the threads a bot starts as well: a worker's result, and what a restarted thread reads of work under way, carry the count of the work, so a chain that goes through workers ends at the limit like any other. `[bots] max_hops` caps it, and a step past the cap is refused, so two bots cannot keep each other busy for ever. The refusal shows in the [decision queue](./commands.md#bot-decide), and you clear it with `bot decide <id> ok`.

Every step in such a chain names who wrote it and whom it acts for: a bot's reply to another bot's message is the bot's own, on behalf of the chain that message came through. Read it with [`bot log --from`](./commands.md#who-wrote-a-step).

`ask_before` holds a step until you say yes. The agent is told the step waits, and the [decision queue](./commands.md#bot-decide) shows the whole step: the message, the brief or the file. `bot decide <id> approve` does it, with access checked again and only if the step still reads as you read it, and anything else refuses it. That list holds an escalation to a bot too, under `message_bot`. [Agent tools](./specs/agent-tools.md#steps-that-wait-for-the-person) has the wire details.

## Tasks and threads

A task is a described chunk of work handed to one bot: a brief, a journal of what happened, and an outcome. You hand it over with [`bot run`](./commands.md#bot-run), or the bot makes one from a [captured](./commands.md#bot-capture) thought. The bot coordinates it. It can split the task into subtasks, start worker threads to do the work, and ask you for decisions.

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

1. **Filed.** botd records the task as `queued` and puts it in the inbox of the bot's standing thread, which keeps it, in order, until the thread is free. A restart does not lose it. Cancel the queued turn and the task is dropped.
2. **Taken.** When the thread starts the turn that carries it, the task is `working`.
3. **Worked.** The bot starts worker threads with `start_worker`, splits the task with `create_subtask`, asks you with `raise_decision`, and reports with `report_task`, all through [the agent tool endpoint](./specs/agent-tools.md). A worker thread is a plain agent thread of the task's project, with no soul and no memory, that takes its instructions from its prompt.
4. **Reported.** When a worker's turn ends, the bot is told what it said. The bot decides what comes next, and reports the task `done` or `failed`. A task is done only when every subtask is.

A task that fails or is cancelled cancels its subtasks and stops its worker threads, and its open decisions are withdrawn. A task has at most 32 worker threads, a worker is at most 3 levels below the bot's thread, and each text an agent writes is capped, so a runaway agent cannot fill the log.

A bot may also hand a task to another bot, if its [access](./configuration.md#access) says so. The other bot coordinates it like any task, under a hand-off that records the bot and the task it came from, and the bot that handed it off reads the outcome when it ends. A task cannot be reported done while a task handed off from it is open. Failing or cancelling a task does not end the tasks it handed off, which go on until their own bot or you end them. See [bots working together](#bots-working-together).

A thread is one agent conversation. Every thread, whoever started it, runs one turn at a time.

## Sessions

A session is one agent on one project, with no bot, task or memory. Use one for ordinary work in a folder, or for a quick question with `bot ask`. Every session is recorded, and you can come back to any of them.

## Providers

A provider is where a thread's model comes from. botd drives the agents you are already signed in to, Claude Code first, and does not resell a model. [Providers](./providers.md) lists the ways botd reaches a model.

## Glossary

| Term | Meaning |
| --- | --- |
| activity log | Every step botd took: prompts, replies, tool calls, waits and decisions, in PostgreSQL. See [`bot log`](./commands.md#bot-log). |
| agent | The program that does a thread's thinking and work, such as Claude Code. botd drives it and never replaces it. |
| address | The name of a person or a bot, as `name@daemon`, such as `chief@home-mac`. Every message, event and step names its author by one. See [Who wrote a step](./commands.md#who-wrote-a-step). |
| agent tool endpoint | How an agent in a bot's thread calls back into botd. See [Agent tool endpoint](./specs/agent-tools.md). |
| bot | A named agent with a soul and a memory, declared in a bot file. |
| bot file | `$XDG_CONFIG_HOME/botd/bots/<name>.toml`, the file that declares a bot. See [Configuration](./configuration.md#bot-files). |
| botmemd | The memory server that ships with botd. See [botmemd](./botmemd.md). |
| capture | A thought you hand a bot with `bot capture`. The bot files it as a note, a subtask or a task. |
| chief | The bot botd writes on its first start, and the default bot. |
| daemon | `botd`, the long-lived process that owns all the work. |
| decision | A question that waits on you, from an agent or a provider, in the decision queue. Answer with `bot decide`. |
| front end | Any program that attaches to the daemon, such as `bot` or the Raycast extension. |
| memory server | The service a bot remembers through, botmemd unless you name another. See [Bot memory](./botmemd.md). |
| origin | Who wrote an event or a step (its author's address), how it came in, and whom it acts for. botd fills it in, and a client or an agent cannot set it. See [Who wrote a step](./commands.md#who-wrote-a-step). |
| priming | What a bot reads from its memory before each turn. See [Priming](./specs/priming.md). |
| profile | A named preset for threads: model, instructions, permission mode and tools. See [Configuration](./configuration.md#profile-files). |
| project | A folder where work happens: a repository, a folder of notes, anything. |
| provider instance | One account on one provider, set as `[providers.<instance>]`. See [Providers](./providers.md). |
| session | One agent on one project, with no bot, task or memory. |
| soul | A bot's voice, values and limits, in a Markdown file beside its bot file. See [Souls](./souls.md). |
| standing thread | The one thread where you talk to a bot. It keeps its history across restarts. |
| subtask | A task under another task. A task is done only when its subtasks are. |
| task | A described chunk of work owned by one bot. |
| thread | One agent conversation, which runs one turn at a time. |
| turn | One message to an agent and everything it does until it answers. |
| worker thread | A thread a bot starts for a task. It has no soul and no memory. |

## Next

- [Why a daemon](./why.md): the case for agents as a service of the operating system.
- [Layers and protocols](./architecture.md): how front ends, the daemon, agents and memory connect, and the crates behind them.
- [Work with bots](./working-with-bots.md): how working with bots feels day to day.
