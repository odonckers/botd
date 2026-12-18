---
title: Back up and restore
description: Back up botd's database and attachments with bot backup, restore them into an empty database with bot restore, and see the database in botd status.
---

botd keeps its history in one PostgreSQL database, and the files too large for a row beside it. `bot backup` copies both into a folder. `bot restore` puts a backup into an empty database.

## Back up

```sh
bot backup
```

This writes a folder named for the time, in UTC, under `$XDG_DATA_HOME/botd/backups/`, and prints where it is:

```
backup written to /home/you/.local/share/botd/backups/botd-20261218-130501
  database     41.2 MiB
  attachments  38 files, 6.0 MiB
```

To choose the folder, name it. `bot backup ~/safe/botd-before-upgrade` creates `botd-before-upgrade` and the folders above it must exist. `bot backup` never overwrites: if the folder is already there, it stops and changes nothing.

A backup is a folder with two entries, readable only by you:

| Entry          | Holds                                                                                                                                                 |
| -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `database.dump` | A `pg_dump` of botd's database in PostgreSQL's custom format: the event log, the read models, the receipts, the pending effects and the activity log. |
| `attachments/`  | The files the database links by content hash: attached files and images, and step bodies larger than `store.inline_limit`.                            |

The dump is one snapshot, so a backup taken while botd works is consistent: it holds every commit up to one moment and none after. Attachments are copied after the dump, and a file never changes once it is written, so every file the dump links is in the backup. A file the activity log prune removes while the backup runs may be missing from it, and then the dump still holds the step that linked it.

The folder is written under a temporary name and renamed when it is complete, so a backup that fails or is interrupted leaves no folder that looks finished.

### With a running server or without one

`bot backup` works with `botd` running or stopped.

- **Server running.** It connects to the managed database on its socket, or to the `store.database` server, and dumps from there. Nothing stops.
- **Server stopped, managed database.** It starts the cluster for the length of the backup and stops it again. If a server starts meanwhile, that server stops with `already running`, as it does beside any other maintenance command.
- **`store.database` is a URL.** It dumps from your server, whether or not `botd` runs.

It uses `pg_dump` from the PostgreSQL that runs the managed cluster. For your own server it uses the one in `store.postgres_bin`, or when that is empty the newest `pg_dump` it finds in the places botd looks for PostgreSQL. A `pg_dump` older than the server refuses, and botd prints why. Install a newer PostgreSQL or set `store.postgres_bin`.

No secret goes into the backup's name or the command's output. The managed cluster's password is passed to `pg_dump` in its environment and is not in the dump.

`bot backup` logs in as botd itself, which can read the whole database, and not as a role scoped like `bot log`. It works for a user who can read `postgres.password`, and so does an agent that runs with all your rights. Treat a backup as you treat the database.

### What a backup does not hold

A backup holds what only the database and its attachments hold. The rest is plain files you already know how to copy.

| Where                                    | What                                                                                   | How to keep it                                                  |
| ---------------------------------------- | -------------------------------------------------------------------------------------- | --------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/botd/`                 | `config.toml`, bot files, souls, profiles and workflows.                                | Copy the folder, or keep it in git.                             |
| `$XDG_DATA_HOME/botd/bots/<name>/`       | Each bot's home and its notes.                                                         | Copy the folder.                                                |
| `$XDG_DATA_HOME/botd/memory/minds/`      | botmemd's memories.                                                                    | Copy the folder, or run `bot memory export BOT DIR`.                    |
| `$XDG_DATA_HOME/botd/server/`, `client/` | The server's certificate and the credentials of paired devices.                        | Copy them if you do not want to pair again.                     |
| `$XDG_DATA_HOME/botd/postgres.password`  | The password of the managed cluster. A restore makes a new cluster with a new password. | Not needed.                                                     |

Roles and grants are not in the dump either. The roles that limit what an agent reads from the [activity log](./log.md#what-an-agent-can-read) belong to the PostgreSQL server, not to the database, and carry the log's id in their names. botd makes them again, with their grants, the first time an agent reads the log after a restore, and the table of who may reach what is in the dump.

## Restore

```sh
bot restore ~/.local/share/botd/backups/botd-20261218-130501
```

`bot restore` puts a backup into a database that holds nothing yet, then copies its attachments into `$XDG_DATA_HOME/botd/attachments/`. It never replaces data, and stops before changing anything if:

- a server is running, or another `bot backup` or `bot restore` is;
- the managed cluster already exists in `$XDG_DATA_HOME/botd/postgres/`, or the database `store.database` names already has tables.

To restore over a database that holds data, move it aside first. For the managed database, with `botd` stopped:

```sh
mv ~/.local/share/botd/postgres ~/.local/share/botd/postgres.old
mv ~/.local/share/botd/postgres.password ~/.local/share/botd/postgres.password.old
bot restore ~/.local/share/botd/backups/botd-20261218-130501
botd
```

The restore creates a new managed cluster, with a new password, loads the dump into it in one transaction, and stops it again. A restore that fails leaves the database empty, and for the managed database it removes the cluster it made, so you can run it again. Start `botd` as usual afterwards. It finds the log, so it does not import `botd.db` again.

A backup restores into the same major version of PostgreSQL or a newer one, and into a botd of the version that made it or a newer one. A botd refuses a database written by a newer botd.

### By hand

`bot restore` runs `pg_restore`, which you can run yourself, for example to restore into a server `store.database` does not name:

```sh
pg_restore --no-owner --no-acl --single-transaction --exit-on-error \
  --dbname 'postgresql://botd@db.example/botd' ~/safe/botd-before-upgrade/database.dump
cp -R ~/safe/botd-before-upgrade/attachments/. ~/.local/share/botd/attachments/
```

The database must exist and be empty. `pg_restore` finds the password the way `psql` does, in `PGPASSWORD` or a password file.

## See the database

`botd status` shows the database beside the server and botmemd:

```
database
  kind     managed PostgreSQL, run by botd
  running  yes
  version  PostgreSQL 16.4
  data     /home/you/.local/share/botd/postgres
  socket   /run/user/1000/botd/.s.PGSQL.5432
  size     41.2 MiB
```

With `store.database` set to a URL, `kind` says the server is yours, `url` shows where, and the lines for the data folder and socket are not there. `size` is the size of botd's database while it runs, and the size of the cluster's folder on disk when it does not. The URL never holds a password, and `botd status` prints none.

When botd cannot reach the database, `running` says `no`, and a `problem` line says why, such as a login the server refused. While the database is away botd accepts no new work.
