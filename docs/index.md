---
title: botd, a self-hosted daemon for bots
description: Run bots on your own server. Follow a task from another terminal, try Pulse or build a client with the open Wire protocol.
mode: custom
---

<div class="botd-home">
<div class="botd-hero">
<svg xmlns="http://www.w3.org/2000/svg" class="botd-mark" aria-hidden="true" viewBox="0 0 32 32"><g transform="translate(0 0) scale(1.0)"><path fill-rule="evenodd" fill="currentColor" d="M11 2H21C27 2 30 5 30 11V21C30 27 27 30 21 30H18Q17.5 30 17 29.5L15 27.5Q14.5 27 14 27.5L12 29.5Q11.5 30 11 30C5 30 2 27 2 21V11C2 5 5 2 11 2Z M9.5 10H13Q14.5 10 14.5 11.5V18.5Q14.5 20 13 20H9.5Q8 20 8 18.5V11.5Q8 10 9.5 10Z M19.3 16.4H22.7A1.8 1.8 0 0 1 22.7 20H19.3A1.8 1.8 0 0 1 19.3 16.4Z"/></g></svg>
<div class="botd-intro">

**botd** / Self-hosted daemon

<h1>Close the terminal.<br>Keep the task running.</h1>

Run bots on a machine you control. Choose the model and the tools it can use. Reconnect from another client to check progress or answer a request.

[Install botd](./install.md) [Build a client](./protocols/index.md)

</div>
</div>

<div class="botd-paths">
<div>

## Use botd

The Rust v0.2.0 release includes the `bot` terminal client. Building from source? Use `botui` or try Pulse, the Blood terminal preview.

[Try Pulse](./clients.md#try-pulse) · [Compare commands](./upgrading.md#what-changed)

</div>
<div>

## Build on Wire

Write a client in any language. Start with a local connection and a single `hello` frame. You can follow the protocol without a source checkout.

[Read Wire v1](./specs/wire/index.md) · [Choose an SDK](./libraries.md)

</div>
</div>

<div class="botd-direction">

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
