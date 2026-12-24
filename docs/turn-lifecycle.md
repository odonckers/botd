---
title: How a turn runs
description: Follow a request from the queue to the final reply. Learn what survives a lost connection and how to check a command before sending it again.
---

You ask an agent to write a report. A command starts, then your terminal disconnects. **The command can still finish.** Before sending the request again, open the same [thread](./concepts.md#tasks-and-threads) and check the outcome. A second request could write the report twice.

## Who does the work

The client sends your message to botd. If a turn is already running, your message can wait for the next turn or steer the current one. With [steering](./harnesses.md#the-botd-harness), the agent can use your follow-up before it finishes. If the harness declines, botd queues the message.

When the thread is ready, the [harness](./harnesses.md) runs the turn. The agent can request tools and use their results to write a reply. If a command needs your approval, the turn can pause until you answer.

## What survives a disconnect

Closing the client stops updates to that window. It sends no instruction to interrupt the turn. A request for approval can still be waiting when you return.

When you reconnect, the client catches up or loads a fresh view of the thread. Live output can disappear even when the command succeeded. [Wire](./specs/wire/index.md) lets clients fetch a stored result separately.

If the daemon itself stops, a turn in progress can be interrupted. A turn that was already finishing keeps its outcome.

**An interruption can leave changes on disk.** The server creates no automatic Git checkpoint at the end of a turn. Check the report itself before you retry, even if the agent never sent a final reply.

## Which record to read

The thread shows what happened to your request. The [task](./commands.md#botd-task) shows whether the larger job finished. For example, a worker may have written the report while another worker is still checking the figures.

## Check one turn

If the thread shows a command but no reply, look for its result and any outstanding approval. An empty preview tells you nothing about the exit code. On the daemon host, the owner can use [`botd log`](./commands.md#botd-log) to investigate a refusal or a tool failure. Paired devices cannot query that log.

### Cross-check with PostgreSQL

The event history in PostgreSQL lets botd rebuild the thread. The activity log adds details such as time spent waiting for a model. Activity can be pruned or dropped under load. A missing activity row alone cannot establish that the command never ran.

For the client side of recovery, see [Interrupt a turn or reconnect](./clients.md#interrupt-a-turn-or-reconnect). For the server side, see [Layers and protocols](./architecture.md#the-layers).
