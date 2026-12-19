---
title: Reference
description: "What botd itself does, for lookups mid-task: every command, setting and key, the soul file, each harness, and the memory server botd ships."
---

These pages describe botd as it is built, for looking something up while you work. What any implementation of botd's protocols must do is in [Protocols](./protocols/index.md#specifications).

- [Commands](./commands.md): every command `bot` and `botd` take, with what each does and an example.
- [Configuration](./configuration.md): where botd keeps its files, how settings are layered and reloaded, every setting with its type and default, and the TUI's keys and look.
- [Souls](./souls.md): the soul file that gives a bot its voice, values and limits.
- [Glossary](./glossary.md): every word botd gives a meaning to, defined once, and the words it retired.
- [Harnesses](./harnesses.md): every harness botd attaches bots to, Claude Code, Codex, Mistral Vibe, pi and other ACP agents, and botd's own harness, with its providers: what each supports, how it signs in, and its terms.
- [botd-mem](https://github.com/odonckers/botd-mem): the memory server botd uses by default, where it keeps its files, and how it fills a priming.
