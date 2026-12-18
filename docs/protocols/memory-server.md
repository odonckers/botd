---
title: Write a memory server
description: "Serve the memory protocol from your own program, so bots remember through it instead of botmemd, and point botd at it with one line of config."
---

botd knows memory only through [Priming](../specs/priming.md) and the [memory protocol](../specs/memory.md), so any program that serves them can replace botmemd. This guide lists what a server needs before botd can use it. The two specifications hold every rule; this page links to them rather than repeating them.

## 1. Listen where botd can reach you

Serve HTTP/1.1 with JSON bodies on one of the ways in that [Transport](../specs/memory.md#transport) allows:

- **A Unix socket** that only its owner can read and write. botd names the bot it calls for in the `Memory-Agent` header.
- **TCP on a loopback address**, with a bearer token for each bot. botd reaches a TCP server only with `http://` on loopback for now.

## 2. Say what you offer

Answer `GET /v1/capabilities` with the versions you follow and the calls you serve, as [Capabilities](../specs/memory.md#capabilities) says. botd needs `prime` and `remember`. A call you leave out answers `501`, and `bot memory` hides it.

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

For a TCP server, give botd each bot's token with `bot memory login <bot>`. [`bot memory`](../commands.md#bot-memory) covers the client side.

## 6. Check it

Send a message to a bot, then read the steps botd took:

```sh
bot log
```

A turn your server primed and recorded shows no memory steps marked as failed or dropped. `bot memory list <bot>` reads the bot's mind back through your server, for the calls you offer.

## Next

- [Priming](../specs/priming.md): every rule a memory server keeps.
- [Memory protocol](../specs/memory.md): the curation calls, the file format and the errors.
- [botmemd](../botmemd.md): how the reference server fills each layer.
- [Client packages](https://github.com/odonckers/botd/blob/main/plans/sdks.md): planned packages in Rust, TypeScript, Python and Go that serve the memory protocol for you.
