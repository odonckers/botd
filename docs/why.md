---
title: Why a daemon
description: "botd runs agents as a service of the system, on inference you choose, open through published protocols, with memory owned by whoever owns the data."
---

We think AI agents will soon be as basic to a computer as files, networks and printers. Today each agent lives inside one app. Its threads, its memory and what it knows about you stay in that app, and other programs cannot reach them. We think agents should be part of the operating system instead: a service any person, program or other agent can reach, through protocols anyone can read and build on.

botd is our attempt at that service. It is a daemon, not an app, for the same reason a print spooler or a mail server is a daemon: the work belongs to the system, and many things need to share it.

## Agents belong to the system, not to an app

When an agent lives inside one app, only that app can use it. You cannot start a task in your terminal, check on it from a launcher and hand it to another agent, because each of those is a different silo with its own copy of the agent.

botd turns that around. One daemon per machine owns your bots, their tasks and their sessions, and keeps working when nothing is attached. It runs as a user service, through launchd or systemd, like any other part of the system. Front ends come and go: the [botui](https://github.com/odonckers/botd-tui) TUI, a one-line `botd ask`, the [Raycast extension](https://github.com/odonckers/botd-raycast), a script, or another agent. They all see the same bots and the same work, and several can attach at once.

## Your own inference, your own system

A service you rely on should not depend on one vendor's app. So botd runs the agent loop itself. It sends the conversation to an inference provider you choose, with your own API key, runs the tools the model asks for, and asks you before it acts. The provider can be Mistral, Fireworks AI, any OpenAI-compatible API, or a model on a server in your own house. Changing it is one line of config, and your bots, their memory and their history stay where they are.

That is what makes botd a system you can own rather than a front end to someone else's. Every request the loop sends is to a `base_url` you wrote. Every tool call is in a log you can read. The loop is small and open, and it is becoming a library, [botd-loop](https://github.com/odonckers/botd-loop), that any program can use.

botd can also drive any agent that speaks the open [Agent Client Protocol](https://agentclientprotocol.com), such as Mistral Vibe, Gemini CLI or Goose. It reaches them only through the protocol, so you can swap one for another. Claude Code and Codex do not speak ACP, so botd falls back to driving them through their own protocols, on their vendor's sign-in. A plan login serves only the person who signed in, so we suggest them for one person on their own machine. [Harnesses](./harnesses.md) has all three.

Why keep a loop of our own, when an ACP agent can run the turn? Because three promises need botd to own it: a phone app can link the loop and run it inside the app, botd can ask before every tool call, and the log holds every step. botd-loop stays a plain loop so it stays easy to trust, and every harness, ours or not, reaches botd's data and tools the same way, through its MCP endpoint. [Why botd keeps its own loop](./harnesses.md#why-botd-keeps-its-own-loop) says more.

## Where this leads: bots you can trust at home

The test we hold botd to is a family's bots on the home NAS. One keeps the household budget. The kids can ask it how much is left for the month, and it answers within the rules you set. You can let it near your finances because you hold every part: the machine it runs on, the inference account, the file that says what it may do and who may ask it, and a record of everything it did.

None of that needs a new idea. It needs the pieces a careful system already has: a service you run, a provider you chose, permissions written down, gates that wait for you, and logs. [Bots for a household](./household.md) shows the setup and says which parts work today.

## Open protocols and open endpoints

A service is only as open as the way in. Every line between two parts of botd is a published specification or a plain command:

- The [wire protocol](./specs/wire/index.md) is how front ends talk to the daemon. Anyone can write a new front end, or a new daemon that the existing front ends can attach to.
- [Priming](./specs/priming.md) and the [memory protocol](./specs/memory.md) are how bots reach their memory, and how any other client reads and fixes it.
- The [agent tool endpoint](./specs/agent-tools.md) is how agents call back into the daemon.

These specifications live in this repository, beside the code that implements them. A change that a front end or another server could notice goes into the specification first. [Layers and protocols](./architecture.md) draws each part and the protocol between them.

## Memory belongs to whoever owns the data

An agent's memory is often the most personal thing about it: what you asked, what it learned about you, what your team decided. It should not be locked inside the product that wrote it.

In botd, memory is its own service, reached only through the open memory protocol:

- **You can read it.** [botd-mem](https://github.com/odonckers/botd-mem), the memory server botd uses by default, keeps each memory as a plain Markdown file under `$XDG_DATA_HOME/botd-mem/minds/`. Open it in any editor, search it with `grep`, or back it up with the rest of your files.
- **Anyone you allow can use it.** Any program that speaks the memory protocol, not only botd, can list, search, edit, pin and forget memories, with a token for each agent.
- **You can take it with you.** Export a mind, import it elsewhere, or swap botd-mem for another memory server by changing one line of config. botd keeps working, because it knows memory only through the protocol.
- **An organization keeps its own.** A team runs its own daemon and memory server, so the memory of shared bots stays with the team that owns the data, not with a vendor and not on one person's laptop. See [Working across machines](https://github.com/odonckers/botd/blob/main/plans/machines.md).

[botd-mem](https://github.com/odonckers/botd-mem) is the server botd uses by default, and [`botd memory`](./commands.md#botd-memory) how to see or fix what a bot remembers.

## What this asks of botd

Treating agents as part of the system shapes how botd is built:

- **Nothing hidden.** Every setting is in a TOML file you can read, every process is one you can see with `botd status`, and nothing runs that you did not set up.
- **Nothing phones home.** No telemetry. Data leaves your machine only where you send it.
- **Standard places.** Config, data and state live in the XDG directories under `botd`, where other tools expect to find them.
- **Your inference.** botd calls the provider you configure, with your key. It does not resell a model, and it never routes another person's work through your plan login.
- **Terminal first.** A focused TUI, botui, with vim motions, and mouse and tap everywhere. No browser, no Electron, no Node.
- **Not only for code.** A bot can take on any project in any folder. Git features turn on only where Git is.

## Where it stands

botd is early. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today, and the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md) has the order of the rest.
