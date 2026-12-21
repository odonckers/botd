---
title: Protocols
description: "The open protocols botd is defined by, and how to build your own front end, daemon or memory server on them that works with botd's."
---

botd is defined by open protocols, so you can build your own part of it: a front end in another language, a server that stands in for `botd`, or a memory server that replaces botd-mem. This section is for you if you are building one: it has two walkthroughs and the specifications. If you want to use botd, start at [Install botd](../install.md) instead.

You need two things from the rest of the docs. [Architecture](../concepts.md) defines bots, tasks, threads and sessions, which every protocol carries. [Layers and protocols](../architecture.md) shows where each protocol sits.

Start with [client libraries](../libraries.md) for a working example or the [component map](../architecture.md#repositories) to find the implementation.

## What you can build

| You are building | It speaks | Start with |
| --- | --- | --- |
| A front end: a GUI, an editor plugin, a launcher, a script | The [wire protocol](../specs/wire/index.md), as a client | [Write a front end](./front-end.md) |
| A daemon that botd's front ends can attach to | The [wire protocol](../specs/wire/index.md), as a server, and the [agent tool endpoint](../specs/agent-tools.md) for its agents | The [wire protocol](../specs/wire/index.md), then [Wire frames](../specs/wire/frames.md) |
| A memory server that bots remember through | [Priming](../specs/priming.md) and the [memory protocol](../specs/memory.md) | [Write a memory server](./memory-server.md) |
| A tool or agent that reads what a bot remembers | The [memory protocol](../specs/memory.md), as a client | The [memory protocol](../specs/memory.md) |

## Examples to read

- The [Raycast extension](https://github.com/odonckers/botd-raycast) is a front end written in TypeScript, outside this repository. It lists sessions as they change, starts and messages them, and answers decisions, over the local socket.
- The `botd-client` crate is the client every Rust front end uses, [botui](https://github.com/odonckers/botd-tui) and `botd`'s own commands among them, and `botd-protocol` holds the frame types and the published [JSON Schema](https://github.com/odonckers/botd/tree/main/crates/botd-protocol/schema).
- [botd-mem](https://github.com/odonckers/botd-mem) is the reference memory server, in its own repository.

## Specifications

Each protocol is specified beside the code that implements it, so you can build on it without reading that code. These pages say what any implementation must do; what botd itself does is in [Reference](../reference.md).

| Specification | Between | Version | Reference implementation |
| --- | --- | --- | --- |
| [Wire protocol](../specs/wire/index.md) | Front ends and the daemon | 1, draft | The `botd-protocol` crate |
| [Agent tool endpoint](../specs/agent-tools.md) | Agents and the daemon | Draft | The `botd-server` crate |
| [Priming](../specs/priming.md) | The daemon and a memory server | 0.6-draft | botd-mem and botd |
| [Memory protocol](../specs/memory.md) | Anyone and a memory server | 0.1, draft | botd-mem and the `botd-memory` crate |
| [Conversation files](https://github.com/odonckers/botd-loop/blob/main/docs/conversation.md) | Any program that runs botd-loop, and a person reading the file | 1, draft | The `botd-loop` crate |

Every specification is a draft until botd's first release, and can change before then. Within one version of the wire protocol, fields, frames and methods are only added, and a receiver skips what it does not know, as [Wire framing](../specs/wire/framing.md#compatibility) says. A change that another implementation could notice goes into the specification before the code. Daemon links and shared bots get specifications of their own in milestone 10; see [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status).
