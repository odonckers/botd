---
title: Bots for a household
description: "Where botd is going: a family's bots on a home server, on inference you chose, with rules you wrote and a record you can read."
---

> **Partly built.** One person's bots on a home server, on a provider you chose, with access rules, approvals and the activity log, work today. Family members as people a bot knows, and a phone app to talk from, come later. [What works today](#what-works-today) has the detail.

botd's goal is a system you can trust with real parts of your life, not only with code. This page shows the setup we build toward: a family's bots on the home NAS.

One bot, `ledger`, keeps the household budget. It reads the bank exports you drop in a folder, sorts each charge, and watches the bills. You ask it what changed this month. Your kids ask it how much is left for the trip, and it answers, but it shows them only the totals you chose. The family can also ask it together, in one group chat where everyone sees the answer. Another bot plans meals, and a third keeps the family calendar. chief coordinates them, as it does on your laptop.

Handing a bot your finances is only sane if you hold every part of it. botd is built so that you do.

```mermaid
flowchart LR
  subgraph nas["Home server or NAS"]
    botd["botd"]
    mem[("botd-mem: plain files")]
    log[("activity log")]
    chief["chief"]
    ledger["ledger: the budget"]
    meals["meals"]
    botd --- mem
    botd --- log
    botd --- chief & ledger & meals
  end
  you["You: bot, in a terminal"] -- "owner" --> botd
  kids["The kids: a phone or a launcher"] -. "members, later" .-> botd
  botd -- "your API key" --> provider[("An inference provider you chose, or a model on your own network")]
```

## What you hold

- **The machine.** botd runs as a service on a computer you own: a laptop, a home server, or a NAS through Docker. Its data, its memory and its log stay on that machine.
- **The inference.** botd's own agent loop calls the provider you configure, with your own API key, and runs the tools itself. Pick a provider whose terms you trust, or run a model on your own network so the numbers never leave the house. Changing provider is one line of config, and the bots, their memory and their history stay. See [Harnesses](./harnesses.md#providers).
- **The rules.** Each bot's file says what it may do and whom it may reach, in an [`[access]` table](./configuration.md#access). Nothing is open by default. A bot can never give itself or another bot more access, and any change to access waits for your yes.
- **The gates.** `ask_before` lists the steps that wait for you, such as starting a session or messaging another bot. Permission modes decide whether a bot stops to ask before every edit or command. `tools` in a [preset](./configuration.md#preset-files) limits the workers a bot starts to the kinds of tool they need: a worker that only reads the bank exports gets `read`, and no `shell` or `web`.
- **The record.** Every prompt, reply, tool call and decision is a row in the [activity log](./commands.md#botd-log), with a time, scoped to the bot. You can read exactly what `ledger` looked at and what it said, and so can `ledger`, which keeps it honest about what it did.
- **The memory.** What a bot remembers is plain Markdown in botd-mem's folder. You can read it, fix it with [`botd memory`](./commands.md#botd-memory), or make it forget.

## Why not Claude Code or Codex

Claude Code can use a personal plan login. The [native Codex profile](./harnesses.md#codex) is restricted to one local owner in the experimental build. A plan login serves only the person who signed in, and the agent runs its own loop under its vendor's rules. That fits one person working on their own machine. It does not fit bots a family shares. Household bots run on botd's own loop, or an ACP agent, with an API key the household holds. [Harnesses](./harnesses.md#fallbacks) says more.

## A household bot, in files

The provider, once, in `config.toml`. This one uses Fireworks AI. Any [provider](./harnesses.md#providers) works the same way:

```toml
[providers.fireworks]
api = "openai"
base_url = "https://api.fireworks.ai/inference/v1"
key_file = "~/.config/botd/keys/fireworks"
model = "accounts/fireworks/models/<model>"

[profiles.home]
harness = "botd"
provider = "fireworks"
```

With no `default_model` set, every bot and session runs on `home`, because a profile on botd's own loop comes before an ACP agent or a fallback.

The bot, in `bots/ledger.toml`:

```toml
description = "Keeps the household budget."
instructions = """
You keep our household budget. Bank exports land in ~/budget/inbox as CSV.
Sort each charge into the categories in ~/budget/categories.md and keep
~/budget/2027.md up to date. Tell me when a bill is late or a category is
over. Never move money. Never send anything out of the house.
"""
permission_mode = "approval_required"

[access]
reports_to = "chief"
talk_to = ["manager"]
```

And a soul in `bots/ledger.soul.md` that says how it talks: plainly, without judgement, and never with more detail than the person asking may see.

## What works today

| Part | Today |
| --- | --- |
| botd on a home server or NAS, as a service or in Docker | Works. You reach it from your laptop with [`botd --host`](./commands.md#botd-bridge) over SSH. |
| botd's own loop on Mistral, Fireworks AI or any OpenAI-compatible provider | Works. |
| Bots, souls, memory, tasks, access rules, `ask_before`, the activity log | Work. |
| Routines that read a folder or a bank export on a schedule | Planned for milestone 6. Until then, ask the bot. |
| Phones and launchers reaching the NAS over your tailnet | Works, with [paired TCP](./commands.md#botd-pair). Each device pairs with a one-time code and can be revoked. |
| Family members as people a bot knows, each with what they may ask | Planned for milestone 10, with [members on a shared daemon](https://github.com/odonckers/botd/blob/main/plans/machines.md#bots-a-team-shares). Until then, the daemon has one person: its owner. |
| Each person talking to a bot alone, and the family in one group chat with it, each seeing only what you chose | Planned for milestone 10, with [chats with a bot](https://github.com/odonckers/botd/blob/main/plans/chats.md). |

Today the household setup is the owner's: you run the bots and talk to them. Letting the rest of the family in safely needs botd to know who is asking, and that is the part still to build.
