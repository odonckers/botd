---
title: Bots, tasks and conversations
description: Choose between a conversation with a bot, a task you can track and a session in a folder. See how worker threads contribute to the same task.
---

Suppose you want to know which files take up the most space in a folder. For a quick answer, open a [session](#sessions). For a report you can track and come back to, give a bot a [task](#tasks-and-threads). To discuss what to do with the report, talk to the bot in its usual conversation.

## The daemon

The [botd daemon](./setup.md) runs in the background. It keeps the conversations and tracks the work on that machine. Closing a window leaves the daemon running. Stopping the daemon can [interrupt a turn](./turn-lifecycle.md#what-survives-a-disconnect).

## Front ends

A client gives you a view of the daemon. Two clients connected to the same daemon can follow the same task. If a task seems to be missing when you switch machines, check which daemon each client reached.

## Bots

A bot has a name and a **standing thread**. This is the conversation you return to, even after a task ends. The [bot file](./configuration.md#bot-files) sets its instructions. An optional [soul](./souls.md) describes its voice and values.

A bot can draw on [memory](./commands.md#botd-memory) across turns. A preference like “show sizes in megabytes” belongs there. The list of files from a particular run belongs with that task.

## Tasks and threads

A **task** tracks a goal. Its brief describes the work, its journal records progress and its outcome tells you how it ended. [`botd run`](./commands.md#botd-run) gives the task to a bot. Keep the task ID to [look up the result](./commands.md#botd-task).

A **thread** holds one conversation. Each exchange in it takes a turn. A thread runs one turn at a time. The bot can start separate worker threads to inspect different folders. A worker can finish its part while the report is still in progress.

### Task order

Suppose one task collects file sizes and another writes the report. You can [set the order](./commands.md#botd-task) so the report waits for the measurements before it starts. Or let the bot draft the outline right away and require the measurements before it finishes.

If collection fails or you cancel it, the report still waits. Only successful completion satisfies the dependency.

## Bots working together

A message asks another bot a question. A [handoff](./specs/agent-tools.md#hand_off_task) creates a separate task for the receiving bot. The sender gets the outcome.

**Cancelling the original task leaves delegated work running.** The same holds if the original task fails. To stop the delegated task, [cancel it separately](./commands.md#botd-task) using its own ID.

The bot’s [access rules](./configuration.md#access) distinguish these actions. Permission to send a message alone does not grant permission to delegate.

## Agents using `botd`

An agent can ask botd to act through the [agent tools](./specs/agent-tools.md). For example, a handoff can require your approval. The [decision queue](./commands.md#botd-decide) shows what the bot wants to do. You can decline that step without giving up the conversation.

## Sessions

A plain session gives you one agent in a project folder. It has its own thread, with no assigned bot or task. You can return to its history. For a single question from the command line, see [`botd ask`](./commands.md#botd-ask).

## Harnesses, profiles and providers

A [profile](./harnesses.md) selects how the agent runs. The **harness** runs the turn. With the botd harness, a **provider** answers model requests. With an Agent Client Protocol (ACP) profile, an external agent runs the loop.

## Next

[Hand a bot its first task](./first-task.md) and find the result by ID. For ongoing work, see [Work with bots](./working-with-bots.md).
