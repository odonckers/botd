---
title: Status
description: What botd can do today, what is being built, and which milestone brings the rest. The one place the docs keep status.
---

botd is early and moving fast. This page is the one place the docs say what works. Other pages show a short note at the top when they describe something that is not built yet, and link here.

The [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md) says what each milestone holds and in what order they come.

## What works today

| Feature | Notes | Docs |
| --- | --- | --- |
| The daemon and its user services | `botd service install` for `botd` and `botmemd`, `botd status`, and `bot` starting the daemon when none runs. | [Install](./install.md) |
| Sessions | `bot`, `bot new`, `bot attach --session` and `--thread`, and `bot sessions` with `--grep`. | [Install](./install.md#start) |
| Quick questions | `bot ask`, and resuming any session by id. `tools` in a profile is honored by the Claude Code driver only. | [Ask a quick question](./ask.md) |
| Bots | chief written on the first start, bot files, standing threads, souls, and a priming before every turn. | [Talk to and change a bot](./bots.md), [Give a bot a soul](./souls.md) |
| Tasks | `bot run`, `bot capture`, `bot decide`, `bot tasks` and `bot task`, worker threads, subtasks and decisions an agent raises. | [Hand work to a bot](./tasks.md) |
| Memory | botmemd, the memory protocol, Priming, and `bot memory` to see and fix what a bot remembers. | [Manage a bot's memory](./memory.md) |
| Activity log | Every step in PostgreSQL, read with `bot log`, scoped per bot. | [Read the activity log](./log.md) |
| Providers | Claude Code, and Agent Client Protocol agents such as Mistral Vibe. | [Providers](./providers.md) |
| The TUI | The main pane, the task pane, the picker, the command palette, `^x` pane keys and vim in the composer. | [Keys and the look of the TUI](./keys.md) |
| Project trust | `bot project trust` and `untrust`. | [Install](./install.md#trust-a-project) |
| Configuration | TOML files, layering and live reload, and `bot config`. | [Configuration](./configuration.md) |

## Being built in milestone 3

| Feature | Docs |
| --- | --- |
| Bot access rules (`[access]`), approval gates (`ask_before`) and bots that message one another | [Configuration](./configuration.md#access) |
| Agents that configure botd with `bot`, and `bot help --agent` | [Set up botd](./setup.md) |
| `bot soul edit`, `bot soul show` and the `[access] soul` setting | [Give a bot a soul](./souls.md) |
| `bot backup` and `bot restore` | |

## Planned

| Feature | Milestone | Docs |
| --- | --- | --- |
| A tab per bot in Rex, tool splits and a capture key | 4 | [A tab per bot in Rex](./workflows/rex.md) |
| The `[tools]` settings for diff, Git, Markdown and files | 4 | [Tools that work well with botd](./tools.md) |
| Notifications from the daemon | 4 | [Configuration](./configuration.md#notify) |
| File links and the task archive | 5 | [Files a task touched](./files.md) |
| Routines, webhooks and scripts | 6 | |
| Remote attach with `bot bridge` | 7 | [Working across machines](./workflows/machines.md) |
| The Codex driver, Git checkpoints and worktrees, profiles and workflows | 8 | [Providers](./providers.md) |
| Linked daemons and shared bots | 10 | [Working across machines](./workflows/machines.md) |
| A Linux desktop for bots | 11 | |
| Skills and the marketplace | 12 | [Skills](./skills.md), [Marketplace](./marketplace.md) |
| The `api` and `pi` drivers, and the Mistral API | 13 | [Providers](./providers.md) |

## Specifications

Each specification is a draft and can change before botd's first release.

| Specification | Version |
| --- | --- |
| [Wire protocol](./specs/wire/index.md) | 1, draft |
| [Agent tool endpoint](./specs/agent-tools.md) | draft |
| [Priming](./specs/priming.md) | 0.6-draft |
| [Memory protocol](./specs/memory.md) | 0.1, draft |
