---
title: Reference
description: "What botd itself does, for looking up mid-task: every setting, every key in the TUI, the drivers for each provider, and the memory server that ships with botd."
---

These pages describe botd as it is built, for looking something up while you work. What any implementation of botd's protocols must do is in [Specifications](./specs/index.md).

- [Configuration](./configuration.md): where botd keeps its files, how settings are layered and reloaded, every setting with its type and default, and the TUI's keys and look.
- [Providers](./providers.md): every provider botd drives, Claude, Codex, Mistral, pi and other agents, with what each supports, how it signs in, and its terms.
- [Bot memory](./botmemd.md): botmemd, the memory server that ships with botd, where it keeps its files, and how it fills a priming.
