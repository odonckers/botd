---
title: Concepts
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

- [Why botd is a daemon](./why.md): the case for agents as a service of the operating system.
- [Layers and protocols](./architecture.md): how front ends, the daemon, agents and memory connect, and the crates behind them.
- [Working with bots](./working-with-bots.md): how working with bots feels day to day.
