---
title: Why botd is a daemon
description: "botd runs agents as a service of the operating system, open to anyone through published protocols, with memory owned by the people whose data it is."
---

We think AI agents will soon be as basic to a computer as files, networks and printers. Today each agent lives inside one app. Its threads, its memory and what it knows about you stay in that app, and other programs cannot reach them. We think agents should be part of the operating system instead: a service any person, program or other agent can reach, through protocols anyone can read and build on.

botd is our attempt at that service. It is a daemon, not an app, for the same reason a print spooler or a mail server is a daemon: the work belongs to the system, and many things need to share it.

## Agents belong to the system, not to an app

When an agent lives inside one app, only that app can use it. You cannot start a task in your terminal, check on it from a launcher and hand it to another agent, because each of those is a different silo with its own copy of the agent.

botd turns that around. One daemon per machine owns your bots, their tasks and their sessions, and keeps working when nothing is attached. It runs as a user service, through launchd or systemd, like any other part of the system. Front ends come and go: the `bot` TUI, a one-line `bot ask`, the [Raycast extension](https://github.com/odonckers/botd-raycast), a script, or another agent. They all see the same bots and the same work, and several can attach at once.

The agents themselves are the ones you already use, Claude Code first and Codex next. botd does not replace them. It gives them a home that outlasts any one window.

## Open protocols and open endpoints

A service is only as open as the way in. Every line between two parts of botd is a published specification or a plain command:

- The [wire protocol](./specs/wire/index.md) is how front ends talk to the daemon. Anyone can write a new front end, or a new daemon that the existing front ends can attach to.
- [Priming](./specs/priming.md) and the [memory protocol](./specs/memory.md) are how bots reach their memory, and how any other client reads and fixes it.
- The [agent tool endpoint](./specs/agent-tools.md) is how agents call back into the daemon.

These specifications live in this repository, beside the code that implements them. A change that a front end or another server could notice goes into the specification first. [Layers and protocols](./architecture.md) draws each part and the protocol between them.

## Memory belongs to whoever owns the data

An agent's memory is often the most personal thing about it: what you asked, what it learned about you, what your team decided. It should not be locked inside the product that wrote it.

In botd, memory is its own service, reached only through the open memory protocol:

- **You can read it.** botmemd, the memory server that ships with botd, keeps each memory as a plain Markdown file under `$XDG_DATA_HOME/botd/memory/`. Open it in any editor, search it with `grep`, or back it up with the rest of your files.
- **Anyone you allow can use it.** Any program that speaks the memory protocol, not only botd, can list, search, edit, pin and forget memories, with a token for each agent.
- **You can take it with you.** Export a mind, import it elsewhere, or swap botmemd for another memory server by changing one line of config. botd keeps working, because it knows memory only through the protocol.
- **An organization keeps its own.** A team runs its own daemon and memory server, so the memory of shared bots stays with the team that owns the data, not with a vendor and not on one person's laptop. See [Working across machines](https://github.com/odonckers/botd/blob/main/plans/machines.md).

[Bot memory](./botmemd.md) covers the server botd ships, and [`bot memory`](./commands.md#bot-memory) how to see or fix what a bot remembers.

## What this asks of botd

Treating agents as part of the system shapes how botd is built:

- **Nothing hidden.** Every setting is in a TOML file you can read, every process is one you can see with `botd status`, and nothing runs that you did not set up.
- **Nothing phones home.** No telemetry. Data leaves your machine only where you send it.
- **Standard places.** Config, data and state live in the XDG directories under `botd`, where other tools expect to find them.
- **Your accounts.** botd drives the agents you are already signed in to. It does not resell a model.
- **Terminal first.** A focused TUI with vim motions, and mouse and tap everywhere. No browser, no Electron, no Node.
- **Not only for code.** A bot can take on any project in any folder. Git features turn on only where Git is.

## Where it stands

botd is early. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today, and the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md) has the order of the rest.
