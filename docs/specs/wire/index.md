---
title: Wire protocol
description: "How a botd server and its front ends talk: the open wire protocol, the shape of a connection, and the pages that define each part of it."
---

Wire v1 is the draft protocol between a daemon and a client such as Pulse. To try a complete exchange, [read the bot directory](../../protocols/front-end.md). For the system boundaries, see [Layers and protocols](../../architecture.md).

Use the [published Wire v1 schema](https://github.com/odonckers/botd/tree/main/crates/botd-protocol/schema) for message shapes. A client sends `client-frame.json` objects and receives `server-frame.json` objects. A server reverses those directions. Use the two files from the same revision. The schema describes known messages. Apply [compatibility rules](./framing.md#compatibility) when a peer sends an extension.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT, RECOMMENDED, NOT RECOMMENDED, MAY and OPTIONAL in this specification have the meanings in [BCP 14](https://www.rfc-editor.org/info/bcp14) only when shown in capitals.

## Shape of a connection

The protocol needs only an ordered, reliable byte stream, such as a Unix socket, a bridge command's standard input and output, or TLS over TCP.

Before the hello exchange on the local Unix socket, botd requires kernel credentials with a user ID matching the daemon's effective user ID. Missing, unsupported or mismatched credentials close the connection without a frame. This applies even to observers. For a matching account, process and harness classification still determine the role. A bridge authenticates locally as the account running the bridge. Pairing over TCP has its own authentication rules.

1. The client MUST send [hello](./framing.md#hello) first. On success the server returns the protocol, role and log ID. It includes the highest committed sequence for a nonempty log.
2. The client picks a request ID. The server MUST echo it in the response or error. Replies can arrive out of order.
3. The client chooses a subscription ID before requesting a view. Be ready to receive a snapshot or resumed events before the reply. Track each subscription's previous sequence separately.
4. The server sends ephemeral deltas only against client credit. It never stores them.
5. Each idle sender transmits [heartbeats](./framing.md#heartbeats). On reconnect, check the authenticated server, log and role before reusing state.

## Pages

- [Check a Wire implementation](./conformance.md) with two requests on one local connection.
- [Test Wire client recovery](./recovery.md) with a disposable daemon and a scripted server.

- [Wire framing](./framing.md): how frames are encoded, the hello exchange, heartbeats, and how old and new peers stay compatible.
- [Wire frames](./frames.md): every frame type, request method and error code.
- [Wire over TCP](./tcp.md): TLS with a pinned certificate, pairing a device, device tokens, roles, and the requests that manage devices.
- [Bot settings](./bot-editor.md) defines operator reads, conditional saves and conflict handling.
- [Bot contacts](./contacts.md) explains how clients address a bot on a paired daemon.
- [Wire notifications](./notifications.md): how a front end reports whether it is in use, and how the server tells the person when something waits on them.
- [Agent tool endpoint](../agent-tools.md): the other protocol, which connects the daemon to its agents.
