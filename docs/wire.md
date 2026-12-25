---
title: Wire
description: Connect a client to botd over Wire. Learn what the first exchange tells you and how a subscription keeps a view up to date.
mode: custom
---

<div class="botd-home">

## Build on Wire

[Send a hello](./protocols/index.md#connect-a-client) to [botd](./botd.md) over [Wire](./specs/wire/index.md). The reply identifies the server and your role. This exchange starts no task.

To follow work from another client, [subscribe](./specs/wire/index.md#shape-of-a-connection) for a snapshot and the changes that follow it.

## Read the bot directory

On a [paired observer device](./join.md), run `botd --host nas bots --json` with your verified host name in place of `nas`. Count the entries in the returned list. An empty list means zero public bots. This check starts no work.

If the request fails, leave the count unknown. The [local operator inventory](./specs/wire/contacts.md#administrative-inventory) can include private bots.

Building a client? Send [`list_contacts`](./specs/wire/contacts.md#choose-a-bot) and count only a valid reply. See the [SDK directory calls](https://github.com/odonckers/botlib#authenticated-bot-directory).

[Reconnect and resume a Wire stream](./specs/wire/framing.md#reconnecting-a-client) · [Choose an SDK](./libraries.md)

</div>
