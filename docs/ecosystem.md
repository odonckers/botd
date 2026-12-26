---
title: How the products work together
description: Follow one edit request from a terminal to the daemon. See who can approve it, where the answer goes and what survives a disconnect.
---

A bot asks to edit a file just as you close your terminal. When you reconnect, the question may still be open. Another operator may already have answered. [botd](./botd.md) keeps the record that lets both clients find out.

## Clients

[Pulse](./pulse.md) shows what the bot wants to do and the answers you can give. [Try a sample request](https://github.com/odonckers/pulse#try-pulse-offline) without changing a file.

A connected client sends your answer over [Wire](./wire.md). The daemon checks your access and rejects a second answer if another operator got there first. When you reconnect, the client can [recover the current state](./specs/wire/framing.md#reconnecting-a-client).

The [Oxi demo](./oxi.md) shows how the same review could work on another device.

## Harnesses

A [harness](./harnesses.md) runs a model turn. [Heme](./heme.md) can replay a recorded turn offline. After you approve the request, the agent can try the edit. The tool result tells you whether it worked.

[Follow a turn](./turn-lifecycle.md) to see what the daemon records.

## Memory

To check who approved the edit, [read the activity log](./commands.md#botd-log). To see what the bot saved for future conversations, [inspect its memories](./commands.md#botd-memory). The [memory server](./memd.md) selects relevant context for a new turn.

[Explore the architecture](./architecture.md) · [Why a daemon?](./why.md)
