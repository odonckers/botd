---
title: Set up your bots
description: "Three ways to set botd up: talk to chief, its default bot; have your own coding agent run bot commands; or edit the TOML files by hand."
---

> **Partly built.** chief and your own agent can change settings, bots and souls with `bot`. Routines, scripts and skills come in later milestones, so ask for those only once they are built. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

botd needs one thing before it is useful: Claude Code or Codex, installed and signed in. Mistral Vibe, and model APIs through Bitloop, botd's own harness, local models included, work too; see [Harnesses](./harnesses.md). Everything else has a default, and you change it in whichever of three ways suits you. All three write the same TOML files, and every change shows in `bot log`.

## Talk to chief

The first time botd starts, it writes one bot, `chief`, and makes it the default. Run `bot` and you are talking to it.

```sh
bot
```

Ask for what you want in plain words, as you would ask a person:

- "Make me a bot that drafts posts and reports to you."
- "Every morning at 8, check my open pull requests and tell me which need me."
- "Give the writer a soul: plain, dry, and short with me."
- "Show me what you changed yesterday."

chief makes the change with `bot`, the same command you use, and shows you the file it wrote. botd checks every change against the config schema before it is written.

chief can change any setting and any bot, but not access on its own. A change to any bot's `[access]` table, to an `ask_before` list or to a permission mode waits in the decision queue until you answer it, as does a change to a soul, and chief can never give a bot more access than chief has. Every `bot` call chief makes is checked against chief's `[access]` table, which holds `configure` for this, and a refusal says which key would allow it. botd hands each agent it runs a built-in `botd` skill, built for the session when it opens, that says what botd is, which bot the agent is and what it may change, and points it at `bot help --agent`. The skill is given to the agent the way its harness takes it ([the table](./harnesses.md#the-botd-skill) says how) and is never written into your project. chief's own file is in [Configuration](./configuration.md#chief).

## Have your own agent run `bot`

Claude Code, Codex or any other agent with a shell can set up botd from outside it. `bot help --agent` prints the full command reference, generated from `bot` itself. Point your agent at it:

```sh
claude "Run bot help --agent, then set up a bot named writer that drafts posts and reports to chief."
```

An agent outside botd runs `bot` as you, with your rights, so no access check applies to it. Its changes are in `bot log` with their diffs, like everyone's. An agent that botd runs for a bot is told apart by the process it runs in, and its calls are held to that bot's `[access]`. botd gives that agent the `XDG_*` folders it runs with, so its `bot` finds the same server, and a change from an agent is never made on the files when no server answers.

## Edit the files

Every setting is a TOML file under `~/.config/botd/`: `config.toml`, one file per bot in `bots/`, and one per preset, routine and workflow. Open them in your editor. [Layering and reload](./configuration.md#layering-and-reload) says when each change applies. An invalid edit is reported with its file and line, and botd keeps the last valid file. `bot paths` prints where each file lives, and [Configuration](./configuration.md) lists every key.

To change one key from the shell:

```sh
bot config set bots.default writer
```
