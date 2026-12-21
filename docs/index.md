---
title: botd, a backing daemon for bots
description: "botd runs your own bots on inference you choose and machines you control, open to any front end or agent through published protocols, with memory you own."
mode: custom
---

<div class="botd-hero">
<svg xmlns="http://www.w3.org/2000/svg" class="botd-mark" aria-hidden="true" viewBox="0 0 32 32"><g transform="translate(0 0) scale(1.0)"><path fill-rule="evenodd" fill="currentColor" d="M11 2H21C27 2 30 5 30 11V21C30 27 27 30 21 30H18Q17.5 30 17 29.5L15 27.5Q14.5 27 14 27.5L12 29.5Q11.5 30 11 30C5 30 2 27 2 21V11C2 5 5 2 11 2Z M9.5 10H13Q14.5 10 14.5 11.5V18.5Q14.5 20 13 20H9.5Q8 20 8 18.5V11.5Q8 10 9.5 10Z M19.3 16.4H22.7A1.8 1.8 0 0 1 22.7 20H19.3A1.8 1.8 0 0 1 19.3 16.4Z"/></g></svg>
<h1>botd</h1>

Run bots on a machine you control. Choose the model, decide what tools may do and keep the memory files.

[Get started](./basics.md) [Explore the components](./architecture.md#repositories)

</div>

Start a task on your laptop and follow it from another client. The daemon owns the work, so closing a terminal leaves the task running on the server. If a tool needs your approval, you can return to the decision later. [Follow a turn](./turn-lifecycle.md) from your message to the recorded result.

## Where to start

- **[Get started](./basics.md)** with the [published release or a source build](./install.md). The command names differ.
- **[Use clients](./clients.md)** to open a conversation, check a tool result or answer a decision.
- **[Run a server](./server.md)** on your computer or a NAS, connect a model, pair a device and back up the history.
- **[Understand the architecture](./concepts.md)**, from [why a daemon](./why.md) to [how the layers fit](./architecture.md).
- **[Build integrations](./protocols/index.md)** with a [client library](./libraries.md) or the published protocols.
- **[Look up a reference](./reference.md)** for commands, settings, harnesses and wire formats.

## Contribute

Find the [repository for your change](./architecture.md#repositories), check [what works today](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) and read [how to contribute](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md). For the longer-term goal, see [Bots for a household](./household.md).

botd is under the MIT license. See [LICENSE](https://github.com/odonckers/botd/blob/main/LICENSE). The [brand page](https://github.com/odonckers/botd/blob/main/BRAND.md) has the botd mark and how to use it.
