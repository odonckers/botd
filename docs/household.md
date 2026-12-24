---
title: Who can see a household budget?
description: Use a family trip budget to understand what a paired device can read, where a model sees private data and why sharing a balance takes care.
---

Imagine a bot named `ledger`. You ask it how much is left for a family trip. You want everyone to see the answer, but only you should see individual purchases.

**Pairing a tablet as an observer would expose too much.** An observer can read tasks and tool results. A purchase could appear in either, even if the final reply shows only a total.

## What you hold

Running [botd on your own server](./server.md) lets you choose where the files live. A model request can still carry file contents to a [provider](./harnesses.md#providers). A local file path tells you where the data starts. Follow the request to see who else receives it.

## A household bot, in files

Suppose the family started with $500 and spent $125. The only figure everyone needs is **$375 remaining**. For that audience, share a separate summary containing just the balance. Keep the purchase list and the conversation that produced the summary private.

A [bot file](./configuration.md#bot-files) can tell `ledger` to answer briefly. Its [access rules](./configuration.md#access) govern requests through botd. Neither prevents a shell command from reading files available to the account running it. Keep private files out of reach of any process that should see only the summary.

## Why not Claude Code or Codex

A personal sign-in identifies the account running an agent. It cannot tell which family member picked up the tablet. The same problem applies to a shared API key. Check the [harness and account terms](./harnesses.md#fallbacks) separately from device access.

## What works today

An ordinary [paired device](./commands.md#botd-pair) acts for its owner. An operator can send work using the daemon’s accounts. An observer can also read memories unless the daemon uses [scoped memory credentials](./specs/memory.md#stable-bot-identities-on-a-scoped-socket). Neither role limits the view to a single figure.

[Wire guest invitations](./specs/wire/tcp.md#directory-guests) identify a separate person and restrict which bots they can find. The invitation alone grants no chat, history or memory access. A [single-use proposal](./specs/wire/tcp.md#single-use-task-proposals) needs a separate grant.

Before sharing a device, compare the [device roles](./specs/wire/tcp.md#roles) with what its holder should see. For the trip question, share the summary and keep the device credentials private.
