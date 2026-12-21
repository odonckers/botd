---
title: botd, a backing daemon for bots
description: "botd runs your own bots on inference you choose and machines you control, open to any front end or agent through published protocols, with memory you own."
mode: custom
---

<div class="botd-hero">
<svg class="botd-face" viewBox="0 0 32 32" role="img" aria-label="The botd mark, a screen whose eyes are a block cursor and an underline cursor"><path class="tile" d="M8 4h16a6 6 0 0 1 6 6v12a6 6 0 0 1-6 6H8a6 6 0 0 1-6-6V10a6 6 0 0 1 6-6z"/><rect class="eye block" x="8" y="9" width="6" height="9"/><rect class="eye under" x="18" y="14" width="6" height="4"/></svg>
<h1>botd</h1>

Run bots on a machine you control. Choose the model, decide what tools may do and keep the memory files.

[Get started](./basics.md) [Explore the components](./architecture.md#repositories)

</div>

Start a task on your laptop and follow it from another client. The daemon owns the work, so closing a terminal leaves the task running on the server. If a tool needs your approval, you can return to the decision later. [Follow a turn](./turn-lifecycle.md) from your message to the recorded result.

## What do you want to do?

- **[Get started](./basics.md)** with the [published release or a source build](./install.md). The command names differ.
- **[Use clients](./clients.md)** to open a conversation, check a tool result or answer a decision.
- **[Run a server](./server.md)** on your computer or a NAS, connect a model, pair a device and back up the history.
- **[Understand the architecture](./concepts.md)**, from [why a daemon](./why.md) to [how the layers fit](./architecture.md).
- **[Build integrations](./protocols/index.md)** with a [client library](./libraries.md) or the published protocols.
- **[Look up a reference](./reference.md)** for commands, settings, harnesses and wire formats.

## Contribute

Find the [repository for your change](./architecture.md#repositories), check [what works today](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) and read [how to contribute](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md). For the longer-term goal, see [Bots for a household](./household.md).

botd is under the MIT license. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](https://github.com/odonckers/botd/blob/main/BRAND.md) has the botd mark and how to use it.
