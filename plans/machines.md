---
title: Working across machines
description: "Run botd on more than one machine: a bot on an always-on home server, front ends on every device, and later bots a whole team shares."
---

A daemon on your laptop sleeps when the lid closes. A daemon on a home server or a NAS does not, so its bots keep working through the night. botd is built for both: every front end can attach to any daemon it is allowed into, and daemons can be linked so their bots work together.

> **Partly built.** Both routes work today: `bot --host nas` reaches a daemon over SSH, as [`bot bridge`](../docs/commands.md#bot-bridge) says, or over paired TCP with TLS, as [`bot pair`](../docs/commands.md#bot-pair) says. Linked daemons and shared bots come in milestone 10. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## A laptop and a home server

```mermaid
flowchart LR
  subgraph laptop["Your laptop"]
    tui["bot, in a terminal"]
    mac["botd"]
    macbots["chief and writer"]
    macmem[("botmemd")]
    mac --- macbots
    mac --- macmem
  end

  subgraph nas["Home server"]
    nasd["botd"]
    nasbots["scout, always on"]
    nasmem[("botmemd")]
    nasd --- nasbots
    nasd --- nasmem
  end

  phone["an app on a phone"]

  tui -- "local socket" --> mac
  tui -- "ssh nas bot bridge, or TLS over your tailnet" --> nasd
  phone -- "paired TLS over your tailnet" --> nasd
  mac <-. "daemon link: messages and hand-offs" .-> nasd
```

- **Each daemon owns its own bots.** A bot's turns, memory and activity log stay on the daemon that runs it. Your laptop's chief and the server's scout are two bots on two daemons.
- **Front ends attach to either.** `bot` reaches the laptop's daemon through its local socket, and the server's through SSH or a paired TLS connection. The picker can show both.
- **Linked daemons pass work along.** Once the two are linked, chief can hand a long job to scout and get the outcome back, as each bot's `[access]` allows.

## Reaching the server

Every route is a byte stream, so botd needs no network setup of its own. Add the server once, as a host:

```toml
# ~/.config/botd/config.toml on the laptop
[hosts.nas]
routes = [
  { kind = "bridge", command = ["ssh", "nas", "bot", "bridge"] },
  { kind = "tcp", address = "nas.tailnet.ts.net:7443" },
]
```

`bot` tries the routes in order. The bridge runs `bot bridge` on the server over your existing SSH and copies bytes to its local socket. The TCP route needs pairing first: run `bot pair` on the server, then `bot host add` with the code on the laptop. botd pins the server's certificate and keeps a device token, so it does not rely on Tailscale or your LAN being set up right. [`[hosts.<name>]`](../docs/configuration.md#hostsname) lists every key.

## Who sent what

When work crosses daemons, every message keeps its origin: who wrote it, how it came in, and whom it acts for.

```mermaid
sequenceDiagram
  actor Owen as owen@laptop
  participant Chief as chief@laptop
  participant Scout as scout@nas
  Owen->>Chief: "watch the nightly build and fix what breaks"
  Note right of Owen: typed by owen, on the laptop
  Chief->>Scout: hand off the task
  Note right of Chief: written by chief, on behalf of owen
  Scout-->>Chief: outcome: two fixes, one pull request
  Chief-->>Owen: summary, and a decision to merge
```

Each person and bot has one address, `name@daemon`, backed by that daemon's own key. The activity log stores the author, the route and the chain behind each message, so `bot log --from owen@laptop` works, and you can always tell what you typed from what a bot wrote for you.

## Bots a team shares

Later, a team runs a daemon of its own, with bots everyone can message and threads everyone can follow from the front end they like.

```mermaid
flowchart TB
  subgraph team["Team daemon"]
    support["support"]
    release["release"]
    shared[("memory server for many readers")]
  end
  a["Ana, in the TUI"] --> support
  b["Ben, in a GUI"] --> support
  c["your chief, through a daemon link"] --> release
  support --- shared
  release --- shared
```

- **Members, not guests.** A shared daemon has members, each with their own devices. A bot file says which members may message it, read its threads, hand it tasks and answer its decisions.
- **One thread, many front ends.** Everyone subscribed to a shared bot's thread sees the same messages with the same authors as they arrive. Each member has a direct chat with the bot, and several members can share a group chat with it, as [Talking to a bot together](./chats.md) plans.
- **The team's account.** A shared daemon runs its bots on an API key or a cloud account the team holds. botd refuses to run a shared bot on one person's plan login.

[Layers and protocols](../docs/architecture.md) shows the protocols each of these steps uses.
