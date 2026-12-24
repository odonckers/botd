---
title: botd, a self-hosted daemon for bots
description: Run bots on your own server. Follow a task from another terminal, try Pulse or build a client with the open Wire protocol.
mode: custom
---

<div class="botd-home">
<div class="botd-paths">
<div>

## Use botd

The Rust v0.2.0 release includes the `bot` terminal client. Building from source? Use `botui` or try Pulse, the Blood terminal preview.

[Install botd](./install.md) · [Try Pulse](./clients.md#try-pulse) · [Compare commands](./upgrading.md#what-changed)

</div>
<div>

## Build on Wire

Write a client in any language. Start with a local connection and a single `hello` frame. You can follow the protocol without a source checkout.

[Build a client](./protocols/index.md) · [Read Wire v1](./specs/wire/index.md) · [Choose an SDK](./libraries.md)

</div>
</div>

<div class="botd-direction">

## Explore the Highlands

[botd](./botd.md) · [Pulse](./pulse.md) · [Oxi](./oxi.md) · [Heme](./heme.md) · [memd](./memd.md) · [Wire](./wire.md)

## The move to Blood

Pulse uses botlib to talk to botd. The daemon schedules work, records decisions and keeps the history. The project is moving to Blood one component at a time. Rust still runs the daemon and handles authentication.

[Explore the ecosystem](./ecosystem.md) · [Project status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status)

</div>

<div class="botd-more">
<div>

## Where to start

- [Choose a version](./basics.md)
- [Give a bot its first task](./first-task.md)
- [Run a server](./server.md)
- [Why a daemon?](./why.md)

</div>
<div>

## Contribute

- [Find a repository](./architecture.md#repositories)
- [Reference](./reference.md)
- [Contribution guide](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md)
- [MIT license](https://github.com/odonckers/botd/blob/main/LICENSE) · [Brand](https://github.com/odonckers/botd/blob/main/BRAND.md)

</div>

</div>
</div>
