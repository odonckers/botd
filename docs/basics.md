---
title: Get started
description: Try a sample file request in Pulse without a server, accept an invitation or install botd and run your first task.
---

- [Try Pulse offline](https://github.com/odonckers/pulse#try-pulse-offline). Build the terminal preview and deny a sample file request. No server or model needed.
- [Join a server](./join.md). Use an invitation from the operator.
- [Install botd](./install.md). Run tasks on your own machine or [in Docker](./docker.md).

<a id="choose-a-version"></a>

## Check your installation

Already installed? Check which commands your shell uses.

```sh
botd --help
```

- **Bundled client** with a separate `bot` command. [Connect a model](https://github.com/odonckers/botd/blob/v0.2.0/docs/setup.md#connect-a-model), then [run your first task](https://github.com/odonckers/botd/blob/v0.2.0/docs/first-task.md).
- **Source build** with `botd serve`. [Continue below](#run-a-task-locally).

If you have both, [compare the commands](./upgrading.md#what-changed) first.

<a id="try-the-source-version"></a>

## Run a task locally

1. [Connect a model](./setup.md#connect-a-model) or [configure an ACP agent](./harnesses.md#acp-agents).
2. [Run your first task](./first-task.md) and save its ID.
3. [Open a conversation](./clients.md#open-a-conversation) with the same bot.

[Resume a task](./first-task.md#resume-a-task) · [Get help](./help.md)
