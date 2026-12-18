---
title: Bots
description: A bot is a file you own, a standing thread you talk to, a soul, and a memory. This page says how botd runs one, and which parts exist today.
---

> **What works today.** Bots, their standing threads, souls and memory, [tasks](./tasks.md) with `bot run`, and `bot`, `bot attach <bot>` and `bot bots`. Captures and decisions are in [tasks](./tasks.md). Bots reach each other under the [access rules](./configuration.md#access) of their files, and `ask_before` holds a step until you answer. How bots use `bot` to change settings arrives later in milestone 3. See the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md).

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

Hand a bot work with `bot run`. The bot files it as a [task](./tasks.md) and starts worker threads for it.

## What a turn is given

Before each turn in a bot's standing thread, botd builds the start of the prompt in this order: the soul, the instructions, the memory server's [priming](./memory/priming.md), and then your message. After the turn, botd records it in the bot's memory as an episode that cites what the bot said it used.

Memory never holds a turn up. If the memory server does not answer in three seconds, the turn starts without it and the bot is told its memory could not be reached. What the memory server offered stays with the turn, so the turn is recorded with it later, when the server is back, and a restart does not lose it. A message with no text, such as one that only attaches a file, is not primed.

A turn is recorded as one episode of at most 20,000 characters, the most the memory server takes, so a long turn is cut and never refused. A memory server that refuses a turn in a way that asking again cannot change, as one without the `remember` call does, is not asked again, and `bot log` shows a `bot.remember_dropped` step. A memory server that cannot be reached is asked again every minute, and while it cannot be reached, or refuses the bot's credentials, the [decision queue](./tasks.md#decisions) holds one item that says so for the bot, which goes when the server answers. A server that is only slow raises nothing.

A soul that cannot be used, because its file is too long or cannot be read, leaves that turn with no soul, and the bot is told why. `bot log` shows the step.

## Bots working together

A bot can reach another bot only as far as its own file says, in its [`[access]` table](./configuration.md#access). Nothing is open by default: a bot with no `[access]` table cannot message, hand a task to or write another bot.

```mermaid
flowchart TD
    you([you]) --> chief
    chief -->|delegate_to| writer
    chief -->|delegate_to| editor
    writer -->|talk_to| editor
    writer -.->|escalate| chief
    chief -.->|escalate| you
```

Bots form a tree. A bot's `reports_to` names the bot above it, and a bot with none reports to you. Its manager, the bots that report to it (its reports), every bot below it (its team) and the bots with the same manager (its peers) are the groups that `talk_to` and `delegate_to` can name, and `oversee` reads as its reports or its team. botd refuses a file whose `reports_to` names no bot or closes a loop.

An agent in a bot's standing thread has four tools for this, besides `list_bots`, which shows the bots it may reach. Each is checked against the file of the bot that calls it, when the call arrives, so a change to the file applies at once, and an agent can never widen its own access.

| Tool | What it does | Needs |
| --- | --- | --- |
| `message_bot` | Puts a message in another bot's inbox. | The receiver in `talk_to`, or a reply to a message from it, or a shared task with its manager or a bot it oversees. |
| `hand_off_task` | Gives a task to another bot, which coordinates it. The outcome comes back as an inbox item. | The receiver in `delegate_to`. |
| `escalate` | Sends a question, a blocker or a result to the manager. | `escalate` is `true`, the default, and the bot has a manager. A bot that reports to you raises a decision instead. `ask_before = ["message_bot"]` holds it too. |
| `create_bot` | Writes a new bot file, never over one that exists. | `create_bots` is `"ask"` or `"yes"`. The new bot never outranks its maker. |

`escalate` and `oversee` give reach as well as their own powers: a bot may message the bot it reports to, with `escalate` on, and every bot it oversees, about a task they share, whatever its `talk_to` says. A worker thread has none of the tools: only the standing thread of a bot reaches other bots.

A refusal says which key would allow the request. It never says whether a bot exists that the caller may not reach in any way: the answer is that no bot the caller can reach has that name, the same as for a name no bot has.

These rules bind botd's tools. They do not bind an agent that can write the folder the bot files are in, because botd reads such an edit as yours. Keep bots' projects and homes out of the configuration folder, and see [what the table binds](./configuration.md#access).

Every step one bot takes to reach another counts as one hop, and the count follows the work: a message from you starts at zero, the bot's message to another is step one, and what that bot does in the turn it starts is step two. The count goes through the threads a bot starts as well: a worker's result, and what a restarted thread reads of work under way, carry the count of the work, so a chain that goes through workers ends at the limit like any other. `[bots] max_hops` caps it, and a step past the cap is refused, so two bots cannot keep each other busy for ever. The refusal shows in the [decision queue](./tasks.md#decisions), and you clear it with `bot decide <id> ok`.

`ask_before` holds a step until you say yes. The agent is told the step waits, and the [decision queue](./tasks.md#decisions) shows the whole step: the message, the brief or the file. `bot decide <id> approve` does it, with access checked again and only if the step still reads as you read it, and anything else refuses it. That list holds an escalation to a bot too, under `message_bot`. [Agent tools](./protocol/agent-tools.md#steps-that-wait-for-the-person) has the wire details.

## Changing a bot

Edit its file. botd looks at the `bots/` directory every two seconds and applies an added, edited or removed file without a restart, from the bot's next turn. A bot whose file names no model, options or permission mode takes them from `[threads]`, and a change to those keys in `config.toml` reaches the bot as well, with no change to its file. Several things follow from keeping the files as the source of truth:

- A file that does not load, or that names a provider instance that is not configured, is reported in the server log and leaves its bot as it was, with the soul and the instructions it had. A server that starts while such a file is broken has nothing to keep, so that bot's turns run with no soul and no instructions until the file is fixed, and the server log says so.
- A `bots/` directory that cannot be listed changes nothing: no bot is removed because botd could not read the folder.
- Rename a file and give it the same `id` to rename the bot. Without an `id` the bot's identity comes from its name, so a rename makes a new bot.
- No two files may have the same `id`. botd uses the first file, by name, and reports the second with both paths.
- A `soul` key names a file under the configuration folder: no absolute path and no `..`.
- Change a bot's provider instance and its standing thread is archived and replaced by a new one. The archived thread keeps its history, and a message you send it is still given the bot's soul and instructions. Changing only the model or the permission mode applies to the same thread.
- Delete a file and the bot is removed from the shell. Its threads and its memory stay.
