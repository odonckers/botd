---
title: Concepts
description: "The few things botd is made of: the daemon, bots, tasks, threads and sessions, the front ends that attach, and the words the rest of the docs use for them."
---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. This page names the parts you meet in every other page and says how they relate. Read it once before the guides, or come back to the [glossary](#glossary) when a word is new.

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

`botd` runs in the background on your machine as a user service, through launchd or systemd. It owns every bot, task, thread and session, and keeps working when nothing is attached. Everything it does is a step in the [activity log](./log.md).

## Front ends

A front end is anything that attaches to the daemon to show its work and send it requests. `bot` is the front end botd ships: with no command it opens the TUI, and its commands, such as `bot run` and `bot ask`, work from any shell. The [Raycast extension](https://github.com/odonckers/botd-raycast) is another. Front ends keep no state of their own, so you can close one and nothing stops, and several can attach at once. They all speak the [wire protocol](./specs/wire/index.md).

## Bots

A bot is a named agent that remembers. You declare it in a bot file, give it a [soul](./souls.md) that says who it is, and talk to it in its standing thread, a conversation that never ends. Before every turn, botd asks the [memory server](./memory.md) what the bot should have in mind. The first time botd starts, it writes one bot, `chief`, and `bot` opens it. [Talk to and change a bot](./bots.md) has the steps.

## Tasks and threads

A task is a described chunk of work handed to one bot: a brief, a journal of what happened, and an outcome. The bot coordinates it. It can split the task into subtasks, start worker threads to do the work, and ask you for decisions. A worker thread is a plain agent with no soul and no memory, which takes its instructions from the bot. [Hand work to a bot](./tasks.md) has the steps.

A thread is one agent conversation. Every thread, whoever started it, runs one turn at a time.

## Sessions

A session is one agent on one project, with no bot, task or memory. Use one for ordinary work in a folder, or for a quick question with `bot ask`. Every session is recorded, and you can come back to any of them.

## Providers

A provider is where a thread's model comes from. botd drives the agents you are already signed in to, Claude Code first, and does not resell a model. [Providers](./providers.md) lists the ways botd reaches a model.

## Glossary

| Term | Meaning |
| --- | --- |
| activity log | Every step botd took: prompts, replies, tool calls, waits and decisions, in PostgreSQL. See [Read the activity log](./log.md). |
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
| memory server | The service a bot remembers through, botmemd unless you name another. See [Manage a bot's memory](./memory.md). |
| priming | What a bot reads from its memory before each turn. See [Priming](./specs/priming.md). |
| profile | A named preset for threads: model, instructions, permission mode and tools. See [Configuration](./configuration.md#profile-files). |
| project | A folder where work happens: a repository, a folder of notes, anything. |
| provider instance | One account on one provider, set as `[providers.<instance>]`. See [Providers](./providers.md). |
| session | One agent on one project, with no bot, task or memory. |
| soul | A bot's voice, values and limits, in a Markdown file beside its bot file. See [Give a bot a soul](./souls.md). |
| standing thread | The one thread where you talk to a bot. It keeps its history across restarts. |
| subtask | A task under another task. A task is done only when its subtasks are. |
| task | A described chunk of work owned by one bot. |
| thread | One agent conversation, which runs one turn at a time. |
| turn | One message to an agent and everything it does until it answers. |
| worker thread | A thread a bot starts for a task. It has no soul and no memory. |

## Next

- [Why botd is a daemon](./why.md): the case for agents as a service of the operating system.
- [Layers and protocols](./architecture.md): how front ends, the daemon, agents and memory connect, and the crates behind them.
- [A day with botd](./workflows/index.md): how working with bots feels day to day.
