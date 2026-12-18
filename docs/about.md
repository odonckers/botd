---
title: About botd
description: "What botd is for: a backing daemon that runs bots, tasks and sessions on top of the coding agents you already use, for anyone to attach to."
---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. The daemon, `botd`, runs on your machine and keeps working when nothing is attached. The `bot` command attaches to it from any terminal.

botd is a daemon because we think agents should be part of the operating system, not shut inside one app: a service anyone can reach through open protocols, with memory owned by the people or the organization whose data it is. [Why botd is a daemon](./why.md) makes the case.

## Goals

- **Always running.** One daemon owns your bots, tasks and sessions, and keeps working when nothing is attached.
- **Agents as a service of the system.** Any person, program or agent can reach your bots, not only the app that started them.
- **Memory you own.** Memory comes from botmemd, a small memory server that ships with botd, as plain files you can read, move and back up. Any server that speaks the open [Priming](./memory/priming.md) standard can replace it.
- **Open protocols.** The protocols between the daemon, its front ends and its agents are published specifications. Anyone can write another front end, or another daemon.
- **Terminal first.** A focused TUI with vim motions, mouse and tap everywhere. No browser, no Electron, no Node.
- **Your subscriptions.** botd drives the agents you are already signed in to, starting with Claude Code and Codex.
- **Nothing phones home.** No telemetry.
- **Standard locations.** Config, data and state live in XDG directories under `botd`. See [Configuration](./configuration.md).

## The parts

[How botd fits together](./architecture.md) draws these parts and the protocols between them.

- **The daemon.** `botd` runs as a user service (launchd or systemd). It owns every bot, task, thread and session.
- **Bots.** A bot is a named, long-lived agent with a memory of its own. You chat with it in its standing thread, and you hand it tasks. Your first bot, `chief`, comes with botd, and sets up the rest with you. See [Set up botd](./setup.md).
- **Tasks.** A task is a described chunk of work. The bot it is handed to coordinates it and starts as many threads as it needs.
- **Sessions.** A plain session is one agent on one project, with no bot or task.
- **The TUI.** It shows one bot or session at a time, with its conversation in the middle and its tasks on the right. A picker floats over the middle to switch, and [its keys](./keys.md) are vim's, with ^x to move between panes. It works beside the [terminal tools](./tools.md) you already use for diffs, Git and Markdown.
- **The protocols.** The [wire protocol](./protocol/index.md) connects the daemon to its front ends. The agent tool endpoint, which connects the daemon to its agents, is still being written.

## License

MIT. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](./brand.md) has the botd mark and how to use it.
