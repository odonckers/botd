---
title: botd, a backing daemon for bots
description: botd runs AI agents as a service of your operating system, open to any front end or agent through published protocols, with memory you own.
mode: custom
---

<div class="botd-hero">
<svg class="botd-face" viewBox="0 0 32 32" role="img" aria-label="The botd mark, a screen whose eyes are a block cursor and an underline cursor"><path class="tile" d="M8 4h16a6 6 0 0 1 6 6v12a6 6 0 0 1-6 6H8a6 6 0 0 1-6-6V10a6 6 0 0 1 6-6z"/><rect class="eye block" x="8" y="9" width="6" height="9"/><rect class="eye under" x="18" y="14" width="6" height="4"/></svg>
<h1>botd</h1>

Agents as a part of your operating system, not an app. botd runs your agents as a service that any front end, program or other agent can reach through open protocols, with memory that belongs to you.

[Install botd](./install.md) [Why a daemon](./why.md)

</div>

botd runs in the background on your machine and drives the coding agents you already have, starting with Claude Code. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. `bot` attaches from any terminal, and anything else can attach through the published protocols.

## Where to start

The docs have four sections, in the order most readers need them:

- **[Basics](./basics.md)**: install botd, hand a bot its first task, set up your bots, and work with them day to day.
- **[Architecture](./concepts.md)**: the parts botd is made of, [why it is a daemon](./why.md), and its layers and protocols.
- **[Reference](./reference.md)**: every command, setting, harness and file, and the glossary, for looking something up.
- **[Protocols](./protocols/index.md)**: build your own front end, daemon or memory server, and the specifications each one follows.

Contributing? [CONTRIBUTING.md](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md) says how to send a change.

> **Status: early.** Sessions, bots, tasks and memory work today. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works and what comes next.

botd is under the MIT license. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](https://github.com/odonckers/botd/blob/main/BRAND.md) has the botd mark and how to use it.
