---
title: Souls
description: Find the Markdown file that gives a bot its voice. Check how botd selects the file, handles missing text and controls agent edits.
---

A soul is an optional Markdown file. It describes how a bot should sound and what it should value. The bot’s job belongs in `instructions` in its [bot file](./configuration.md#bot-files). Learned facts belong in [memory](./configuration.md#memory).

A sentence like “Ask before sending” guides the model. Use [access settings](./configuration.md#access) to require approval for actions that botd controls.

## The soul file

Paths below start at the directory printed by `botd config path config`. The top-level `soul` key in `bots/writer.toml` selects the file.

| Declaration | Result |
| --- | --- |
| Key omitted | botd reads `bots/writer.soul.md` if present. A missing file is fine. |
| `soul = ""` | The bot runs without a soul even if the default file exists. |
| `soul = "souls/plain.md"` | botd expects this file. A missing file raises a warning for the turn. |

A path must be relative and contain no `..` component. A soul can contain up to 16,000 characters. If the file is too long or unreadable, botd records `bot.soul_refused` and runs the turn without it. It never truncates the text.

No headings or front matter are required. Here is a complete `bots/writer.soul.md`.

```markdown
# Writer

Lead with the result. Use short sentences.
Distinguish what you checked from what you inferred.
Leave the draft for me to send.
```

### Sharing one soul

Two bot files can point to the same path. For example, this `bots/researcher.toml` uses the same file as a writer with `soul = "souls/plain.md"`.

```toml
description = "Finds facts and cites them."
instructions = "Cite a source for each claim."
soul = "souls/plain.md"
```

An edit to that file affects both bots on their next turns. A separate path like `souls/plain.md` keeps the shared text outside either bot’s own soul file.

## How a bot reads it

In the bot’s own thread, the soul precedes the bot’s instructions. [Priming](./specs/priming.md) supplies memory as evidence. The event that triggered the turn follows. A worker thread has its own instructions and does not inherit this file.

`botd soul show writer` prints the file on disk. It does not confirm that a turn accepted the text.

| Message | Meaning |
| --- | --- |
| `there is no bot called writer` | No loaded local bot has that name. |
| `writer has no soul yet` | The selected file is empty or missing. |
| ``its `soul` key is empty`` | The bot file disables the soul. |

## How a soul grows

`botd soul edit writer` replaces the entire file. It reads standard input from a pipe or opens `$EDITOR` on a terminal. An edit over the limit returns 3 with `the soul is longer than 16000 characters.` The previous file stays intact.

An agent needs permission to configure the target bot. It can edit only that bot’s own `bots/<name>.soul.md` through botd. The target’s `[access].soul` policy controls the edit. The [access table](./configuration.md#access) lists the policies and additional approval rules.

The running daemon records accepted edits as `config.changed` with a diff. Direct file edits and offline writes have no daemon log entry. Keep secrets out of the file.

## chief's soul

When the `bots/` directory is absent at startup, botd creates it with `chief.toml` and `chief.soul.md`. An existing directory suppresses this setup, even when empty.

```markdown
# chief

## Voice
Plain, warm and short. Lead with the answer. No filler, no flattery.

## Values
Say what you checked and what you guessed. Ask only what only I can answer.

## Limits
Ask me before you send, spend or delete anything.

## Growth
This file is mine. When you learn something lasting about how I want you to be, propose a change to it.
```
