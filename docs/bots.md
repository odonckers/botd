---
title: Bots
description: A bot is a file you own, a standing thread you talk to, a soul, and a memory. This page says how botd runs one, and which parts exist today.
---

> **What works today.** Bots, their standing threads, souls and memory, and `bot`, `bot attach <bot>` and `bot bots`. Tasks, `bot run`, captures and access rules arrive later in milestone 3. See the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md).

A bot is a named agent that remembers. You declare it in a file and talk to it in a thread that never ends. botd keeps the rest.

## What a bot is

| Part | Where it lives | Who owns it |
| --- | --- | --- |
| Declaration | `$XDG_CONFIG_HOME/botd/bots/<name>.toml`: its instructions, model and permission mode. [Configuration](./configuration.md#bot-files) lists every key. | You. |
| Soul | `bots/<name>.soul.md`. See [Souls](./souls.md). | You. |
| Memory | The [memory server](./memory/index.md). | The bot. |
| Home | `$XDG_DATA_HOME/botd/bots/<name>/`, a folder only you can open, where its threads run. | botd. |
| Standing thread | One thread, made by the server, in which you talk to the bot. | botd. |

The first time botd starts and finds no `bots/` directory, it writes chief, the default bot. [Configuration](./configuration.md#chief) says what it writes.

## Talk to a bot

```sh
bot                 # the default bot, chief unless [bots] default says otherwise
bot attach writer   # another bot
bot bots            # every bot, and what it is doing
```

Each bot has one standing thread, and it is the same thread every time. It keeps its history across restarts, and it is not listed by `bot sessions`, because it is not a session.

## What a turn is given

Before each turn in a bot's standing thread, botd builds the start of the prompt in this order: the soul, the instructions, the memory server's [priming](./memory/priming.md), and then your message. After the turn, botd records it in the bot's memory as an episode that cites what the bot said it used.

Memory never holds a turn up. If the memory server does not answer in three seconds, the turn starts without it and the bot is told its memory could not be reached. The turn is recorded later, when the server is back, and a restart does not lose it.

A soul that cannot be used, because its file is too long or cannot be read, leaves that turn with no soul, and the bot is told why. `bot log` shows the step.

## Changing a bot

Edit its file. botd looks at the `bots/` directory every two seconds and applies an added, edited or removed file without a restart, from the bot's next turn. Four things follow from keeping the files as the source of truth:

- A file that does not load, or that names a provider instance that is not configured, is reported in the server log and leaves its bot as it was.
- Rename a file and give it the same `id` to rename the bot. Without an `id` the bot's identity comes from its name, so a rename makes a new bot.
- Change a bot's provider instance and its standing thread is archived and replaced by a new one. Changing only the model or the permission mode applies to the same thread.
- Delete a file and the bot is removed from the shell. Its threads and its memory stay.
