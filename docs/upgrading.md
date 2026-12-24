---
title: Upgrade botd
description: Test a botd upgrade on a separate copy of your data. Check bot and thread identities before switching clients and keep the original server ready.
---

Keep the old installation and its data together until the replacement passes a restore test. A second binary in the same account can still open the original database.

## What changed

Run `botd --help` on both installations. Use the command list to match clients, startup commands and scripts.

| Task | Bundled release | [Source build](./install.md#build-from-source) |
| --- | --- | --- |
| Start the daemon | `botd` | `botd serve` |
| Start local memory | `botmemd` | `botd-mem serve` |
| List bots | `bot bots --json` | `botd bots --json` |
| Connect over SSH | `bot bridge` | `botd bridge` |
| Open the terminal | `bot` | [`botui`](./clients.md#botui) |

## Upgrade

1. Record the current executable paths, service settings and server name. Save [a complete backup](./backup.md) and verify it with the original build. For containers, keep the [image and Compose files](./docker.md#upgrade) together.
2. Install the replacement on an isolated host. Restore a fresh copy with external access disabled. Keep the original bot files and IDs. Make any changes below only in the copy.
3. Check configuration and start the replacement in the foreground. [Verify the database and identities](./backup.md#see-the-database). Check that memory, project paths and access rules match. Stop if you see a missing conversation or a new ID.
4. Before switching, pause clients and scheduled work. Stop the original services and repeat the tested procedure with a final backup in a fresh destination. Keep the old installation offline.
5. Update client commands, bridge routes and [service definitions](./server.md#local-service). Check `botd status` and repeat the identity checks before allowing new work.

### When moving from the bundle to source

Install [memd](./install.md#install-the-memory-server) separately. Before starting it, put the [bundled memory copies](./backup.md#with-a-running-server-or-without-one) back under `botd/memory/minds` in the new account’s data directory and `botd/memory` in its state directory. Keep both paths separate from the live installation.

Edit the copied `botd/config.toml` under your configuration directory.

- Move `[tui]`, `[tools]` and `[notifications]` to `botui/config.toml`. Leave `[keys]` out of the new configuration.
- Put the settings from `[botmemd]` under `[priming]` in `botd-mem/config.toml`.
- Change `harness = "bitloop"` to `harness = "botd"` in profiles and bot declarations. Run `botd config check` before starting.

On first start, memd moves the copied minds and priming log into its own folders. Check `botd-mem paths` and [read the saved memories by ID](./backup.md#see-the-database) before switching clients. Stop if any expected mind is missing.

### Roll back

Stop the replacement and disconnect its clients. Keep its data for inspection. If it accepted writes, reconcile them and any access revocations before reopening the old server. Never point an older binary at a database or device registry opened by the replacement.

Restore the original executable paths, service definitions and routes. Start only the original services against their untouched data. Check `botd status` and the recorded IDs before resuming work.
