---
title: Reference
description: "What botd itself does, for looking up mid-task: every setting, every key in the TUI, the drivers for each provider, and the memory server that ships with botd."
---

These pages describe botd as it is built, for looking something up while you work. What any implementation of botd's protocols must do is in [Specifications](./specs/index.md).

- [Configuration](./configuration.md): where botd keeps its files, how settings are layered and reloaded, and every key, with its type and default.
- [Keys and the look of the TUI](./keys.md): the key layers, `^x` pane keys, the vim keys in the composer, and borders, spacing and color.
- [Providers](./providers.md): the drivers that reach a model, the instances botd knows by name, and what each one supports.
- [botmemd](./botmemd.md): the memory server that ships with botd, where it keeps its files, and how it fills a priming.
