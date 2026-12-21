---
title: Basics
description: "Choose between the bundled botd release and current source, connect a model, and give chief a first task on your own machine."
---

Already have a daemon? [Choose a client](./clients.md) and connect to it. You only need to install a server on the machine that will run your tasks.

## Choose a version

- **Published v0.2.0** includes the `bot` client. [Install with Homebrew](./install.md#install-with-homebrew) or [use Docker](./docker.md). Then [start the bundled client](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start).
- **Current source** uses `botd` for the CLI and `botui` for the terminal. The examples on this site follow source unless they name a release. [Compare the commands](./upgrading.md#what-changed).

## Try the source version

1. [Build botd](./install.md#build-from-source) on macOS or Linux with PostgreSQL 16 or newer.
2. [Connect a model](./setup.md#connect-a-model) or [choose an ACP agent](./harnesses.md#acp-agents). Use a folder you trust.
3. [Install botui](./clients.md#botui) and [hand chief a first task](./first-task.md). Then [follow the work](./working-with-bots.md).

To see where each piece runs, start with [Architecture](./concepts.md) and the [component map](./architecture.md#repositories).
