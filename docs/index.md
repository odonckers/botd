---
title: botd, a backing daemon for bots
description: botd runs AI agents as a service of your operating system, open to any front end or agent through published protocols, with memory you own.
mode: custom
---

<div class="botd-hero">
<svg class="botd-face" viewBox="0 0 32 32" role="img" aria-label="The botd mark, a screen whose eyes are a block cursor and an underline cursor"><path class="tile" d="M8 4h16a6 6 0 0 1 6 6v12a6 6 0 0 1-6 6H8a6 6 0 0 1-6-6V10a6 6 0 0 1 6-6z"/><rect class="eye block" x="8" y="9" width="6" height="9"/><rect class="eye under" x="18" y="14" width="6" height="4"/></svg>
<h1>botd</h1>

Agents as a part of your operating system, not an app. botd runs your agents as a service that any front end, program or other agent can reach through open protocols, with memory that belongs to you.

[Install](./install.md) [Why a daemon](./why.md)

</div>

botd runs in the background on your machine and drives the coding agents you already have, starting with Claude Code. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. `bot` attaches from any terminal, and anything else can attach through the published protocols.

## Where to start

- **Trying botd?** [Install](./install.md) it, then [hand your first task to a bot](./first-task.md).
- **Deciding whether it is for you?** [Why botd is a daemon](./why.md) makes the case, and [Concepts](./concepts.md) names the parts.
- **Getting something done?** [Working with bots](./working-with-bots.md) shows how a day goes, and [Commands](./commands.md) lists every command `bot` has.
- **Looking something up?** [Reference](./reference.md) has every setting and key.
- **Building your own front end, daemon or memory server?** [Build on botd](./build/index.md) starts you off, and the [Specifications](./specs/index.md) define each protocol botd speaks.
- **Contributing?** [Layers and protocols](./architecture.md) draws the layers, and [CONTRIBUTING.md](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md) says how to send a change.

> **Status: early.** Sessions, bots, tasks and memory work today. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works and what comes next.

botd is under the MIT license. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](https://github.com/odonckers/botd/blob/main/BRAND.md) has the botd mark and how to use it.
