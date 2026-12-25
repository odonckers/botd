---
title: Client libraries
description: Choose a Wire client for botd or a memory client for memd. Find the package, connection options and first check for your language.
---

## Choose a client

- **Follow a thread or send a command to botd.** [Try a Wire hello](#wire-for-botd) and check that your client can read back the frame.
- **Save a memory or get context for a turn.** [Ask memd what it supports](#memory-for-memd) before sending any data.

Choose each client independently. An app that only talks to botd can leave memory access to the daemon. Installing a daemon does not add an SDK to your project.

## Wire for botd

[Run botlib’s hello example](https://github.com/odonckers/botlib#try-wire-v1-from-source) with Git and Python 3.11 or newer. Run the Python block from the checkout root. If it prints `Wire v1 hello OK`, the SDK encoded and decoded a frame without a daemon or credentials. To [read a snapshot](#read-a-snapshot), connect to a running daemon.

| Language | Package and guide | Connection |
| --- | --- | --- |
| Go | [`github.com/odonckers/botlib/go/botd`](https://github.com/odonckers/botlib/tree/main/go) | Unix socket or bridge |
| Python | [`botd`](https://github.com/odonckers/botlib/tree/main/python) from `python/` | Unix socket or bridge |
| TypeScript | [`@botd/client`](https://github.com/odonckers/botlib/tree/main/typescript) built from `typescript/` | Unix socket or bridge |
| Swift | [`BotdClient`](https://github.com/odonckers/botlib#swift) from the root Swift package | Trusted macOS socket or paired TLS on Apple platforms |
| Blood | [`botlib`](https://github.com/odonckers/botlib/tree/main/blood) from `blood/`, including `botlib.client` | Source preview for a subset of Wire over a local socket or an app-provided byte stream |

For an optional [Wire](./specs/wire/index.md) operation, check the [SDK schema revision](https://github.com/odonckers/botlib/blob/main/protocol/SOURCE) and the target daemon’s support. To implement Wire directly, [write a front end](./protocols/front-end.md).

## Memory for memd

| Language | Where to start | First result |
| --- | --- | --- |
| Blood | [Install the `memlib` root package](https://github.com/odonckers/memlib/tree/main/blood#install-in-a-clean-project) and [connect to a private Unix socket](https://github.com/odonckers/memlib/tree/main/blood#connect). | `capabilities()` returns the server, protocol versions and supported calls. |
| Go, Python, TypeScript or Swift | Use the [memory REST API](./specs/memory.md#first-connection) directly. memlib has no SDK for these languages. | `GET /v1/capabilities` returns the same information. |

The Blood SDK is a source preview. Run its [tests with disposable data](https://github.com/odonckers/memlib/tree/main/blood#verify-from-the-repository-root) to try writes safely. An [advertised call](./specs/memory.md#capabilities) can still fail with `forbidden`. Check the agent’s grant. If a write loses its reply, read back the state before retrying.

Use [Priming](./specs/priming.md) to request context for a turn. To provide a service for other clients, [write a memory server](./protocols/memory-server.md).

## Rust clients

The botd repository provides [`botd-client` for Wire](https://github.com/odonckers/botd/tree/main/crates/botd-client) and [`botd-memory` for memory requests](https://github.com/odonckers/botd/tree/main/crates/botd-memory).

## Read a snapshot

On a connected Go client, call `Shell()`. In Python, TypeScript or Swift, call `shell()`. Wait for a live snapshot before showing the current threads. After a disconnect, [mark the last view as stale](./turn-lifecycle.md#what-survives-a-disconnect) until the connection recovers. In Blood, [follow a selected thread](https://github.com/odonckers/botlib/tree/main/blood#shared-thread-client).

## Swift and pairing

For a local Mac, pass a trusted absolute socket path to `Client.connect(socketPath:)`. For a remote daemon, [pair over TLS](./specs/wire/tcp.md#pairing) and store the credentials in the app’s Keychain.

## Contacts and settings

[Resolve a contact](./specs/wire/contacts.md) on its authenticated connection. If the paired server fingerprint or bot ID changes, ask the user to select the contact again. An observer cannot send. Directory access alone does not grant permission to [edit a bot](./specs/wire/bot-editor.md).
