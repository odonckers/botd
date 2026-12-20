---
title: Set up your bots
description: "Three ways to set botd up: talk to chief, its default bot; have your own coding agent run botd commands; or edit the TOML files by hand."
---

> **Partly built.** chief and your own agent can change settings, bots and souls with `botd`. Routines, scripts and skills come in later milestones, so ask for those only once they are built. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

botd needs one thing before it is useful: a model to think with. Connect one below, then change everything else in whichever of three ways suits you. All three write the same TOML files, and every change shows in `botd log`.

## Connect a model

The usual way is an inference provider you hold an API key for, such as Mistral or Fireworks, run through the botd harness. Your key stays in a file only you can read, and botd sends it only to the provider's address. Put the key in a file:

```sh
mkdir -p ~/.config/botd/keys
(umask 077; read -rs KEY && printf '%s' "$KEY" > ~/.config/botd/keys/fireworks)
```

Then name the provider and a profile that runs on it in `~/.config/botd/config.toml`:

```toml
[providers.fireworks]
api = "openai"
base_url = "https://api.fireworks.ai/inference/v1"
key_file = "~/.config/botd/keys/fireworks"
model = "accounts/fireworks/models/<model>"

[profiles.fireworks]
harness = "botd"
provider = "fireworks"
```

For Mistral, `[providers.mistral]` needs only `key_file` and `model`. For a local server such as Ollama, give `api = "openai"` and `base_url`, and leave out `key_file`. [Harnesses](./harnesses.md#providers) lists every provider.

On your own machine, for yourself alone, you can instead use a harness you already pay for and sign in to, such as Claude Code: install it, sign in, and botd finds it with no config. [Harnesses](./harnesses.md) says when each fits.

botd reads providers and profiles when it starts. After you add one, run `botd service restart`, or, without a service, stop `botd serve` and run it again. `botd ask "are you there?"` checks the connection.

## Talk to chief

The first time botd starts, it writes one bot, `chief`, and makes it the default. Run `botui` and you are talking to it.

```sh
bot
```

Ask for what you want in plain words, as you would ask a person:

- "Make me a bot that drafts posts and reports to you."
- "Every morning at 8, check my open pull requests and tell me which need me."
- "Give the writer a soul: plain, dry, and short with me."
- "Show me what you changed yesterday."

chief makes the change with `botd`, the same command you use, and shows you the file it wrote. botd checks every change against the config schema before it is written.

chief can change any setting and any bot, but not access on its own. A change to any bot's `[access]` table, to an `ask_before` list or to a permission mode waits in the decision queue until you answer it, as does a change to a soul, and chief can never give a bot more access than chief has. Every `botd` call chief makes is checked against chief's `[access]` table, which holds `configure` for this, and a refusal says which key would allow it. botd hands each agent it runs a built-in `botd` skill, built for the session when it opens, that says what botd is, which bot the agent is and what it may change, and points it at `botd help --agent`. The skill is given to the agent the way its harness takes it ([the table](./harnesses.md#the-botd-skill) says how) and is never written into your project. chief's own file is in [Configuration](./configuration.md#chief).

## Have your own agent run `botd`

Claude Code, Codex or any other agent with a shell can set up botd from outside it. `botd help --agent` prints the full command reference, generated from `botd` itself. Point your agent at it:

```sh
claude "Run botd help --agent, then set up a bot named writer that drafts posts and reports to chief."
```

An agent outside botd runs `botd` as you, with your rights, so no access check applies to it. Its changes are in `botd log` with their diffs, like everyone's. An agent that botd runs for a bot is told apart by the process it runs in, and its calls are held to that bot's `[access]`. botd gives that agent the `XDG_*` folders it runs with, so its `botd` finds the same server, and a change from an agent is never made on the files when no server answers.

## Edit the files

Every setting is a TOML file under `~/.config/botd/`: `config.toml`, one file per bot in `bots/`, and one per preset, routine and workflow. Open them in your editor. [Layering and reload](./configuration.md#layering-and-reload) says when each change applies. An invalid edit is reported with its file and line, and botd keeps the last valid file. `botd paths` prints where each file lives, and [Configuration](./configuration.md) lists every key.

To change one key from the shell:

```sh
botd config set bots.default writer
```
