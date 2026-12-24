---
title: Write a memory server
description: "Serve the memory protocol from your own program, so bots remember through it instead of botd-mem, and point botd at it with one line of config."
---

botd knows memory only through [Priming](../specs/priming.md) and the [memory protocol](../specs/memory.md), so any program that serves them can replace botd-mem. This guide lists what a server needs before botd can use it. The two specifications hold every rule; this page links to them rather than repeating them.

## 1. Listen where botd can reach you

Serve HTTP/1.1 with JSON bodies on one of the ways in that [Transport](../specs/memory.md#transport) allows:

- **A Unix socket** that only its owner can read and write. botd names the bot it calls for in the `Memory-Agent` header.
- **TCP on a loopback address**, with a bearer token for each bot. botd reaches a TCP server only with `http://` on loopback for now.

## 2. Say what you offer

Answer `GET /v1/capabilities` with the versions you follow and the calls you serve, as [Capabilities](../specs/memory.md#capabilities) says. botd needs `prime` and `remember`. A call you leave out answers `501`, and `botd memory` hides it.

## 3. Answer a priming

Before each turn of a bot's thread, botd sends `POST /v1/prime` with [Priming's request](../specs/priming.md#the-request), and puts your answer ahead of the prompt. Your answer must match [`answer.schema.json`](../specs/priming/answer.schema.json) and keep the server's [promises](../specs/priming.md#promises). Answer within three seconds: botd starts the turn without memory when you do not.

## 4. Remember each turn

After each turn, botd sends `POST /v1/memories` with the turn as an `episode`, as [How botd uses it](../specs/memory.md#how-botd-uses-it) says. Answer `201` with the new memory's id.

## 5. Point botd at your server

Set `memory.server` in `config.toml` to your socket's path or your loopback URL, then restart botd, since it reads the key once at start:

```toml
[memory]
server = "/run/user/1000/mymemory.sock"
```

For a TCP server, give botd each bot's token with `botd memory login <bot>`. [`botd memory`](../commands.md#botd-memory) covers the client side.

## 6. Check it

Run the protocol's checks against your server:

```sh
botd memory check /run/user/1000/mymemory.sock
```

It sends every call you list, with good input and bad, and prints each rule as `pass`, `FAIL` or `skip` with one line of why. It exits 1 when a rule fails, so it can run in your server's tests. It writes only as the agent `botd-check`, and forgets what it wrote when you offer `forget`. [`botd memory check`](../commands.md#botd-memory-check) lists every rule.

Then send a message to a bot, and read the steps botd took:

```sh
botd log
```

A turn your server primed and recorded shows no memory steps marked as failed or dropped. `botd memory list <bot>` reads the bot's mind back through your server, for the calls you offer.

## Build it in Rust

For the released daemon, see [`botd-memory-server` v0.2.0](https://crates.io/crates/botd-memory-server/0.2.0). The `botd-memory-server` crate on main does steps 1 and 2 for you, and botd-mem is built on it. Implement its `Server` trait: `prime` returns the memories for each layer, and `remember` stores one. The crate reads `Memory-Agent`, checks every body, keeps an agent to its own mind and the person's, renders and hashes the layers, picks the decision id, and answers `GET /v1/capabilities`. A curation call you leave out of `Server::CALLS` answers `501`.

```rust
use botd_memory_server::body::RememberBody;
use botd_memory_server::memory::Mind;
use botd_memory_server::priming::{Layers, PrimeRequest};
use botd_memory_server::{ApiError, Server, ServerInfo, Socket, serve};
use uuid::Uuid;

struct Forgetful;

impl Server for Forgetful {
    fn prime(&self, _agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
        Ok(Layers::fit(request.budget, vec![], vec![], vec![]))
    }

    fn remember(&self, _agent: &Mind, _body: RememberBody) -> Result<Uuid, ApiError> {
        Ok(Uuid::now_v7())
    }
}

let info = ServerInfo { name: "forgetful", version: "0.1.0", policy_version: "forgetful.v1" };
let socket = Socket::bind("/run/user/1000/forgetful.sock".as_ref())?;
serve(Forgetful, info, socket, std::future::pending()).await;
```

`Layers::fit` fits each layer's items, best first, to the request's budget, and counts what it left out. The crate serves the Unix socket only for now; serving over TCP with bearer tokens is not in it yet.

## Next

- [Priming](../specs/priming.md): every rule a memory server keeps.
- [Memory protocol](../specs/memory.md): the curation calls, the file format and the errors.
- [memd](https://github.com/odonckers/memd): the reference server, and how its README says it uses `botd-memory-server`.
- [Client packages](https://github.com/odonckers/botd/blob/main/plans/sdks.md): the plan for packages in TypeScript, Python and Go that serve the memory protocol for you, as `botd-memory-server` does in Rust.
