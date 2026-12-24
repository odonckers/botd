---
title: Back up and restore
description: Back up botd history, attachments, configuration and memories. Restore them in an empty account and verify bot and thread IDs before going live.
---

Work on the machine that stores the data. Use the service account. For [Docker](./docker.md#back-up), start with a stopped copy of the stack. For native installs, [identify your commands](./install.md#start) first.

## Back up

Wait for active work to finish. Record the server name, database version and a few bot and thread IDs. Save the output of `botd bots --json` privately. On the bundled release use `bot bots --json`.

### With a running server or without one

You can back up a running database. For a recovery point that also matches files and memories, stop botd and local memory first. Pause other writers and log pruning until copying finishes.

For a source install with local memory, run these commands in a private directory with enough free space.

```sh
umask 077
botd backup ./history &&
  botd-mem backup ./memories
```

For the bundled release, run `bot backup ./history` and save both `memory_minds` and `memory_log` from `bot paths` while memory is stopped.

Use new destination names each time. Expect a completion message and check both entries.

```sh
test -s ./history/database.dump && test -d ./history/attachments &&
  pg_restore --list ./history/database.dump > /dev/null
```

A successful listing checks the archive directory. Only a restore tests recovery. If the command fails, keep the last verified copy and check space, permissions and PostgreSQL tools.

### What a backup does not hold

The history folder contains the database and attachments. Use `botd paths` or the release’s `bot paths` to find the other files. Save them at the same time.

- Configuration, bot declarations with their original IDs, souls and workflows.
- Bot homes, conversation files, session files, worktrees, projects and external storage.
- Memory data and settings. For an external server, use its own backup procedure.
- The private `server/` and `client/` directories if you need to retain device identity. Protect keys and access policies separately.

Treat the entire set as secret. Encrypt a copy and keep it off the host. Keep the original installation intact until you verify recovery.

## Restore

Use a fresh account on an isolated host with the same botd build and PostgreSQL major version. Keep network access disabled during rehearsal. Leave clients and login services stopped. Starting botd first can create a database in your destination.

1. Copy the backup set into a private directory. Change into it. Check `botd status` and confirm the destination paths belong to the empty account.
2. For the default managed database, leave the new cluster directory and password file absent. For [external storage](./configuration.md#store), configure only the target connection first. Use an empty database on a separate PostgreSQL server. Copies on one server can share login roles.
3. Use the commands for your installation. Stop on any error. For external or disabled memory, run only the history restore.

**Source with local memory**

```sh
botd restore ./history &&
  botd-mem restore ./memories
```

**Bundled release**. Run `bot restore ./history`. Return the saved memory files to the locations listed by `bot paths`.

### By hand

Copy back the saved declarations, bot homes and projects before first start. Review settings for old database URLs, paths, schedules, listeners and credentials. Keep external connections and automatic work disabled during the check. Leave the new cluster's password in place.

If a restore refuses a running server or occupied destination, check the account and paths. Use another empty destination for a retry. A failed attempt can leave attachments behind. Never clear the original to make a restore pass.

## See the database

Start the [server](./server.md) with the matching build and the restored configuration. Run `botd status`. Confirm the expected database, version and running state. Compare the saved bot and standing thread IDs. Open a known conversation, read an attachment and check a saved memory.

If anything differs, stop the recovered copy. Keep both sets and investigate before accepting writes. For a real cutover, retire the old writer before restoring trusted device access. Review grants and revocations made since the snapshot before reconnecting clients.
