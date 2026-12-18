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

We think AI agents should be as basic to a computer as files and networks: shared by every program, open to anyone through published protocols, and remembering in a place the people who own the data control. botd is that service. [Why botd is a daemon](./why.md) makes the case.

botd runs in the background on your machine and drives the coding agents you already have, starting with Claude Code. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work.

`bot` attaches from any terminal, on that machine or another. Or write your own front end: the protocols between the daemon, its front ends and its agents are published here as specifications. [Concepts](./concepts.md) names its parts, [A day with botd](./workflows/index.md) shows how you work with it, and [How botd fits together](./architecture.md) draws the layers and protocols.

> **Status: early.** Sessions, bots, tasks and memory work today. [Status](./status.md) says what works and what comes next.

botd is under the MIT license. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](./brand.md) has the botd mark and how to use it.
