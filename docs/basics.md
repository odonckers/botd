---
title: Get started
description: Choose the right instructions for your botd installation, try the terminal offline or connect to an existing server.
---

[botd](./botd.md) runs tasks on your machine or a server you can reach.

- **Explore offline.** [Try Pulse](./clients.md#try-pulse) on Linux with a sample request. You need no server or model.
- **Join an existing server.** Ask the operator for [connection details](./server.md#remote-access), then [choose a client](./clients.md).
- **Run your own server.** [Install botd](./install.md) on the machine where you want the work to run.

## Choose a version

Check which commands your shell uses.

```sh
botd --help
```

If you see `serve`, continue below. If your installation uses a separate `bot` command, follow the [bundled client tutorial](https://github.com/odonckers/botd/blob/v0.2.0/docs/first-task.md). If you see both, [check your installation](./upgrading.md#what-changed) first.

## Try the source version

1. [Connect a model](./setup.md#connect-a-model) or [configure an ACP agent](./harnesses.md#acp-agents).
2. [Run your first task](./first-task.md) and find it again by ID.
3. [Open a conversation](./clients.md#open-a-conversation) with the same bot.
