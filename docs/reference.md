---
title: Reference
description: Look up botd commands, settings, souls and harnesses. Check which versions include a memory server and when to install it separately.
---

These pages describe botd as it is built, for looking something up while you work. What any implementation of botd's protocols must do is in [Protocols](./protocols/index.md#specifications).

- [Components](./architecture.md#repositories) and [client libraries](./libraries.md) for repository and package names.
- [Protocol specifications](./protocols/index.md#specifications), including [bot contacts](./specs/wire/contacts.md) and [editing a bot](./specs/wire/bot-editor.md).
- [Commands](./commands.md): every command `botd` takes, with what each does and an example.
- [Configuration](./configuration.md): where botd keeps its files, how settings are layered and reloaded, and every setting with its type and default.
- [Souls](./souls.md): the soul file that gives a bot its voice, values and limits.
- [Glossary](./glossary.md): every word botd gives a meaning to, defined once, and the words it retired.
- [Harnesses](./harnesses.md) covers available agents, model providers, sign-in and account terms.
- The [v0.2.0 bundle](./upgrading.md#what-changed) includes its own memory server. Current source uses [memd](https://github.com/odonckers/memd) by default. [Install `botd-mem` separately](./install.md#install-the-memory-server).
