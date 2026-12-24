---
title: Why run a daemon?
description: See why botd keeps work on the host, how that lets you switch clients and what choosing a model provider means for your files and memories.
---

You start a report in a terminal and close the window before it finishes. Later, you want to check the result from another machine. Where should the report’s history live?

<a id="agents-belong-to-the-system-not-to-an-app"></a>

## One conversation across clients

With [botd](./concepts.md#the-daemon), the machine doing the work keeps the record. Another authorized client can open the same conversation. A script can submit work and a person can review the outcome in a different client.

That choice has a cost. The host must stay awake and reachable for you to follow the work remotely. If it stops, the [turn can be interrupted](./turn-lifecycle.md#what-survives-a-disconnect).

<a id="your-own-inference-your-own-system"></a>

## Who sees the report

Choosing a terminal and choosing who sees the report are separate decisions. The [botd harness](./harnesses.md#why-botd-keeps-its-own-loop) sends model requests to the provider you configure. An [ACP agent](https://agentclientprotocol.com) manages its own model calls. Check where that agent sends data before giving it sensitive files.

## Memory belongs to whoever owns the data

Suppose the agent should remember that you prefer weekly figures. You might want to keep that preference when you change providers, or correct it without editing old reports.

An independent [memory service](./specs/memory.md) makes both possible. You can [inspect or edit a memory](./commands.md#botd-memory) separately from the conversation. Removing a memory leaves earlier messages and copies already sent to a provider intact.

## Open protocols and open endpoints

A client author needs a reliable way to ask what happened during a disconnect. A memory server author needs to know what context a bot needs for the next turn. Publishing [Wire](./specs/wire/index.md) and [Priming](./specs/priming.md) lets each build against the part they need.

## What this asks of botd

When two clients show the same approval, the daemon has to decide whether it is still open. A client that missed the answer needs a way to catch up. Keeping decisions with the work gives both clients one record to consult.

<a id="where-this-leads-bots-you-can-trust-at-home"></a>

## Sharing a computer at home

A shared record also raises a privacy question. If a second person can read the report, can they see the inputs too? [The household budget example](./household.md) shows why the distinction matters.

## Where it stands

Check [project status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) for availability. To see the model in practice, [hand a bot its first task](./first-task.md).
