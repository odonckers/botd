---
title: Preview the 0.3.0 upgrade
description: What changes when you move from botd 0.2 to 0.3, where the TUI, the memory server and the agent loop went, and the steps that keep your setup working.
---

> **Migration preview.** The published daemon release is [v0.2.0](https://github.com/odonckers/botd/releases/tag/v0.2.0). The changes below describe current source and the planned split release. Check [installation options](./install.md) before changing an existing setup.

Current main previews the planned 0.3.0 split. The daemon and its command line stay in botd, now as one command, `botd`. The TUI moved to [Pulse](https://github.com/odonckers/pulse) as `botui`, the memory server to [memd](https://github.com/odonckers/memd) as `botd-mem`, and botd's own agent loop to [Heme](https://github.com/odonckers/heme).

The repositories moved from bitloop to heme, botui to pulse and botline to oxi. Existing URLs redirect. The [Blood targets](./architecture.md#repositories) are separate from this Rust upgrade. Keep using `botui` and `botd-mem` on main.

Check the bundled Rust programs with `botd status`, `bot --help` and `botmemd --help` before switching.

## What changed

| Published v0.2.0 | Current main (0.3.0 preview) |
| --- | --- |
| `bot`, the command line and the TUI | `botd` for every command, `botui` for the TUI |
| `botd` with no arguments runs the daemon | `botd serve` runs the daemon, and a bare `botd` prints help |
| `botmemd`, the memory server | `botd-mem serve` |
| `harness = "bitloop"` | `harness = "botd"` |
| `bot ask -i`, or `[ask] mode = "tui"` | `botd ask`, then `botui attach --session <id>` to open it in the TUI |
| `[tui]`, `[tools]` and `[notifications]` in botd's config | the same tables in `~/.config/botui/config.toml` |
| `[botmemd]` in botd's config | `[priming]` in `~/.config/botd-mem/config.toml` |

botd reads `[hosts]` and `[memory]` as before. `[keys]` is gone.

## Upgrade

These steps apply to a source build. For the published release, stay with the [bundled Homebrew formula](./install.md#install-with-homebrew). The tap has no standalone memory server or terminal client formula.

1. [Back up your data](./backup.md). In a separate setup, [build botd from main](./install.md#build-from-source), [install the memory server](./install.md#install-the-memory-server) and [build botui](./clients.md#botui).
2. Move `[tui]`, `[tools]` and `[notifications]` from `~/.config/botd/config.toml` to `~/.config/botui/config.toml`, and delete `[keys]`. botd refuses to start while those tables are in its file, and its error names each one.
3. Move the keys of `[botmemd]` to `[priming]` in `~/.config/botd-mem/config.toml`. On its first start, botd-mem moves botmemd's memories and priming log into its own folders and says so.
4. Change `harness = "bitloop"` to `harness = "botd"` in every bot and profile that names it.
5. Change `bot` to `botd` or `botui` in your scripts, bridge routes, Rex settings and launcher shortcuts. A bridge route is now `ssh nas botd bridge`.
6. If you run botd as a user service, run `botd service install` again so the service starts `botd serve`. If you use the default memory server, this also runs `botd-mem service install`. Make sure `botd-mem` is on your `PATH` first.
7. Run `botd status` to check that the daemon and the memory server answer.

Your bots, tasks, sessions and their history stay where they were. Only the memory server's folders move, and only once.
