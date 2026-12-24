---
title: Get started
description: Choose the right instructions for your botd installation, try the terminal offline or connect to an existing server.
---

[botd](./botd.md) runs tasks on your machine or a server you can reach.

- **Explore offline.** [Try Pulse](./clients.md#try-pulse) with a sample request. You need no server or model.
- **Join an existing server.** Ask the operator for [connection details](./server.md#remote-access), then [choose a client](./clients.md).
- **Run your own server.** [Install botd](./install.md) on the machine where you want the work to run.

<a id="choose-a-version"></a>

## Check your installation

Check which commands your shell uses.

```sh
botd --help
```

- **Bundled client** with a separate `bot` command. [Connect a model](https://github.com/odonckers/botd/blob/v0.2.0/docs/setup.md#connect-a-model), then [run your first task](https://github.com/odonckers/botd/blob/v0.2.0/docs/first-task.md).
- **Source build** with `botd serve`. [Continue below](#try-the-source-version).

If you have both, [compare the commands](./upgrading.md#what-changed) first.

## Try the source version

1. [Connect a model](./setup.md#connect-a-model) or [configure an ACP agent](./harnesses.md#acp-agents).
2. [Run your first task](./first-task.md) and find it again by ID.
3. [Open a conversation](./clients.md#open-a-conversation) with the same bot.
