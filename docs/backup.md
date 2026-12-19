---
title: Back up and restore
description: Back up botd's database and attachments with `botd backup`, restore them into an empty database with `botd restore`, and see the database in botd status.
---

botd keeps its history in one PostgreSQL database, and the files too large for a row beside it. `botd backup` copies both into a folder. `botd restore` puts a backup into an empty database.

## Back up

```sh
botd backup
```

This writes a folder named `botd-` and the time, in UTC, under `$XDG_DATA_HOME/botd/backups/`, and prints where it is:

```
backup written to /home/you/.local/share/botd/backups/botd-20261218-130501
  database     41.2 MiB
  attachments  38 files, 6.0 MiB
```

To choose the folder, name it. `botd backup ~/safe/botd-before-upgrade` creates `botd-before-upgrade` and the folders above it must exist. `botd backup` never overwrites: if the folder is already there, it stops and changes nothing.

A backup is a folder with two entries, readable only by you:

| Entry          | Holds                                                                                                                                                 |
| -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `database.dump` | A `pg_dump` of botd's database in PostgreSQL's custom format: the event log, the read models, the receipts, the pending effects and the activity log. |
| `attachments/`  | The files the database links by content hash: attached files and images, and step bodies larger than `store.inline_limit`.                            |

The dump is one snapshot, so a backup taken while botd works is consistent: it holds every commit up to one moment and none after. Attachments are copied after the dump, and a file never changes once it is written, so every file the dump links is in the backup. A file the activity log prune removes while the backup runs may be missing from it, and then the dump still holds the step that linked it.

The folder is written under a temporary name and renamed when it is complete, so a backup that fails or is interrupted leaves no folder that looks finished.

### With a running server or without one

`botd backup` works with `botd` running or stopped.

- **Server running.** It connects to the managed database on its socket, or to the `store.database` server, and dumps from there. Nothing stops. It knows a server runs when the server lock is held and the server answers on its socket. A lock held with no server behind it is another `botd backup` or a `botd restore`, and the backup stops with `a server, a backup or a restore is running` and changes nothing.
- **Server stopped, managed database.** It starts the cluster for the length of the backup and stops it again. If a server starts meanwhile, that server stops with `already running`, as it does beside any other maintenance command.
- **`store.database` is a URL.** It dumps from your server, whether or not `botd` runs.

A database that holds no store yet, because botd has never started on it or a restore into it has not finished, has nothing to back up, and `botd backup` says so instead of writing an empty backup.

For the managed database it uses `pg_dump` from the PostgreSQL that runs the cluster. For your own server it asks the server its version and uses the `pg_dump` of that major version, or the oldest newer one, from `store.postgres_bin` or, when that is empty, from the places botd looks for PostgreSQL. A `pg_dump` older than the server refuses, and one much newer writes a dump that an older server cannot load, so botd never picks either. When there is none of the right version, it says which it found and what to install, or to set `store.postgres_bin`.

No secret goes into the backup's name or the command's output. The managed cluster's password is passed to `pg_dump` in its environment and is not in the dump.

`botd backup` logs in as botd itself, which can read the whole database, and not as a role scoped like `botd log`. It works for a user who can read `postgres.password`, and so does an agent that runs with all your rights. Treat a backup as you treat the database.

### What a backup does not hold

A backup holds what only the database and its attachments hold. The rest is plain files you already know how to copy.

