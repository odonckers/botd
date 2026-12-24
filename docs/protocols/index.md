---
title: Protocols
description: Connect a client to botd without a source checkout. Find the guides and specifications for Wire, agent tools, memory and Priming.
---

Choose a [project guide](#what-you-can-build) or go straight to the [specifications](#specifications).

## Connect a client

You can implement [Wire v1](../specs/wire/index.md) in any language without checking out botd. Try a read-only handshake first. You need Python 3 and a running local daemon under your account. Use the socket path printed by `botd status` on [current source](../install.md#build-from-source).

Run this in a terminal after replacing the example path. It sends one [hello](../specs/wire/framing.md#hello) and prints the server name and your role. It starts no task.

```sh
python3 - /path/to/server.sock <<'PY'
import json, socket, sys

with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(5)
    conn.connect(sys.argv[1])
    hello = b'{"type":"hello","protocol":1,"client":"example 1"}'
    conn.sendall(len(hello).to_bytes(4, "big") + hello)
    with conn.makefile("rb") as stream:
        header = stream.read(4)
        size = int.from_bytes(header, "big")
        if len(header) != 4 or not 0 < size <= 16 * 1024 * 1024:
            sys.exit("Invalid frame length")
        data = stream.read(size)
        if len(data) != size:
            sys.exit("Incomplete frame")
        reply = json.loads(data)
        if reply.get("type") != "hello" or reply.get("protocol") != 1:
            sys.exit("Wire handshake failed")
        print(reply["server"], reply["role"])
PY
```

To stay connected, handle [heartbeats](../specs/wire/framing.md#heartbeats). Subscribe to the state you need and apply events after the snapshot. For another machine, follow [Wire over TCP](../specs/wire/tcp.md) or use a [trusted bridge](../commands.md#botd-bridge).

Choose a [client library](../libraries.md) if you prefer an SDK. See the [ecosystem](../ecosystem.md) for how the components fit together.

## What you can build

| You are building | It speaks | Start with |
| --- | --- | --- |
| A front end such as an editor plugin or a script | The [wire protocol](../specs/wire/index.md), as a client | [Write a front end](./front-end.md) |
| A daemon that botd's front ends can attach to | The [wire protocol](../specs/wire/index.md), as a server, and the [agent tool endpoint](../specs/agent-tools.md) for its agents | The [wire protocol](../specs/wire/index.md), then [Wire frames](../specs/wire/frames.md) |
| A memory server that bots remember through | [Priming](../specs/priming.md) and the [memory protocol](../specs/memory.md) | [Write a memory server](./memory-server.md) |
| A tool or agent that reads what a bot remembers | The [memory protocol](../specs/memory.md), as a client | The [memory protocol](../specs/memory.md) |

## Examples to read

- The [Raycast extension](https://github.com/odonckers/raybot) is a front end written in TypeScript, outside this repository. It lists sessions as they change, starts and messages them, and answers decisions, over the local socket.
- The `botd-client` crate is the client every Rust front end uses, [botui](https://github.com/odonckers/pulse) and `botd`'s own commands among them, and `botd-protocol` holds the frame types and the published [JSON Schema](https://github.com/odonckers/botd/tree/main/crates/botd-protocol/schema).
- [memd](https://github.com/odonckers/memd) is the reference memory server, in its own repository.

## Specifications

Each protocol is specified beside the code that implements it, so you can build on it without reading that code. These pages say what any implementation must do; what botd itself does is in [Reference](../reference.md).

| Specification | Between | Version | Reference implementation |
| --- | --- | --- | --- |
| [Wire protocol](../specs/wire/index.md) | Front ends and the daemon | 1, draft | The `botd-protocol` crate |
| [Agent tool endpoint](../specs/agent-tools.md) | Agents and the daemon | Draft | The `botd-server` crate |
| [Priming](../specs/priming.md) | The daemon and a memory server | 0.6-draft | botd-mem and botd |
| [Memory protocol](../specs/memory.md) | Anyone and a memory server | 0.1, draft | botd-mem and the `botd-memory` crate |
| [Conversation files](https://github.com/odonckers/heme/blob/main/docs/conversation.md) | Any program that runs botd-loop, and a person reading the file | 1, draft | The `botd-loop` crate |

Check the version of each draft against the server you target. [Wire compatibility](../specs/wire/framing.md#compatibility) explains how to handle additions within a version.
