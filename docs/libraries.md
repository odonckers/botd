---
title: Client libraries
description: "Choose a client package for Blood, Rust, Swift, TypeScript, Go or Python, read a live botd snapshot and keep access scoped to one daemon."
---

A client needs a running daemon. [Learn how a session and a thread differ](./concepts.md) before choosing an SDK. For a direct implementation start with [Write a front end](./protocols/front-end.md).

## Choose a client

The table links to current source. For the released Rust daemon, use [`botd-client` v0.2.0](https://crates.io/crates/botd-client/0.2.0). The [Blood preview](./ecosystem.md#clients) separates the Wire SDK from the shared thread client.

| Language | Package and examples | Connection |
| --- | --- | --- |
| Blood | [`botlib` and `botlib.client`](https://github.com/odonckers/botlib/tree/main/blood) | Trusted bridge, source preview |
| Rust | [`botd-client`](https://github.com/odonckers/botd/tree/main/crates/botd-client) | Local socket, bridge or paired TCP |
| TypeScript | [`@botd/client`](https://github.com/odonckers/botlib/tree/main/typescript) | Socket or bridge |
| Python | [`botd`](https://github.com/odonckers/botlib/tree/main/python) | Socket or bridge |
| Go | [`github.com/odonckers/botlib/go`](https://github.com/odonckers/botlib/tree/main/go) | Socket or bridge |
| Swift | [`BotdClient`](https://github.com/odonckers/botlib/tree/main/swift) | Explicit trusted socket on macOS or paired TLS on Apple platforms |

The TypeScript name `@botd/client` identifies the source package. It is unavailable on the public npm registry. The Blood, TypeScript, Python, Go and Swift clients live in [botlib](./architecture.md#botlib). Use the source tree and check its [schema revision](https://github.com/odonckers/botlib/blob/main/protocol/SOURCE) against the target server. A newer feature may be unavailable even when the wire version matches.

For the Go client, use the module path declared by your checkout. When
updating from the previous repository, change imports from
`github.com/odonckers/botd-sdk/go` to `github.com/odonckers/botlib/go`
together and run `go mod tidy`.

## Read a snapshot

With a local daemon already running and Python 3.11 or newer, run this from the root of a botlib checkout. It reads the local socket, waits for a live snapshot and prints a count. It starts no agent and sends no message.

```sh
PYTHONPATH=python/src python3 - <<'PYTHON'
import asyncio
import botd

async def main():
    async with await botd.connect(routes=[{"kind": "socket"}]) as client:
        view = client.shell()
        shell = await asyncio.wait_for(view.until(lambda _: True, live=True), 10)
        print(len(shell.get("threads", [])))

asyncio.run(main())
PYTHON
```

For a long-lived view, handle stale data explicitly. Keep the last snapshot labeled as stale and wait for the same server to resume or supply a fresh snapshot. See [How a turn runs](./turn-lifecycle.md#what-survives-a-disconnect).

## Swift and pairing

On macOS, `try await Client.connect(socketPath: path)` expects a trusted absolute Unix socket path under 104 UTF-8 bytes, with no NUL. The caller must trust the directory and socket. Local connections send no device token and have no paired fingerprint. For a remote server, [pair over TLS](./specs/wire/tcp.md#pairing) and protect the returned credentials in the app.

## Contacts and settings

[Resolve a contact](./specs/wire/contacts.md) on its authenticated connection. Keep a paired contact's certificate fingerprint and bot ID separate from device credentials. If either changes, require a fresh selection. An observer cannot send. Directory access alone does not grant permission to [edit a bot](./specs/wire/bot-editor.md).