| Where                                    | What                                                                                   | How to keep it                                                  |
| ---------------------------------------- | -------------------------------------------------------------------------------------- | --------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/botd/`                 | `config.toml`, bot files, souls, presets and workflows.                                | Copy the folder, or keep it in git.                             |
| `$XDG_DATA_HOME/botd/bots/<name>/`       | Each bot's home and its notes.                                                         | Copy the folder.                                                |
| botd-mem's folders                       | The memories. botd does not copy them: it does not know where a memory server keeps them. | Run `botd-mem backup <folder>`, or `botd memory export BOT DIR`.  |
| `$XDG_DATA_HOME/botd/server/`, `client/` | The server's certificate and the credentials of paired devices.                        | Copy them if you do not want to pair again.                     |
| `$XDG_DATA_HOME/botd/postgres.password`  | The password of the managed cluster. A restore makes a new cluster with a new password. | Not needed.                                                     |

Roles and grants are not in the dump either. The roles that limit what an agent reads from the [activity log](./commands.md#botd-log) belong to the PostgreSQL server, not to the database, and carry the log's id in their names. botd makes them again, with their grants, the first time an agent reads the log after a restore, and the table of who may reach what is in the dump.

The dump holds the password of the activity log's login, in the `meta` table, because the database needs it to make that role again. Treat a dump as a secret while the database it came from is in use. `botd restore` removes the copy it loads, so the restored database makes a new password the first time the log is read, and the old one opens nothing there.

The privileges botd takes away from `PUBLIC`, on its own functions and on advisory locks, are not in the dump either, and `botd restore` puts them back. So does every start of botd, which also covers a dump you load by hand.

## Restore

```sh
botd restore ~/.local/share/botd/backups/botd-20261218-130501
```

`botd restore` puts a backup into a database that holds nothing yet. It copies the backup's attachments into `$XDG_DATA_HOME/botd/attachments/` first and then loads the dump, so a restore that fails on the dump leaves attachments that nothing links, and running it again puts the same ones. It never replaces data, and stops before changing anything if:

- a server is running, or another `botd backup` or `botd restore` is;
- for the managed database, `$XDG_DATA_HOME/botd/postgres/` holds anything, a cluster or not, or `$XDG_DATA_HOME/botd/postgres.password` exists;
- for `store.database` as a URL, the database already has tables.

A file the folder's `attachments/` already has is not written again. A name in it that is not a hash is no attachment, and is left out with a warning.

To restore over a database that holds data, move it aside first. For the managed database, with `botd` stopped:

```sh
mv ~/.local/share/botd/postgres ~/.local/share/botd/postgres.old
mv ~/.local/share/botd/postgres.password ~/.local/share/botd/postgres.password.old
botd restore ~/.local/share/botd/backups/botd-20261218-130501
botd
```

The restore creates a new managed cluster, with a new password, loads the dump into it in one transaction, and stops it again. A restore that fails leaves the database empty, and for the managed database it removes the cluster it made, with its password file and the folder `initdb` worked in, and nothing else, so you can run it again. Start `botd` as usual afterwards. It finds the log, so it does not import `botd.db` again.

A backup restores into the same major version of PostgreSQL or a newer one, and into a botd of the version that made it or a newer one. A botd refuses a database written by a newer botd.

### By hand

`botd restore` runs `pg_restore`, which you can run yourself, for example to restore into a server `store.database` does not name:

```sh
pg_restore --no-owner --no-acl --single-transaction --exit-on-error \
  --dbname 'postgresql://botd@db.example/botd' -- ~/safe/botd-before-upgrade/database.dump
cp -R ~/safe/botd-before-upgrade/attachments/. ~/.local/share/botd/attachments/
```

The database must exist and be empty. `pg_restore` finds the password the way `psql` does, in `PGPASSWORD` or a password file. Use the `pg_restore` of the server's major version or newer. `--no-acl` leaves botd's functions open to `PUBLIC`, and the next start of botd closes them again, before an agent can read anything. The dump still holds the old log login password, which a restore by hand does not remove. To remove it, run `DELETE FROM meta WHERE key = 'log_login_password'` in the restored database, and botd makes a new one.

Restoring a copy beside the original, as another database on one server of your own, shares the activity log's roles, which are named from the log's id and so are the same in both, and each database sets the login's password when it opens the log, so restore into another server.

## See the database

`botd status` shows the database beside the server and the memory server:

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
