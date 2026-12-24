---
title: Reference
description: "What botd itself does, for lookups mid-task: every command, setting and key, the soul file, each harness, and the memory server botd ships."
---

These pages describe botd as it is built, for looking something up while you work. What any implementation of botd's protocols must do is in [Protocols](./protocols/index.md#specifications).

- [Components](./architecture.md#repositories) and [client libraries](./libraries.md) for repository and package names.
- [Protocol specifications](./protocols/index.md#specifications), including [bot contacts](./specs/wire/contacts.md) and [editing a bot](./specs/wire/bot-editor.md).
- [Commands](./commands.md): every command `botd` takes, with what each does and an example.
- [Configuration](./configuration.md): where botd keeps its files, how settings are layered and reloaded, and every setting with its type and default.
- [Souls](./souls.md): the soul file that gives a bot its voice, values and limits.
- [Glossary](./glossary.md): every word botd gives a meaning to, defined once, and the words it retired.
- [Harnesses](./harnesses.md) covers available agents, model providers, sign-in and account terms.
- [memd](https://github.com/odonckers/memd): the memory server botd uses by default, where it keeps its files, and how it fills a priming.
