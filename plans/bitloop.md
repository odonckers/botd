---
title: Embedding an agent loop
description: Separate a model conversation inside an app from work managed by a daemon.
---

## Why a library

An app can run a conversation directly with a model provider. It needs a client connection to reach a bot, submit work or answer a daemon’s request for approval. The two paths have different owners for state and permissions.

<a id="what-bitloop-is"></a>

## What the loop owns

The [botd harness](../docs/harnesses.md#the-botd-harness) uses `botd-loop` for the model conversation. The host supplies tools, controls access and handles approval. Scheduling, task state and committed decisions stay with botd.

## How it reads

Use Heme’s [conversation file specification](https://github.com/odonckers/heme/blob/main/docs/conversation.md) to interpret a saved model exchange. Use [Wire](../docs/specs/wire/index.md) to follow a thread on the daemon. A local conversation file cannot restore a task or authorize a tool call.

## Where it lives

[Heme](https://github.com/odonckers/heme) houses the loop packages. The [experimental harness](../docs/heme.md) has its own scope. For a client that only needs to reach a daemon, choose a [client package](https://botd.sh/libraries).

## What changes in botd

Keep the loop independent of the event store. Expose bot actions through the [agent tool endpoint](../docs/specs/agent-tools.md) so other harnesses can request the same actions.

## What the phone needs from botd

A phone can connect over [paired TLS](../docs/specs/wire/tcp.md). The combined CLI creates a private invitation with [`botd pair`](https://botd.sh/commands#botd-pair). The invitation belongs to the device setup flow. Keep it out of conversations and logs.

<a id="in-what-order"></a>

## Checks for an embedded client

- Confirm that a direct conversation stays separate from the daemon’s task history.
- Refuse a tool call and verify the tool never runs.
- Reconnect to a daemon thread and verify the recorded decision without submitting it again.
