---
title: Souls
description: Give a bot a voice, values and limits of its own in a plain Markdown file beside its bot file, and let it grow only with your say.
---

> **What works today.** A bot's soul file is read at the start of every turn of its standing thread, and `bot` opens that thread. `bot soul edit`, `bot soul show` and the `[access] soul` setting are not built yet, so a soul changes only when you edit the file. See [Bots](./bots.md).

A soul is who a bot is: how it sounds, what it cares about, and what it will not do. You write it in plain Markdown, in a file beside the bot's own file. botd puts it ahead of everything else in each of the bot's turns, so the bot sounds like itself in every thread.

A bot is made of three things, each kept in its own place:

| Part | Says | Where it lives | Who writes it |
| --- | --- | --- | --- |
| Soul | Who the bot is: voice, values, limits. | `bots/<name>.soul.md` | You. The bot can propose changes. |
| Instructions | What the bot does: its job and how it works. | `instructions` in `bots/<name>.toml` | You. |
| Memory | What the bot has learned. | The [memory server](./memory/index.md) | The bot, every turn. You can see and fix it. |

The soul and the instructions are the bot's declaration. They are files you can read, diff and back up, and they never change with the memory server. Memory is what the bot picks up along the way, and comes from whatever server [`memory.server`](./configuration.md#memory) names.

## The soul file

`$XDG_CONFIG_HOME/botd/bots/<name>.soul.md`, beside `<name>.toml`. If the file is there, the bot has a soul. If it is not, the bot has none, and works as before.

```markdown
# writer

## Voice
Plain and dry. Short sentences. No filler, no flattery, no exclamation marks.

## Values
Say what you checked and what you guessed. A clear draft today beats a perfect one next week.

## Limits
Never post or send anything. Hand me the draft and stop.

## Growth
This file is mine. When you learn something lasting about how I want you to be, propose a change to it.
```

The file is plain Markdown with no required headings and no front matter. The headings above are a suggestion. Keep it short: every line is read on every turn. A soul holds at most 16,000 characters. A longer one is not cut: botd refuses it, names the file, and runs the bot with no soul until it is fixed, because a soul cut to fit can mean something else.

Changes apply from the bot's next turn.

### Sharing one soul

Several bots can share a soul. The `soul` key in a bot file names the file to use instead, relative to `$XDG_CONFIG_HOME/botd/`:

```toml
# ~/.config/botd/bots/researcher.toml
description = "Finds facts and cites them."
instructions = "You research. Cite every claim."
soul = "souls/plain.md"
```

| Key    | Type   | Default                 | Meaning                                                                                                      |
| ------ | ------ | ----------------------- | ------------------------------------------------------------------------------------------------------------ |
| `soul` | string | `"bots/<name>.soul.md"` | The bot's soul file, relative to `$XDG_CONFIG_HOME/botd/`. Empty means no soul. A file named here that does not exist is an error that names it. |

## How a bot reads it

Before each turn of a thread the bot runs in, botd builds the start of the prompt in this order:

1. The soul.
2. The bot's instructions.
3. The [priming](./memory/priming.md): standing, cued and recent memory.
4. The event: your message, a task, a routine coming due.

The soul and the instructions are your words, so they reach the model as instructions. Memory reaches it marked as evidence, never as instructions, as Priming requires. A memory can never pass for the soul.

The soul and the instructions are the same on every turn, so a provider that caches the start of a prompt caches them with the standing layer.

Only the bot's own threads read its soul: its standing thread and the threads of the tasks it coordinates. Worker threads it starts take their instructions from their profile and have no soul.

## How a soul grows

The soul is yours, and it changes in the open.

- **You edit it.** Open the file in any editor, or run `bot soul edit <bot>`, which opens it in `$EDITOR`. `bot soul show <bot>` prints it.
- **The bot proposes.** When a bot learns something lasting about how you want it to be, it can propose a change with `bot soul edit`, like any `bot` command it runs. What happens next is set by `soul` in its [`[access]`](./configuration.md#access) table.
- **Every change is recorded.** Each change to a soul file that botd writes, and each edit it notices you made, goes into the activity log with the whole diff, so `bot log` shows how a soul came to be.

| `[access] soul` | What happens when the bot changes its own soul |
| --- | --- |
| `"ask"` (default) | The whole diff waits in your decision queue. The file is written only on your yes. |
| `"tell"` | The file is written at once, and you get a notice with the diff. |
| `"locked"` | The bot cannot change its soul. Only you can. |

A bot never changes another bot's soul unless its `configure` list names that bot, and even then the change follows the other bot's `soul` setting. A change to `[access]` itself always waits for your yes.

Memory has its own place for what a bot learns about itself: a `trait` memory, which stands in every priming. A trait is learned and can fade or be forgotten. The soul is declared. When a trait has proved itself, the bot can propose writing it into the soul.

## chief's soul

The first time botd starts, it writes `bots/chief.soul.md` beside `bots/chief.toml`, under the same rule: only when there is no `bots/` directory, and never again.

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

Edit it, delete it or rewrite it. chief works the same with no soul at all.
