---
title: Ecosystem
description: Follow a request from Pulse through botlib to botd. See where the harness, memory service and open protocols fit.
---

[Try Pulse](./clients.md#try-pulse) to see a request in a terminal, or [write a client](./protocols/index.md) that displays the same request. The [project status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) distinguishes released commands, Blood previews and planned work.

## Clients

[Pulse](https://github.com/odonckers/pulse) draws the conversation and reads your keys. [Oxi](https://github.com/odonckers/oxi) is the project for native Blood clients on desktop and iOS. The existing Rune desktop preview keeps its name.

When you answer a request in Pulse, three layers handle it.

1. The shared client in [botlib](https://github.com/odonckers/botlib/tree/main/blood) tracks the pending request. It rebuilds the thread after a gap or reconnect.
2. The independent SDK encodes the answer as a [Wire](./specs/wire/index.md) frame. Pulse sends it through a [trusted bridge](./commands.md#botd-bridge).
3. **botd** checks access and whether the request is still open. Only the daemon commits the decision, schedules work and records the result. Other clients learn what happened from daemon events.

A new client can use a [library](./libraries.md) or implement Wire directly. Keep credentials and TLS in the trusted transport.

## Harnesses

The daemon supervises the [harness](./harnesses.md) that runs a model turn. [Heme](https://github.com/odonckers/heme) ports the runner from the [OpenCode fork](https://github.com/odonckers/opencode) to Blood. Its reference is OpenCode’s behavior, including tool calls, retries and cancellation. A synthetic ACP peer can test the connection without establishing runner parity.

## Memory

In the Blood design, [memlib](https://github.com/odonckers/memlib/tree/main/blood) is the client SDK. [memd](https://github.com/odonckers/memd/tree/main/blood) owns access checks, Markdown files, IDs, indexing and recall. The [memory protocol](./specs/memory.md) defines how clients access those memories. [Priming](./specs/priming.md) defines how the server prepares context for a turn.

For the Rust implementation, see [Layers and protocols](./architecture.md). For the design rationale, read [Why a daemon?](./why.md).
