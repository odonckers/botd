---
title: Specifications
description: "The open protocols botd speaks, written so that anyone can build another front end, daemon or memory server that works with botd's."
---

botd is defined by open protocols. Each one is specified here, beside the code that implements it, so you can build a front end, a daemon or a memory server that works with botd's without reading its code. A change that another implementation could notice goes into the specification first.

These pages say what any implementation must do. What botd itself does, its commands, settings and limits, is in [Reference](../reference.md). [How botd fits together](../architecture.md) shows where each protocol sits.

| Specification | Between | Version | Reference implementation |
| --- | --- | --- | --- |
| [Wire protocol](./wire/index.md) | Front ends and the daemon | 1, draft | The `botd-protocol` crate |
| [Agent tool endpoint](./agent-tools.md) | Agents and the daemon | Draft | The `botd-server` crate |
| [Priming](./priming.md) | The daemon and a memory server | 0.6-draft | botmemd and botd |
| [Memory protocol](./memory.md) | Anyone and a memory server | 0.1, draft | botmemd and the `botd-memory` crate |

Every specification is a draft until botd's first release, and can change before then. Daemon links and shared bots get specifications of their own in milestone 10. See [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status).
