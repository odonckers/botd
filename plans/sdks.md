---
title: Client packages
description: "Packages that make a botd front end or a memory server a few lines of code, in Rust, TypeScript, Python and Go, with the TUI built on the Rust one."
---

> **Being built.** This page describes the packages as they will work. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today.

Anyone can write a front end or a memory server for botd today, from the [wire protocol](../docs/specs/wire/index.md) and the [memory protocol](../docs/specs/memory.md) alone. [Write a front end](../docs/protocols/front-end.md) does it in under 100 lines of Python. But each new program redoes the same work: framing, the hello, command ids, heartbeats, reconnecting, and folding a snapshot and its events into a view that stays right. These packages do that work once, in each language, so a front end or a memory server is only the part that is new.

## Two packages, one shape

Each language gets two packages:

- **The client**, for front ends. It connects to a daemon, keeps live views of what the daemon holds, and sends commands.
- **The memory server**, for memory servers. It serves the memory protocol and hands your code each call.

The two read the same in every language. Names follow each language's habits, and nothing else changes.

```mermaid
flowchart LR
  subgraph fe["Front ends"]
    tui["bot, the TUI"]
    raycast["Raycast"]
    yours["your app"]
  end
  subgraph pkgs["Client packages"]
    rs["Rust: botd-client"]
    ts["TypeScript"]
    py["Python"]
    go["Go"]
  end
  botd["botd"]
  subgraph mem["Memory servers"]
    botmemd["botmemd"]
    other["yours"]
  end
  tui --> rs
  raycast --> ts
  yours --> py
  rs & ts & py & go -- "wire protocol" --> botd
  botd -- "memory protocol" --> botmemd & other
```

## The client

```python
import botd

client = botd.connect()                  # the default host from config.toml
task = client.submit_task(prompt="Tidy the README.", project=".")
for t in client.shell().changes(task):   # a live view, kept in step
    print(t.phase, t.doing)
```

What every client package does:

- **Connects by route.** A route is how the bytes get there: the local socket, a command such as `ssh nas bot bridge` whose input and output become the connection, or later a paired TLS connection. Routes come from `[hosts]` in `config.toml`, the same table `bot` reads, so a front end reaches the same daemons `bot` does, on this machine or across a tailnet.
- **Types every frame.** Requests, responses, snapshots and changes are generated from botd's published JSON Schema, so a package cannot drift from the protocol it claims.
- **Keeps views.** A subscription to the shell or to one thread is a view: the snapshot folded with every later event in order. On a gap, a resync or a new log the package takes a fresh snapshot. While the connection is down the view stays readable and says it is stale.
- **Sends commands safely.** Each command gets a version 7 command id. A command whose answer was lost with the connection reports that its outcome is unknown, and is retried with the same id, so it never runs twice.
- **Answers heartbeats and reconnects.** Backoff is capped and jittered, and every open view resubscribes from its cursor.

What no client package does:

- **Start anything you did not ask for.** A package opens one connection and runs no process of its own. A bridge route runs the command you wrote in `config.toml` and nothing else. Starting the daemon when none answers is an option you turn on, as `bot` does through `autostart`, and is off by default in every package.
- **Read anything but the wire.** A package never opens botd's database, its files or a harness. A front end on another machine has no other path, so one on this machine gets none either.

The TUI and `bot` are built on the Rust client, `botd-client`, and use nothing else to reach the daemon. Whatever they can do, a front end in any language can do too.

## The memory server

```python
import botd.memory

class Notes(botd.memory.Server):
    def prime(self, agent, request):
        return botd.memory.Priming(recent=self.recent(agent), cued=self.search(request.event))

    def remember(self, agent, episode):
        return self.save(agent, episode)

botd.memory.serve(Notes(), socket="~/.local/state/mymemory.sock")
```

What every memory server package does:

- **Serves the transport.** An owner-only Unix socket, or TCP on loopback with a bearer token per bot, as [Transport](../docs/specs/memory.md#transport) says. It reads the `Memory-Agent` header or the token and hands your code the bot it is for.
- **Answers capabilities for you.** `GET /v1/capabilities` lists the calls your code implements. `prime` and `remember` are required. Leave out a curation call, and the package answers `501` for it.
- **Fills in the bookkeeping.** Your code returns the memories for each layer. The package adds the decision id, the context hash, the token estimate and what it left out to stay in budget.
- **Checks what comes in and goes out.** Requests are parsed against the schema before your code sees them, and a priming answer that breaks [Priming's promises](../docs/specs/priming.md#promises) is an error in your logs, not a bad turn for the bot.
- **Writes errors the protocol's way**, as [Errors](../docs/specs/memory.md#errors) says.

botmemd is built on the Rust package, `botd-memory-server`.

## Checking a package

One set of checks covers every package, so a package in a fifth language can prove itself the same way:

- **Clients** run their tests against a real `botd`, built from the commit whose schema they were generated from, as the Raycast extension already does.
- **Memory servers** are checked by `bot memory check <server>`, which sends every call the server lists, with good and bad input, and reports each rule it breaks. The same command checks botmemd in botd's own tests.

## Where they live

| Language | Client | Memory server | Repository |
| --- | --- | --- | --- |
| Rust | `botd-client` | `botd-memory-server` | `odonckers/botd` |
| TypeScript | `@botd/client` | `@botd/memory-server` | `odonckers/botd-sdk` |
| Python | `botd` | `botd.memory` | `odonckers/botd-sdk` |
| Go | `github.com/odonckers/botd-sdk/go/client` | `github.com/odonckers/botd-sdk/go/memory` | `odonckers/botd-sdk` |

botd is Rust only, so the other languages live together in `odonckers/botd-sdk`, one folder each, pinned to one botd commit. Moving the pin regenerates the types in every language at once. The Raycast extension moves onto the TypeScript client.

Rust, TypeScript, Python and Go come first because they cover the front ends people build most: terminal tools, desktop and web apps, scripts and services. Swift comes next, for an iPhone app that reaches your daemons and runs [Bitloop](./bitloop.md) for quick chats. Kotlin can follow for Android.

## In what order

1. The Rust client connects by route, with `bot bridge`, so the TUI reaches a daemon over SSH or Tailscale SSH.
2. `botd-memory-server`, with botmemd moved onto it, and `bot memory check`.
3. `odonckers/botd-sdk` with the TypeScript client, then the Raycast extension on it.
4. Python, then Go, each with both packages.
5. Paired TLS routes in every package, once the daemon listens on TCP in [milestone 7](https://github.com/odonckers/botd/blob/main/ROADMAP.md#milestones).
