---
title: "Manage a bot's memory"
description: How bots remember through a memory server beside botd, and how to see, fix or replace what a bot remembers, or swap in another server.
---

A bot remembers through a memory server. What a bot is, its [soul](./souls.md), is set in its bot file instead, and never changes with the server. Before each turn of a bot's thread, botd asks the server what the bot should have in mind and puts that ahead of the prompt. After the turn, it records what happened. Plain sessions have no memory.

botd talks to the server through two open protocols:

- [Priming](./specs/priming.md), the standard for what an agent reads before it thinks.
- The [memory protocol](./specs/memory.md), which carries Priming over HTTP and adds the calls to list, read, edit, pin, forget, export and import memories.

## The server botd uses

Out of the box, botd uses [botmemd](./botmemd.md), the memory server that ships with it. It keeps each memory as a Markdown file under `$XDG_DATA_HOME/botd/memory/`.

`memory.server` in `config.toml` names the server:

```toml
[memory]
server = "botmemd"                       # the default: botmemd's socket
# server = "/run/user/1000/mymemory.sock"  # another server on a Unix socket
# server = "http://127.0.0.1:4673"         # a server over TCP
# server = "off"                           # no memory
```

botd knows memory only through the protocols, so any server that speaks them can replace botmemd with no other change. Once it does, you can turn botmemd off with `botmemd service uninstall`.

A server reached over TCP needs a token for each bot. `bot memory login <bot>` reads it from standard input and stores it in `$XDG_DATA_HOME/botd/client/memory-tokens.toml`, readable by you only. Tokens never go in `config.toml`.

This build reaches a server over TCP only with `http://` on a loopback address. A server at an `https://` URL cannot be reached until HTTPS support is built, so bots have no memory with one configured.

## Seeing and fixing what a bot remembers

```sh
bot memory list scout                 # newest first
bot memory search scout seed list     # best match first
bot memory show scout 01938a6e        # one memory, by id or the start of it
bot memory edit scout 01938a6e        # opens it in $EDITOR
bot memory pin scout 01938a6e         # it stands in every priming
bot memory unpin scout 01938a6e
bot memory forget scout 01938a6e
bot memory export scout ./scout-memory
bot memory import scout ./scout-memory
```

Add `--person` to work on your own mind, which every bot reads. A call the server does not offer is reported, not faked.

An export or an import travels between `bot` and botd in one message of botd's [wire protocol](./specs/wire/framing.md), which holds at most 16 MiB, so a mind larger than that cannot be exported or imported with `bot memory`. With botmemd, copy the mind's folder instead. botd gives the memory server two minutes to answer an export or an import, and ten seconds for any other call.

With botmemd, you can also open the files themselves. An edit you make by hand is what the next priming sees.

## When the server is down

A turn never waits on memory. If the server cannot be reached or does not answer in time, the turn runs without a priming, the bot is told its memory was missing, and the turn is recorded once the server is back. `botd status` shows whether the memory server answers.
