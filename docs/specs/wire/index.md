---
title: Wire protocol
description: "How a botd server and its front ends talk: the open wire protocol, the shape of a connection, and the pages that define each part of it."
---

> **Draft specification.** Protocol version 1. botd is still being built, and this protocol can change before the first release. The reference implementation is the `botd-protocol` crate, and its published JSON Schema is [`crates/botd-protocol/schema/`](https://github.com/odonckers/botd/tree/main/crates/botd-protocol/schema).

The wire protocol connects a botd server to its front ends: botui, the command line, and any client you write. A client can show and drive everything the server holds without reading its code. Another server can speak the same protocol to the same front ends. [Layers and protocols](../../architecture.md) shows where it sits among botd's other protocols.

## Shape of a connection

The protocol needs only an ordered, reliable byte stream, such as a Unix socket, a bridge command's standard input and output, or TLS over TCP.

Before the hello exchange on the local Unix socket, botd requires kernel credentials with a user ID matching the daemon's effective user ID. Missing, unsupported or mismatched credentials close the connection without a frame. This applies even to observers. For a matching account, process and harness classification still determine the role. A bridge authenticates locally as the account running the bridge. Pairing over TCP has its own authentication rules.

1. Each side sends a **hello**. The hellos fix the protocol version. The server's hello tells the client the id of its event log and its highest committed sequence.
2. The client sends **requests**. The server answers each one with a **response** or an **error** that carries the same id.
3. The client **subscribes** to what it wants to follow. The server sends a **snapshot** at a sequence, then every later **event**. Each event carries its own sequence and the one before it on that subscription, so a client can tell when it missed one.
4. Streaming output travels as **delta** frames. They are ephemeral: the server sends them only against **credit** the client granted, and never stores them.
5. Both sides send **heartbeats** when they have nothing else to send.

## Pages

- [Wire framing](./framing.md): how frames are encoded, the hello exchange, heartbeats, and how old and new peers stay compatible.
- [Wire frames](./frames.md): every frame type, request method and error code.
- [Wire over TCP](./tcp.md): TLS with a pinned certificate, pairing a device, device tokens, roles, and the requests that manage devices.
- [Bot contacts](./contacts.md) explains how clients address a bot on a paired daemon.
- [Wire notifications](./notifications.md): how a front end reports whether it is in use, and how the server tells the person when something waits on them.
- [Agent tool endpoint](../agent-tools.md): the other protocol, which connects the daemon to its agents.
