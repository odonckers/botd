---
title: Build on botd
description: "Write your own front end, daemon or memory server that works with botd's, from the open protocols botd is defined by."
---

botd is defined by open protocols, so you can build your own part of it: a front end in another language, a server that stands in for `botd`, or a memory server that replaces botmemd. This section is for you if you are building one. If you want to use botd, start at [Install](../install.md) instead.

You need two things from the rest of the docs. [Concepts](../concepts.md) defines bots, tasks, threads and sessions, which every protocol carries. [How botd fits together](../architecture.md) shows where each protocol sits.

## What you can build

| You are building | It speaks | Start with |
| --- | --- | --- |
| A front end: a GUI, an editor plugin, a launcher, a script | The [wire protocol](../specs/wire/index.md), as a client | [Write a front end](./front-end.md) |
| A daemon that botd's front ends can attach to | The [wire protocol](../specs/wire/index.md), as a server, and the [agent tool endpoint](../specs/agent-tools.md) for its agents | The [wire protocol](../specs/wire/index.md), then [Frames](../specs/wire/frames.md) |
| A memory server that bots remember through | [Priming](../specs/priming.md) and the [memory protocol](../specs/memory.md) | [Write a memory server](./memory-server.md) |
| A tool or agent that reads what a bot remembers | The [memory protocol](../specs/memory.md), as a client | The [memory protocol](../specs/memory.md) |

## Examples to read

- The [Raycast extension](https://github.com/odonckers/botd-raycast) is a front end written in TypeScript, outside this repository. It lists sessions as they change, starts and messages them, and answers decisions, over the local socket.
- The `botd-client` crate is the client every part of `bot` uses, and `botd-protocol` holds the frame types and the published [JSON Schema](https://github.com/odonckers/botd/tree/main/crates/botd-protocol/schema).
- [botmemd](../botmemd.md) is the reference memory server.

## How the specifications change

Every specification is a draft until botd's first release, and can change before then. Within one version of the wire protocol, fields, frames and methods are only added, and a receiver skips what it does not know, as [Framing](../specs/wire/framing.md#compatibility) says. A change that another implementation could notice goes into the specification before the code. [Specifications](../specs/index.md) lists each one with its version.
