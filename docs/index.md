---
title: botd, a backing daemon for bots
description: "botd runs your own bots on inference you choose and machines you control, open to any front end or agent through published protocols, with memory you own."
mode: custom
---

<div class="botd-hero">
<svg class="botd-face" viewBox="0 0 32 32" role="img" aria-label="The botd mark, a screen whose eyes are a block cursor and an underline cursor"><path class="tile" d="M8 4h16a6 6 0 0 1 6 6v12a6 6 0 0 1-6 6H8a6 6 0 0 1-6-6V10a6 6 0 0 1 6-6z"/><rect class="eye block" x="8" y="9" width="6" height="9"/><rect class="eye under" x="18" y="14" width="6" height="4"/></svg>
<h1>botd</h1>

Your own bots, on your own inference, on machines you control. botd runs your agents as a service of your system that any front end, program or other agent can reach through open protocols, with memory that belongs to you.

[Install botd](./install.md) [Why a daemon](./why.md)

</div>

botd runs in the background on your laptop, a home server or a NAS. It runs the agent loop itself and calls the inference provider you choose with your own key: Mistral, Fireworks AI, a model server on your own network, or any OpenAI-compatible API. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. [botui](https://github.com/odonckers/botd-tui) attaches from any terminal, and anything else can attach through the published protocols.

The goal is a system you can trust with real parts of your life. Picture a family's bots on the home NAS: one keeps the budget, and the kids can ask it how much is left for the month, because you set what each person may ask, and you can read everything each bot did. [Bots for a household](./household.md) shows that setup.

botd can also drive any agent that speaks the open Agent Client Protocol, such as Mistral Vibe or Goose. When neither path fits, it falls back to Claude Code or Codex on their own sign-in, which suits one person on their own machine. See [Harnesses](./harnesses.md).

## Where to start

The docs have four sections, in the order most readers need them:

- **[Basics](./basics.md)**: install botd, hand a bot its first task, set up your bots, and work with them day to day.
- **[Architecture](./concepts.md)**: the parts botd is made of, [why it is a daemon](./why.md), [bots for a household](./household.md), and its layers and protocols.
- **[Reference](./reference.md)**: every command, setting, harness and file, and the glossary, for looking something up.
- **[Protocols](./protocols/index.md)**: build your own front end, daemon or memory server, and the specifications each one follows.

Contributing? [CONTRIBUTING.md](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md) says how to send a change.

> **Status: early.** Sessions, bots, tasks and memory work today. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works and what comes next.

botd is under the MIT license. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](https://github.com/odonckers/botd/blob/main/BRAND.md) has the botd mark and how to use it.
