---
title: Protocols
description: Choose an interface for a client, an agent, a memory server or a second daemon. Find the specification and a first exchange to test.
---

## Connect a client

Start with [Wire](../specs/wire/index.md). [Read the public directory](./front-end.md) with Python and a local botd socket. The example exchanges [hello frames](../specs/wire/framing.md#hello), sends one read request and prints the number of listed bots. An empty directory is a successful result.

To connect from another machine, choose [pairing over TCP](../specs/wire/tcp.md) or a [trusted bridge](../commands.md#botd-bridge). For a longer session, handle [heartbeats and reconnection](../specs/wire/framing.md#heartbeats).

## What you can build

| Goal | First implementation step |
| --- | --- |
| Open a conversation | [Resolve a contact](../specs/wire/contacts.md#choose-a-bot) and subscribe to its current standing thread. |
| Build a task view | Read [task summaries and details](../specs/wire/frames.md#tasks). Check the connection's [inventory](../specs/wire/contacts.md#administrative-inventory) before showing administrative controls. |
| Implement a compatible daemon | Decode [framed messages](../specs/wire/framing.md). Match requests by ID and test [snapshot and event delivery](../specs/wire/frames.md). |
| Connect an agent | Discover the tools available to its thread through the [agent endpoint](../specs/agent-tools.md#the-protocol). |
| Serve a bot's memories | [Test a memory server](./memory-server.md) before connecting botd. |
| Read or edit memories | Check [capabilities](../specs/memory.md#capabilities) before choosing a REST operation. |
| Hand work to another daemon | Try the [local peer handoff](../peer-lab.md) with two disposable Linux profiles. |

## Specifications

| Interface | Participants and scope |
| --- | --- |
| [Wire](../specs/wire/index.md) | A client and a daemon exchange requests, replies, state updates and [notifications](../specs/wire/notifications.md). |
| [Bot management](../specs/wire/bot-editor.md) | An operator client checks which settings a daemon exposes over Wire and handles conflicting edits. |
| [Agent tool endpoint](../specs/agent-tools.md) | A bot thread calls tools over loopback HTTP using MCP. |
| [Memory REST API](../specs/memory.md) | A client and a memory server exchange JSON over HTTP. This also defines file import and export. |
| [Priming](../specs/priming.md) | A harness requests context for a turn over HTTP or the specified MCP extension. |
| [Peer admission](../specs/peer.md) | Two daemons authenticate a separate link, admit work and exchange receipts. Device pairing grants no peer access. |
| [Conversation files](https://github.com/odonckers/heme/blob/main/docs/conversation.md) | Heme and other readers exchange a recorded conversation. |

## Examples to read

- Inspect [Pulse](https://github.com/odonckers/pulse) for a terminal client or the [Raycast extension](https://github.com/odonckers/raybot) for a TypeScript client.
- Choose an available [client library](../libraries.md). For the reasoning behind the client and server split, see [SDK design](https://github.com/odonckers/botd/blob/main/plans/sdks.md).
- Compare a memory service with [memd](https://github.com/odonckers/memd) and the [public HTTP exchanges](../specs/memory.md#replaying-the-public-examples).
- See the [ecosystem](../ecosystem.md) for how the components fit together and [Reference](../reference.md) for botd commands and settings.
