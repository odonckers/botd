---
title: Quick questions
description: Ask a quick question from the terminal or a launcher with bot ask, keep going when you want, and come back to any session later.
---

Not every question needs a bot. When you want to know how a flag works, what an error means or what a folder holds, `bot ask` answers in the terminal and gets out of the way. It sends nothing to a bot, so nothing is filed as a task and nothing goes into a bot's memory.

> **Not yet available:** `bot sessions --grep` comes later in milestone 3. Use `bot log --grep <text>` to search what was said, from the [activity log](./log.md). `tools` is honored by the Claude adapter; the Codex adapter is not built yet.

## Ask once

```sh
bot ask "how do I undo the last git rebase?"
```

The answer prints as it arrives, and `bot ask` exits when the turn ends. The question can come from standard input too, so other programs can hand one over:

```sh
git log --oneline -20 | bot ask "which of these commits touched the release flow?"
```

When standard output is not a terminal, `bot ask` prints only the finished answer as plain text. That is what a launcher wants.

## Keep going

Every ask is a session, so you can carry on whenever you like:

| Command                    | What it does                                                         |
| -------------------------- | -------------------------------------------------------------------- |
| `bot ask --continue "and on main?"` | Continue your last ask with another question.                |
| `bot ask -r <id> "…"`      | Continue any session, ask or not, by its id or a unique prefix.      |
| `bot ask -i "…"`           | Ask, then open the session in the TUI.                               |
| `bot ask --mode continue "…"` | Ask, then wait in the terminal for the next question. An empty line ends it. |
| `bot attach --session <id>` | Open any session in the TUI.                                         |

`[ask] mode` picks what plain `bot ask` does after the first reply: `once`, `continue` or `tui`. `--mode` overrides it for one ask, and `-i` is short for `--mode tui`.

## Ask about a project

By default an ask runs in a scratch folder of its own, under `$XDG_DATA_HOME/botd/asks/`, and can only search the web. To ask about the project you are in:

```sh
bot ask --here "where does this crate read its config?"
```

`--here` runs the ask in the project around the current directory, as `bot new` finds it, and lets it read files there. Set `[ask] run_in = "here"` to make that the default, and `[ask] tools` to choose what an ask may use: `web`, `read`, `edit` and `shell`.

## Find old sessions

```sh
bot sessions                 # newest first, asks included
bot sessions --asks          # only asks
bot sessions --grep rebase   # search what was said
```

A bot's standing thread is not a session, so it is not listed here. `bot bots` lists the bots.

Every ask, like every session, is in the activity log, so `bot log --session <id>` shows each step it took.

## From a launcher

Any launcher that can run a command and show its output can ask. With [fuzzel](https://codeberg.org/dnkl/fuzzel) and a notification:

```sh
q=$(fuzzel --dmenu --prompt "ask: " < /dev/null) && notify-send "botd" "$(bot ask "$q")"
```

Bind that to a key in your desktop and you have a question box anywhere. Use `bot ask -i` instead to open the answer in a terminal you can keep talking in.

## Settings

The `[ask]` table holds the model, tools, instructions and default mode. To reuse a profile you already have, set `[ask] profile`. See [`[ask]`](./configuration.md#ask) in the configuration reference.
