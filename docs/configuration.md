---
title: Configuration
description: Where botd keeps its files, how its settings are layered and reloaded, and every key in its TOML config files, with types and defaults.
---

> **Draft specification.** This page describes software that is still being built. Names, defaults and behavior can change. The reference tables are generated from the schema in `crates/botd-config`, and a test fails when they differ from it.

All settings live in TOML files under the XDG config directory. No setting is stored in the database. The settings screen and `bot config set` edit the same files and keep your comments.

## Directory layout

botd uses the XDG base directories on Linux and macOS alike. When a variable is unset, the default in brackets applies.

<!-- generated from the schema: layout -->

| Path                                                     | Contents                                                                                                                             | Safe to delete?                                                                                               |
| -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/botd/config.toml` (`~/.config`)        | Settings. See [config.toml](#configtoml).                                                                                            | Yes. Every key has a default.                                                                                 |
| `$XDG_CONFIG_HOME/botd/.config.toml.lock`                | The lock `bot config set` and `unset` hold while they edit `config.toml`.                                                            | Yes, when no edit is running.                                                                                 |
| `$XDG_CONFIG_HOME/botd/bots/*.toml`                      | One file per bot, and its soul as `<name>.soul.md`. See [Bot files](#bot-files).                                                     | Yes. The bot stops existing.                                                                                  |
| `$XDG_CONFIG_HOME/botd/presets/*.toml`                   | One file per preset. See [Preset files](#preset-files).                                                                              | Yes. The preset stops existing.                                                                               |
| `$XDG_CONFIG_HOME/botd/workflows/*.toml`                 | One file per workflow.                                                                                                               | Yes. The workflow stops existing.                                                                             |
| `$XDG_DATA_HOME/botd/postgres/` (`~/.local/share`)       | The managed PostgreSQL: every thread, turn, task and decision, as an event log.                                                      | No. This is your history.                                                                                     |
| `$XDG_DATA_HOME/botd/postgres.password`                  | The password botd logs in to the managed PostgreSQL with. A secret, readable by you only.                                            | No. botd cannot log in to its database without it.                                                            |
| `$XDG_DATA_HOME/botd/botd.db`                            | botd's event log before 0.2, imported once into PostgreSQL and kept.                                                                 | Yes, once botd has started and imported it. Until then it holds your history.                                 |
| `$XDG_DATA_HOME/botd/backups/botd-<time>/`               | What `bot backup` writes: a folder for each backup, with `database.dump` and `attachments/`. See [Back up and restore](./backup.md). | Yes. Keep a copy somewhere else first: a backup beside the data it protects does not survive losing the disk. |
| `$XDG_DATA_HOME/botd/server.lock`                        | The lock that keeps a second server from opening the database.                                                                       | Not while the server runs.                                                                                    |
| `$XDG_DATA_HOME/botd/attachments/`                       | Files and images you attached, stored by content hash.                                                                               | No. Threads refer to them.                                                                                    |
| `$XDG_DATA_HOME/botd/conversations/<profile>/<id>.jsonl` | Each conversation a `botd` profile holds, as a JSONL file you can read.                                                              | No. The threads that use them cannot resume.                                                                  |
| `$XDG_DATA_HOME/botd/pi-sessions/<profile>/*.jsonl`      | Each session a `pi` profile holds, as pi's own JSONL file.                                                                           | No. The threads that use them cannot resume.                                                                  |
| `$XDG_DATA_HOME/botd/worktrees/`                         | Git worktrees botd created for threads.                                                                                              | No. Remove worktrees from botd instead.                                                                       |
| `$XDG_DATA_HOME/botd/bots/<name>/`                       | Each bot's home directory, where it keeps its own notes.                                                                             | Only if you want the bot to lose its notes.                                                                   |
| `$XDG_DATA_HOME/botd/asks/<session>/`                    | The folder of each `bot ask` session that runs outside a project.                                                                    | Yes. The sessions stay in the history, but files an ask left there are gone.                                  |
| `$XDG_DATA_HOME/botd/server/`                            | The server's TLS certificate and private key.                                                                                        | Every paired device must pair again.                                                                          |
| `$XDG_DATA_HOME/botd/server/devices.json`                | The devices paired over TCP: each one's name, role and the SHA-256 of its token. Readable by you only.                               | Every paired device must pair again.                                                                          |
| `$XDG_DATA_HOME/botd/client/credentials.toml`            | Device tokens and pinned certificates for the hosts this client paired with.                                                         | You must pair with those hosts again.                                                                         |
| `$XDG_DATA_HOME/botd/client/memory-tokens.toml`          | Tokens for a memory server reached over TCP, one per bot.                                                                            | You must run `bot memory login` again.                                                                        |
| `$XDG_DATA_HOME/botd/memory/minds/<mind>/`               | botmemd's memories, one Markdown file each, and `forgotten/` in each mind.                                                           | No. These are the memories.                                                                                   |
| `$XDG_STATE_HOME/botd/memory/` (`~/.local/state`)        | botmemd's log of primings, one line each.                                                                                            | Yes. Citations in later turns no longer match earlier primings.                                               |
| `$XDG_STATE_HOME/botd/log/`                              | Logs.                                                                                                                                | Yes.                                                                                                          |
| `$XDG_STATE_HOME/botd/processes.toml`                    | The harness processes the server started, so a later start can stop any left behind.                                                 | Not while the server runs.                                                                                    |
| `$XDG_STATE_HOME/botd/tui.toml`                          | Panel sizes.                                                                                                                         | Yes. Panels go back to their default sizes.                                                                   |
| `$XDG_CACHE_HOME/botd/` (`~/.cache`)                     | Harness probe results and model catalogs.                                                                                            | Yes. They are rebuilt.                                                                                        |
| `$XDG_CACHE_HOME/botd/memory/`                           | botmemd's search index and citation counts.                                                                                          | Yes. They are rebuilt from the files.                                                                         |
| `$XDG_RUNTIME_DIR/botd/server.sock`                      | The local socket clients connect to. Falls back to `$XDG_STATE_HOME/botd/run/`.                                                      | Not while the server runs.                                                                                    |
| `$XDG_RUNTIME_DIR/botd/server.json`                      | The running server's process id, socket path and TCP address.                                                                        | Not while the server runs.                                                                                    |
| `$XDG_RUNTIME_DIR/botd/memory.sock`                      | botmemd's socket. Falls back to `$XDG_STATE_HOME/botd/run/`.                                                                         | Not while botmemd runs.                                                                                       |

<!-- end of generated table -->

Secrets (the private key, token hashes, saved device tokens) are written readable only by you. botd writes nowhere else, except inside a project's git repository (worktrees and refs under `refs/botd/`) and wherever a harness writes on its own. One exception: when you make `config.toml` a symbolic link, `bot config set` and `unset` write through to the file it points to. They create no directory outside the botd directories.

## Layering and reload

Each process reads these layers in order. A later layer overrides an earlier one key by key.

1. Built-in defaults.
2. `config.toml`.
3. The `[[folders]]` entries of `config.toml` whose folder holds the project, from the widest folder to the narrowest. See [Settings by folder](#settings-by-folder-folders).
4. The project's `.botd.toml`, for project-scoped keys only.
5. `BOTD_*` environment variables. See [Environment variables](#environment-variables).
6. Command-line flags, including `-c table.key=value`, which you can repeat.

**Each machine's file configures that machine.** A server reads its own `config.toml`. A client reads `[hosts]`, `[tui]`, `[keys]`, `[notifications]` and `[ask]` from its own file. When the client and the server run on the same machine, one file holds both. A client changes a remote server's settings only by asking that server to edit its own file.

**Unknown keys are errors.** A key the schema does not define, or a value of the wrong type, is reported with its file, line and the nearest valid key. A server does not start with an invalid file. A running server that sees an invalid edit keeps its last valid configuration and shows the error in connected clients. A project file that sets a key that is not project-scoped, or whose overrides break a rule between keys, is ignored as a whole, and the client shows why. So is a project file that is a symbolic link, is not a regular file, is larger than 1 MiB or is not UTF-8. botd reads no configuration file larger than 1 MiB, and `config.toml` must also be a regular file or a link to one.

**Reload.** The server and the TUI watch their files. A key marked **live** applies at once. A key marked **boot** applies at the next start. **Not yet available:** `bot config get` shows a changed boot key as pending until the restart. Profile keys that are live apply to the next session that starts. Sessions already running keep the old value. **Not yet available:** the server looks at `config.toml` every two seconds, but so far applies only `store.inline_limit` from it. A change to any other server key, a profile key included, applies at the next start.

### The `bot config` command

| Command                           | What it does                                                                                            |
| --------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `bot config path [kind]`       | Prints a directory: `config`, `data`, `state`, `cache` or `runtime`. With no kind, prints all five.     |
| `bot config get <key>`         | Prints the effective value and the layer it came from.                                                  |
| `bot config set <key> <value>` | Validates the value, then writes it to the file in place. An invalid value changes nothing.             |
| `bot config unset <key>`       | Removes the key from the file, so the default applies.                                                  |
| `bot config check [file]`      | Validates `config.toml`, or the given bot, preset or `.botd.toml` file, and prints every error.        |
| `bot config schema`            | Prints the schema as JSON Schema, for editor completion. `--format markdown` prints this page's tables. |

Keys are written as `table.key`, for example `threads.permission_mode` or `profiles.work.binary`. A table value such as `profiles.work.env_files` is set whole, as a TOML inline table: `bot config set profiles.work.env_files '{ ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic-work" }'`. Do not put a secret in the arguments of `bot config set` or a `-c` flag: other processes on the machine can read them, and your shell may keep them in its history. Write the secret to a file only you can read and name the file in `env_files`, or edit `config.toml` in your editor. When `bot config set` writes a secret value, it makes `config.toml` readable only by you and says so. `get`, `set` and `unset` act on this machine's file. **Not yet available:** for server tables they act on the file of the host you name with `--host`, or the default host.

`set` and `unset` hold a lock on `.config.toml.lock` beside `config.toml` while they edit, so two edits at once both land. When another edit holds the lock, they print `waiting for another bot config edit to finish` and wait. When `config.toml` is a symlink, they write to the file it points to, and create that file if it does not exist yet and its directory does. They create no directory outside the botd directories. They refuse to change a file you cannot write, unless the edit changes nothing. A new `config.toml` is readable only by you.

`bot config` exits with status 2 for a usage error, such as an unknown key or an invalid value in an argument or a `-c` flag, and with status 3 when a configuration file or `BOTD_*` variable is invalid. `bot config check` on a workflow file exits with status 2, because workflow files have no schema yet.

## config.toml

Every table is optional. An empty file is valid.

### `[server]`

Read by the server.

<!-- generated from the schema: config.server -->

| Key                      | Type             | Default      | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| ------------------------ | ---------------- | ------------ | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `listen`                 | array of strings | `[]`         | boot    | no             | TCP addresses to listen on with TLS, in addition to the local socket, such as `"0.0.0.0:7443"` or a tailnet address. Empty means no TCP listener. A device pairs with `bot pair` before it can connect. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                          |
| `name`                   | string           | `""`         | boot    | no             | The daemon's name, the part after the `@` in every address on this daemon, such as `home-mac` in `chief@home-mac`, and the name clients show for this server. Empty means the machine's host name, cut at its first `.`. Either way the name is tidied the same way: lowercased, any character other than a letter, digit or `-` made `-`, `-` trimmed from both ends and at most 64 characters kept, so a name that is not tidy still starts the server. Changing it changes the address of every person and bot on the daemon. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `default_device_role`    | string           | `"operator"` | live    | no             | The role a newly paired device gets: `operator` (can do everything) or `observer` (can read, cannot change anything). `bot pair --role` overrides it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                            |
| `keep_awake`             | boolean          | `true`       | live    | no             | Keep the machine from sleeping while any turn is running. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `profile_probe_interval` | duration         | `"5m"`       | live    | no             | How often the server checks each harness's install and sign-in state. From `10s` to `1d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `log_level`              | string           | `"info"`     | live    | no             | `error`, `warn`, `info`, `debug` or `trace`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `log_retention`          | duration         | `"14d"`      | live    | no             | Log files older than this are deleted. From `1h` to `3650d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |

<!-- end of generated table -->

```toml
[server]
listen = ["100.64.0.12:7443"]   # a tailnet address
name = "home-mac"
default_device_role = "observer"
```

`name` is the daemon's name, and it makes the address of everyone on the daemon: you, as `owen@home-mac`, and each bot, as `chief@home-mac`. The name of the account that runs botd is your name, and a bot's name is its file's name. Every message, event and step names its author by that address, and `bot log --from` filters by it. See [Who wrote a step](./commands.md#who-wrote-a-step). With `name` empty, the name is the machine's host name, lowercased and cut at its first `.`, with every other character but letters and digits made `-`, so `Owens-MacBook-Pro.local` is `owens-macbook-pro`. A name you set must be lowercase letters, digits and `-`, at most 64, and it applies when the server starts. Changing it changes every address, and a link to another daemon, once links exist, would have to be made again.

### `[store]`

Read by the server.

<!-- generated from the schema: config.store -->

| Key            | Type   | Default     | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| -------------- | ------ | ----------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `database`     | string | `"managed"` | boot    | no             | `managed` runs botd's own PostgreSQL in `$XDG_DATA_HOME/botd/postgres/`, on a Unix socket only. A `postgres://user@host/database` URL uses your own server instead. It names the user, and holds no password: that comes from the `PGPASSWORD` environment variable, or from the password file `PGPASSFILE` names (`~/.pgpass` when unset). Only `sslmode`, `connect_timeout` and `application_name` may follow a `?`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                     |
| `postgres_bin` | string | `""`        | boot    | no             | The directory with `initdb`, `postgres` and `pg_ctl` for the managed database, which must be PostgreSQL 16 or newer. Empty means botd looks on `PATH`, where `pg_config --bindir` points, in `/usr/lib/postgresql/*/bin` and in Homebrew's `postgresql@*/bin`, and uses the first that has all three, the newest version first. `bot backup` and `bot restore` also use `pg_dump` and `pg_restore` from that directory, and with a URL for `store.database` they look there for the ones of the server's version or newer. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `durability`   | string | `"full"`    | boot    | no             | `full` flushes each commit to disk before it is acknowledged, so an accepted task survives a power cut: `synchronous_commit = on`. `normal` is `synchronous_commit = off`, which is faster and can lose the last moments of work on a power cut. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                           |
| `inline_limit` | size   | `"64KiB"`   | live    | no             | The largest step body the activity log keeps in its row. A larger body, such as a long tool output, is stored as an attachment file by content hash and the row links it. Bodies are redacted before this applies, so a secret is in neither place. From `0B` to `1GiB`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                   |

<!-- end of generated table -->

```toml
[store]
durability = "normal"
```

With the default `database = "managed"`, the server runs `initdb` once to create the cluster in `$XDG_DATA_HOME/botd/postgres/`, then starts `postgres` as its own child process before the engine and stops it after the engine. The cluster listens on no network port. It has a Unix socket in the runtime directory, `$XDG_RUNTIME_DIR/botd/.s.PGSQL.5432`, in a folder and with permissions only you can use, and it needs PostgreSQL 16 or newer installed. If a server was killed and left its `postgres` running, the next start stops it and starts a fresh one. The cluster shuts down by itself when the server's process ends, however it ends.

The cluster has one role, `botd`, and logging in to the socket takes a password. `initdb` sets it from a random one that botd writes first to `$XDG_DATA_HOME/botd/postgres.password`, readable by you only and kept outside the cluster's directory. That keeps out a process that only finds the socket, such as a tool that tries it. It does not keep out an agent that runs with all your rights, which can read the file too. Keep the file with the cluster: without it botd cannot log in, and says so. A cluster belongs to the major version of PostgreSQL that made it. If the one botd finds is another version, botd stops and names both; set `postgres_bin` to the directory of the version that made it, or convert the cluster with `pg_upgrade`.

botd does not run as root, because `initdb` refuses to. Start it as a user, or set `database` to a URL.

If `$XDG_DATA_HOME/botd/botd.db` is there, botd imported its log into an empty database once, with every event, receipt and pending effect and the numbers they had, and rebuilt the read models from it. It does that only while the database holds no log. The file is opened to read and is never changed, and stays where it is.

With a URL, botd connects to your server and starts nothing. It creates its tables in the `public` schema of the database the URL names, so create that database first. It also creates the roles that limit what an agent reads from the [activity log](./commands.md#bot-log), which belong to the whole server and carry the log's id in their names, so the user needs `CREATEROLE`. The URL has the form `postgres://user@host[:port]/database`, with the user always named, and botd refuses one that holds a password anywhere, whatever its shape. Write a `:`, `/`, `?`, `@` or `#` in the user name as `%3A`, `%2F`, `%3F`, `%40` or `%23`. Connections are not encrypted yet, so use a socket (`postgres://you@%2Fvar%2Frun%2Fpostgresql/botd`) or a network you trust.

The activity log's migration also takes away from `PUBLIC`, in the database the URL names and in no other, the right to call the functions that take an advisory lock: `pg_advisory_lock`, `pg_advisory_xact_lock`, their `_shared` forms and their `pg_try_` forms. The right is kept by a superuser and by the functions' owner, so botd and your own tools that run as one are not affected. An agent's question runs as a role of its own, and any role may take any advisory lock by default, so without this an agent could hold a lock for as long as its statement runs. botd's writers take none and are not held up by one: they lock a table no agent can lock. The revoke only closes a door botd does not use. If the user in the URL may not revoke (it is neither a superuser nor the owner of the functions), PostgreSQL refuses, botd skips it and goes on, and nothing else changes. If another program in that database needs advisory locks as an ordinary role, give the right back with `GRANT EXECUTE ON FUNCTION pg_advisory_lock(bigint) TO PUBLIC`, and the same for each of the others.

`durability = "full"` is `synchronous_commit = on` and `"normal"` is `synchronous_commit = off`.

The same database holds the activity log. botd records each prompt it sends, reply it receives, tool call, wait for the model, decision, memory call and refused command as a row of the `steps` table, with the time it happened, and joins them with the domain events in the `activity` view. A step that takes time has a `start` row and an `end` row, which the `spans` view pairs. Recording never makes a turn wait: steps go to a queue that one writer empties in batches, and when the database stays away so long that the queue fills (4096 steps or 64 MiB), the oldest queued steps are dropped and a `log.dropped` step says how many. A step is redacted before it is queued: the database password, the values of config keys marked secret, the values the credential keys lead to (the variables `inherit_env` passes through and what each file in `env_files` holds), and the same values in what a harness prints or a tool reads, never reach the log. Events are redacted too, before they are written.

A step body larger than `inline_limit` is stored as a file in `$XDG_DATA_HOME/botd/attachments/`, named by its content hash, and the row links it. The limit applies to bodies written after it changes. A body whose file cannot be written is lost: its row keeps the summary and a body that says so, and the command it belongs to is not failed.

Read the log with `bot log`, described in the [activity log](./commands.md#bot-log).

Back up the database and its attachments with `bot backup`, and restore them with `bot restore`. See [Back up and restore](./backup.md).

### `[threads]`

Read by the server. Applies to new threads, including worker threads, unless a preset or bot file sets its own value.

<!-- generated from the schema: config.threads -->

| Key                     | Type             | Default               | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                         |
| ----------------------- | ---------------- | --------------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `default_model`         | string           | `""`                  | live    | yes            | `profile/model`, such as `mistral/mistral-medium-latest`. Empty means the first enabled profile and its own default model: profiles on the botd harness first, then `acp`, `pi`, `claude` and `codex`, each harness's profiles by name. An agent's change to it waits for your yes, because it changes the model every new thread runs on.                                                      |
| `default_model_options` | table            | `{}`                  | live    | yes            | Model options by id, such as `effort = "high"`. Each harness lists its options in the model picker. An option the model lacks is ignored. An agent's change to it waits for your yes, because it changes the options of the model every new thread runs on.                                                                                                                                     |
| `permission_mode`       | string           | `"auto_accept_edits"` | live    | no             | `approval_required`, `auto_accept_edits`, `auto` or `full_access`. A mode the harness lacks is shown as unavailable and never emulated. The default asks before every command, and the botd harness, Claude Code and most ACP agents have it. The botd harness has no `auto`, which is the harness's own judgement of what to ask. No agent changes it, because it holds for every bot at once. |
| `ask_before`            | array of strings | `[]`                  | live    | no             | Steps that wait for your approval in every thread of every bot, on top of the bot's own `ask_before`: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `read_session`, `message_session`, `stop_session`, `create_bot` and `configure`. No agent changes it, because it holds for every bot at once.                                                                            |
| `run_in`                | string           | `"project"`           | live    | yes            | Where a new thread runs: `project` (the project folder) or `worktree` (a new git worktree and branch). An agent's change to it waits for your yes, because it changes where new threads run.                                                                                                                                                                                                    |
| `follow_up`             | string           | `"steer"`             | live    | yes            | A message sent while a turn runs: `steer` sends it into the running turn, `queue` holds it for the next turn. When the harness declines a steer, the message is queued.                                                                                                                                                                                                                         |
| `idle_compaction`       | string           | `"on_return"`         | live    | no             | When to compact a long idle thread: `on_return` (when you send the next message), `before_cache_expires`, or `off`.                                                                                                                                                                                                                                                                             |

<!-- end of generated table -->

Permission modes, from most to least careful:

| Mode                | The agent asks before                        |
| ------------------- | -------------------------------------------- |
| `approval_required` | Editing files and running commands.          |
| `auto_accept_edits` | Running commands. File edits go ahead.       |
| `auto`              | Only what the harness's own reviewer flags.  |
| `full_access`       | Nothing.                                     |

Every turn's file changes are checkpointed, so you can revert edits in any mode.

```toml
[threads]
default_model = "claude/opus"
default_model_options = { effort = "high" }
permission_mode = "auto"
run_in = "worktree"
```

`ask_before` lists steps that wait for your approval in every thread of every bot, on top of the bot's own `[access] ask_before`. [Access](#access) says which steps there are and how a gated step waits. A plain session has no agent tools, so it has no steps to gate.

### `[worktrees]`

Read by the server. Worktrees are created under `$XDG_DATA_HOME/botd/worktrees/`.

<!-- generated from the schema: config.worktrees -->

| Key                       | Type     | Default       | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                           |
| ------------------------- | -------- | ------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `start_from_origin`       | boolean  | `true`        | live    | yes            | Branch a new worktree from the remote's copy of the base branch instead of the local one.                                                                                                                                                                         |
| `submodules`              | string   | `"recursive"` | live    | yes            | Submodules to check out in a new worktree: `recursive`, `top_level` or `none`.                                                                                                                                                                                    |
| `remove_on_thread_delete` | boolean  | `false`       | live    | yes            | Remove a thread's worktree and branch when you delete the thread. An agent's change to it waits for your yes, because it removes worktrees and branches.                                                                                                          |
| `remove_after`            | duration | `""`          | live    | yes            | Remove a worktree this long after its thread was last active. Empty means never. A worktree with uncommitted changes is never removed automatically. From `1h` to `3650d`. An agent's change to it waits for your yes, because it removes worktrees and branches. |

<!-- end of generated table -->

```toml
[worktrees]
submodules = "none"
remove_on_thread_delete = true
remove_after = "30d"
```

### `[git]`

Read by the server.

<!-- generated from the schema: config.git -->

| Key                   | Type     | Default              | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                      |
| --------------------- | -------- | -------------------- | ------- | -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `fetch_interval`      | duration | `"5m"`               | live    | no             | How often to fetch each open project's remote in the background. Empty turns background fetch off. From `30s` to `7d`.                                                                                                                       |
| `branch_naming`       | string   | `"static"`           | live    | yes            | How worktree branches are named: `static` (prefix and a short id) or `generated` (a model names it from the first message).                                                                                                                  |
| `branch_prefix`       | string   | `"botd"`             | live    | yes            | Prefix for new branches, followed by `/`.                                                                                                                                                                                                    |
| `branch_instructions` | string   | `""`                 | live    | yes            | Extra instructions for `generated` branch names. An agent's change to it waits for your yes, because it is what a model is told when it writes text for your repository.                                                                     |
| `writer_model`        | string   | `""`                 | live    | yes            | `profile/model` used to write commit messages, pull request text and generated branch names. Empty means the thread's own model. An agent's change to it waits for your yes, because it changes which model writes text for your repository. |
| `commit_style`        | string   | `"repo_conventions"` | live    | yes            | `repo_conventions` (follow the repository's history), `conventional_commits`, or `custom`.                                                                                                                                                   |
| `commit_instructions` | string   | `""`                 | live    | yes            | Instructions for commit and pull request text. Required when `commit_style` is `custom`. An agent's change to it waits for your yes, because it is what a model is told when it writes text for your repository.                             |
| `follow_pr_template`  | boolean  | `true`               | live    | yes            | Fill in the repository's pull request template when it has one.                                                                                                                                                                              |

<!-- end of generated table -->

```toml
[git]
branch_naming = "generated"
branch_prefix = "od"
commit_style = "conventional_commits"
writer_model = "claude/haiku"
```

### `[profiles.<profile>]`

Read by the server. Each table is one [profile](./glossary.md#where-a-bots-thinking-comes-from): one setup of one [harness](./harnesses.md), with its own sign-in and settings. Two profiles share no session, credential, model catalog or environment, so you can keep a work account and a personal account apart, even on the same harness.

Two profiles exist without any configuration: `claude` (harness `claude`) and `codex` (harness `codex`). A table with either name changes it. A profile with no table runs only when its harness is on `PATH`, so with Claude Code installed, `bot new` works with no config file and runs on Claude Code's own default model. `mistral` (harness `acp`, running `vibe-acp`) needs no `harness` either, and exists once its table has a key. Any other name needs a `harness`. A `botd` profile names a `provider` too.

<!-- generated from the schema: config.profiles -->

| Key             | Type                    | Default                                       | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| --------------- | ----------------------- | --------------------------------------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `harness`       | string                  | the profile name                              | boot    | no             | The harness the profile runs: `claude` (Claude Code), `codex`, `pi`, `acp` (any Agent Client Protocol agent) or `botd` (botd's own agent loop, botd-loop, which needs a `provider`). Required for any profile not named `claude`, `codex`, `pi` or `mistral`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                 |
| `enabled`       | boolean                 | `true`                                        | live    | no             | Turn the profile off without deleting its table. Threads on a disabled profile stay readable. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `display_name`  | string                  | `""`                                          | live    | no             | Label in the model picker. Empty means the profile name. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `binary`        | string                  | `"claude"`, `"codex"`, `"pi"` or `"vibe-acp"` | live    | no             | The harness's executable, as a path or a name looked up on `PATH`. The botd harness runs none. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `home`          | string                  | `""`                                          | live    | no             | The harness's own config directory, passed as `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PI_CODING_AGENT_DIR` or `VIBE_HOME`: an absolute path or one under `~/`. Empty means the harness's default. Set it to give a profile its own sign-in. An `acp` agent botd does not know has no such variable, so `home` is refused for it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                  |
| `args`          | array of strings        | `[]`                                          | live    | no             | Extra arguments for the harness, one array item per argument. Only the `acp` harness passes them, to start the agent in its ACP mode, as in `args = ["acp"]`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                 |
| `env`           | table of secret strings | `{}`                                          | live    | no             | Environment variables to set. Its values are secret: botd shows the names and redacts every value, in `bot config` output, in logs and on the wire. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                           |
| `inherit_env`   | array of strings        | `[]`                                          | live    | no             | Names of variables to pass through from the server's own environment. Nothing else is passed except the basics (`PATH`, `HOME`, `USER`, `SHELL`, `LANG`, `TERM`, `TMPDIR`) and the proxy and certificate variables (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, in either case, `SSL_CERT_FILE` and `NODE_EXTRA_CA_CERTS`). Names a credential: holds a file path or a variable name, never the credential itself. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                               |
| `env_files`     | table of strings        | `{}`                                          | live    | no             | Variables whose value is read from a file, such as an API key. Never a Claude plan's token: a plan signs in through `claude` itself, and `CLAUDE_CODE_OAUTH_TOKEN` and the CLI's other plan-token variables are refused here, in `env` and in `inherit_env`. The file must be yours, and no other user may read or write it: the profile is not started otherwise. Names a credential: holds a file path or a variable name, never the credential itself. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                     |
| `provider`      | string                  | `""`                                          | boot    | no             | The provider a `botd` profile sends its model calls to: the name of a `[providers.<provider>]` table. Required for the botd harness, and refused for any other, whose harness reaches its own models. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                         |
| `search`        | string                  | `""`                                          | boot    | no             | A script that gives a `botd` profile's `web` tools a search: it gets the query as its one argument and prints the results. Empty means the profile has `fetch` and no `search`. An absolute path or one under `~/`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                           |
| `fetch_allow`   | array of strings        | `[]`                                          | boot    | no             | Hosts a `botd` profile's `fetch` may reach although they are on this machine or its network: names or addresses, with no scheme or port, as in `["docs.internal", "10.0.0.7"]`. `fetch` refuses loopback, private, shared (`100.64.0.0/10`), link-local, unspecified and multicast addresses, so a page the model reads cannot send it to a service on this machine. The host of the provider's `base_url` is always allowed. Behind a proxy (`HTTPS_PROXY`), the proxy resolves names, and botd can check only addresses written in the URL. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `hidden_models` | array of strings        | `[]`                                          | live    | no             | Model ids to leave out of the model picker. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `idle_timeout`  | duration                | `"5m"`                                        | live    | no             | Close a session's process after this long with no turn running. The thread resumes in a new process on the next message. From `10s` to `7d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                  |
| `max_sessions`  | integer                 | `5`                                           | live    | no             | How many sessions the profile runs at once, from 1 to 64. A turn that needs a new session while the profile is at the cap closes its longest-idle session first; when every session is running a turn, it waits until one closes. A plan's limits assume ordinary, individual use, and the cap keeps an always-on server within it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                           |

<!-- end of generated table -->

```toml
[profiles.claude]
binary = "/opt/homebrew/bin/claude"

[profiles.claude-work]
harness = "claude"
display_name = "Claude (work)"
home = "~/.config/claude-work"
env_files = { ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic-work" }

[profiles.codex]
args = ["-c", "model_reasoning_summary=detailed"]
inherit_env = ["HTTPS_PROXY"]
hidden_models = ["gpt-4.1"]
```

### `[providers.<provider>]`

Read by the server. Each table is one [provider](./glossary.md#where-a-bots-thinking-comes-from): an inference service and your API key for it. Only a profile on the [botd harness](./harnesses.md#the-botd-harness) uses one, by naming it in its `provider` key. Every other harness reaches its models through its own sign-in.

`mistral` and `openai` need no `api`: botd knows their wire format and address. Any other name needs an `api`, and a `base_url` unless it is OpenAI's or Mistral's own. A provider exists once its table has a key.

<!-- generated from the schema: config.providers -->

| Key        | Type   | Default                                                                                    | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ---------- | ------ | ------------------------------------------------------------------------------------------ | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `api`      | string | the provider name                                                                          | boot    | no             | The provider's wire format: `mistral` (Mistral's chat completions) or `openai` (any OpenAI-compatible server, such as Fireworks AI, Ollama, LM Studio or vLLM). Required for any provider not named `mistral` or `openai`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                        |
| `base_url` | string | `"https://api.mistral.ai/v1"` for `mistral` and `"https://api.openai.com/v1"` for `openai` | boot    | no             | Where requests go, such as `http://127.0.0.1:11434/v1`. The key goes only there. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                  |
| `key_file` | string | no key                                                                                     | boot    | no             | A file that holds the API key: an absolute path or one under `~/`. Leave it out for a server that needs no key, such as one on this machine. The file must be yours, and no other user may read or write it: the profiles that use the provider are not started otherwise. Names a credential: holds a file path or a variable name, never the credential itself. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `model`    | string | `""`                                                                                       | boot    | no             | The model a thread runs on when it names none, such as `mistral-small-latest`: the model behind `profile/default`. Empty means a thread must name its model. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                      |

<!-- end of generated table -->

```toml
[providers.mistral]
key_file = "~/.config/botd/keys/mistral"

[providers.local]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"   # Ollama; no key

[profiles.mistral-api]
harness = "botd"
provider = "mistral"

[profiles.local]
harness = "botd"
provider = "local"
```

### `[hosts.<name>]`

Read by the client. Each table is a server this client can reach, with the routes to try in order. The pinned certificate and device token for a host are kept in `$XDG_DATA_HOME/botd/client/credentials.toml`, not here. `bot host add` writes these tables for you.

A host named `local` always exists. It reaches the server on this machine through the local socket. `bot` and `bot run` use the host marked `default`, or `local` when none is.

<!-- generated from the schema: config.hosts -->

| Key         | Type            | Default                                            | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                          |
| ----------- | --------------- | -------------------------------------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `routes`    | array of tables | `[{ kind = "socket" }]` for `local`, else required | boot    | no             | Routes to try in order. The first that connects is used. See the route keys below. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                         |
| `default`   | boolean         | `false`                                            | boot    | no             | Connect to this host when none is named. At most one host may set it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                      |
| `autostart` | boolean         | `true`                                             | boot    | no             | When a `socket` route finds no server running, start one in the background and wait for it. Has no effect on other routes. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |

<!-- end of generated table -->

Route keys:

<!-- generated from the schema: config.hosts.routes -->

| Key       | Type             | Used by  | Meaning                                                                                                                                                                 |
| --------- | ---------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kind`    | string           | all      | `socket`, `bridge` or `tcp`.                                                                                                                                            |
| `path`    | string           | `socket` | Socket path. Empty means this machine's default socket.                                                                                                                 |
| `command` | array of strings | `bridge` | A command whose standard input and output become the connection. `bot host add --ssh <host>` writes `["ssh", "<host>", "bot", "bridge"]`.                               |
| `address` | string           | `tcp`    | `host:port` of a server's TCP listener. Needs pairing first: `bot host add` pairs and adds the route. Until this client has paired with the host, `bot` passes over it. |

<!-- end of generated table -->

```toml
[hosts.home]
default = true
routes = [
  { kind = "bridge", command = ["ssh", "home-mac", "bot", "bridge"] },
  { kind = "tcp", address = "home-mac.tailnet.ts.net:7443" },
]

[hosts.local]
autostart = false
```

### `[tui]`

Read by the client.

<!-- generated from the schema: config.tui -->

| Key                      | Type    | Default      | Applies | Project-scoped | Meaning                                                                                                                                                                                                      |
| ------------------------ | ------- | ------------ | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `rex`                    | string  | `"auto"`     | boot    | no             | Rex integration: `auto` uses Rex when `REX_BLOCK` is set. `off` never uses it.                                                                                                                               |
| `mouse`                  | boolean | `true`       | live    | no             | Capture mouse clicks and scrolling. Turn it off to let the terminal select text.                                                                                                                             |
| `border`                 | string  | `"rounded"`  | live    | no             | The lines drawn around the conversation, the composer and the task pane: `rounded`, `plain`, `thick`, `double`, or `none` for no lines at all.                                                               |
| `panes`                  | string  | `"boxed"`    | live    | no             | How the panes sit together: `boxed` draws a box around each pane, `relaxed` adds a space around each box, and `compact` draws only one line between panes.                                                   |
| `layout`                 | string  | `"auto"`     | live    | no             | `wide` (panels side by side), `narrow` (one panel at a time with a tab bar), or `auto`.                                                                                                                      |
| `narrow_below`           | integer | `100`        | live    | no             | With `layout = "auto"`, use the narrow layout when the terminal is narrower than this many columns.                                                                                                          |
| `tool_calls`             | string  | `"show_all"` | live    | no             | Tool calls in the transcript: `show_all`, `hide_successful` or `hide_all`.                                                                                                                                   |
| `diff_layout`            | string  | `"unified"`  | live    | no             | `unified` or `split` (old and new side by side, in the wide layout only).                                                                                                                                    |
| `diff_ignore_whitespace` | boolean | `false`      | live    | no             | Hide changes that only touch whitespace.                                                                                                                                                                     |
| `word_wrap`              | boolean | `true`       | live    | no             | Wrap long lines in the transcript. Off, long lines scroll sideways.                                                                                                                                          |
| `time_format`            | string  | `"24h"`      | live    | no             | `24h` or `12h`.                                                                                                                                                                                              |
| `thread_sort`            | string  | `"updated"`  | live    | no             | Order threads within a project by `updated` or `created`.                                                                                                                                                    |
| `confirm_destructive`    | boolean | `true`       | live    | no             | Ask before deleting a thread, reverting a checkpoint or cancelling a task. An agent's change to it waits for your yes, because it turns off the question before something is deleted, reverted or cancelled. |

<!-- end of generated table -->

```toml
[tui]
mouse = false
narrow_below = 80
tool_calls = "hide_successful"
```

#### Borders, spacing and color

`border` sets the lines around each pane, and `panes` how the panes sit together:

- `boxed` draws a box around each pane.
- `relaxed` draws the same boxes with a space around each one. Below 80 columns it falls back to `boxed`.
- `compact` draws no boxes, only one line between panes, with each title on the line above its pane.

`border = "none"` draws no lines but keeps the same layout, so each pane's title stays on its top edge and the focused pane still shows in color.

The options bar shows each key in bold cyan and what it does in your terminal's text color, with no background, as lazygit does.

The TUI draws only with your terminal's sixteen named colors and its own foreground and background, so it follows your terminal's theme, light or dark. It never sets a color of its own. To turn color off and keep only bold, dim and reverse, set `NO_COLOR` to any value, as [no-color.org](https://no-color.org) describes.

### `[keys]`

Read by the client. Bindings are grouped by context: `[keys.global]` applies everywhere, and each panel or overlay has its own context. The key reference that lists every action, its contexts and its default keys is generated from the client and returns with it.

<!-- generated from the schema: config.keys -->

| Key                       | Type                       | Default                   | Applies | Project-scoped | Meaning                                                                                                                                                                            |
| ------------------------- | -------------------------- | ------------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `keys.<context>.<action>` | string or array of strings | the action's default keys | live    | no             | The keys bound to an action in a context. An empty array unbinds the action. An agent's change to it waits for your yes, because a binding can hide or remap the keys you rely on. |

<!-- end of generated table -->

#### Default keys

The TUI keeps your hands on the keyboard and works the same in every terminal. Its keys come in layers. You only need three ideas to use all of them:

1. **The focused pane owns the keys.** The conversation, the composer and the task pane each have their own keys. The focused pane is drawn in your terminal's cyan, and its title is bold.
2. **^x moves between panes, from anywhere.** Press ^x, let go, then press a direction, as with tmux's prefix. It works while you type, so you never have to leave insert mode to switch panes.
3. **The composer is vim.** It starts in insert mode. Esc goes to normal mode, where motions, operators, text objects, visual mode, paste and undo work as in vim.

The options bar at the bottom always lists the keys of the layer you are in, and `^x ?` shows every key. You can tap anything in the bar.

> **Not built yet.** Rebinding keys: the TUI does not read `[keys]` yet, so the keys below are the ones it uses.

#### Moving between panes

Press ^x. The focused pane's title shows `^X PANES` in yellow, and the bar lists the pane keys. The next key does one thing and leaves the prefix:

| After ^x        | What it does                                        |
| --------------- | --------------------------------------------------- |
| `h` `j` `k` `l` | Focus the pane to the left, below, above or right.  |
| arrows          | The same as `h` `j` `k` `l`.                        |
| `w` or tab      | Focus the next pane.                                |
| `p` or space    | Switch to a session or bot, or start a session.     |
| `P` or `:`      | Open the command palette.                           |
| `t`             | Show or hide the task pane.                         |
| `d` `g` `m` `f` `b` | Open the diff, Git, Markdown, files or browser tool. |
| `?`             | Show every key.                                     |
| `q`             | Quit `bot`. The daemon and its sessions keep going. |
| esc, any other  | Leave the prefix and do nothing.                    |

The task pane is on the right and the composer is below the conversation, so `^x l` goes to the tasks, `^x h` comes back, `^x j` goes to the composer and `^x k` goes up to the conversation. At phone width, `^x l` opens the task pane over the conversation and `^x h` closes it.

The tool keys open the commands in [`[tools]`](#tools), in the folder of the thread on screen. Each appears only when it can run: it is set, the folder is on this machine, and for `g` it is a Git repository. Under Rex, the tool opens in a split on the right. In any other terminal, it takes the whole screen and `bot` comes back when it exits. A tool whose command has `{file}` first opens a list of the files the thread changed: pick one, or type any path from the thread's folder. A browser whose command has `{url}` first opens a list of the links in the thread, or takes an address you type. It needs no folder on this machine, and runs in the folder `bot` started in when the thread's folder is elsewhere. `{base}` is `HEAD` until botd records the commit a thread starts from.

Outside the composer, the conversation and task pane also take `p`, `P`, `t`, `?` and `q` without the prefix, and tab moves to the next pane.

#### Switching and the command palette

Two lists float over the middle of the screen, as in VS Code:

- **`^x p` switches.** It lists the sessions and bots you can switch to, decisions waiting first, and starts a new session in any project or in a folder you type. Under Rex, ctrl-t opens the selected bot or session in a new tab instead.
- **`^x P` runs a command.** It lists every command `bot` has, with its keys and what it does. Type to filter, then press enter to run one. Use it to find a command without learning its keys.

#### The task pane

The pane on the right shows the decisions waiting on you, then a card for each task. A card's top edge shows the task's state and title: a turning spinner while it works, `!` when it waits on you, `○` when idle. Under it is what the task is doing now, such as the command it runs, and then the tree of threads working on it. A thread can start other threads, so the tree can go several levels deep.

On a bot, such as `chief`, the cards are the bot's tasks: open ones first, then the last five it finished. Each task's worker threads sit under the thread that started them, and its subtasks sit under it with their own workers. A plain session has no tasks, so it is its own one task, with the threads it started and the subagents its agent ran under it. A task's chat is its first worker thread, or the bot's own thread before it has one.

The decisions sit oldest first, in one list: a tool approval or question from the harness, marked `!` with its session's title; a question an agent raised, marked `?` with its words; and an item botd raised, such as `! memory unreachable`, which leaves the list once its cause is gone. Enter on an agent's question opens its session with the composer answering it. The composer's top edge shows the question and its numbered options. Type a number or an option to pick it, or any other words to answer in your own; the next message after that is a plain message again.

| In the task pane | What it does                                                                                                      |
| ---------------- | ----------------------------------------------------------------------------------------------------------------- |
| `j` `k` `gg` `G` | Select a decision or a task.                                                                                      |
| enter            | Open a decision's session, or the selected task's menu. An agent's question opens with the composer answering it. |
| `d`              | Show the task's details: state, plan, changed files.                                                              |
| `c`              | Open the task's chat with the composer ready.                                                                     |
| `l` `h`          | Show or fold away the task's thread tree.                                                                         |
| esc              | Go back to the conversation.                                                                                      |

The task menu lists Details, Chat and every thread in the tree. Pick one with `j` `k` and enter, or press `d` or `c`. A thread botd runs opens in the main pane; a subagent opens its details, with what it was asked and what it reported. Taps work too: tap a task to open its menu, or a thread to open it. When the pane has focus, its bottom edge shows which row you are on, as `1 of 3`.

The conversation shows the same tree where the agent reached other threads and tasks: `⑂ started 2 threads`, or `⑂ reached 3 threads and tasks` when it also filed subtasks or messaged threads. Each branch shows the call's state and what it reached, such as `started Read the login code`, `filed Release note` or `messaged Also check the logout page`, and a subagent shows the first line of what it reported.

The spinner is the only thing that moves on screen, and only while a task you can see is working.

#### Writing in the composer

| In insert mode         | What it does                                       |
| ---------------------- | -------------------------------------------------- |
| enter                  | Send the message, or answer the open question.     |
| shift-enter            | Start a new line.                                  |
| alt-enter or ^j        | Start a new line, in every terminal.               |
| ^w                     | Delete the word before the cursor.                 |
| ^u                     | Delete to the start of the line.                   |
| esc                    | Go to normal mode.                                 |
| ^c                     | Interrupt the running turn.                        |

Shift-enter needs a terminal that reports it. Kitty, Ghostty, WezTerm, foot and Rex do, through the keyboard protocol they share, and `bot` turns it on when the terminal answers that it has it. Elsewhere, use alt-enter or ^j.

In normal mode, the composer takes vim's keys:

- **Motions**, with counts: `h` `j` `k` `l`, `w` `b` `e` and `W` `B` `E`, `0` `^` `$`, `gg` `G`, and `f` `t` `F` `T` with a character.
- **Operators** with a motion or a text object: `d` delete, `c` change, `y` copy. `dd`, `cc` and `yy` take whole lines.
- **Text objects** after an operator or in visual mode: `iw` `aw`, `iW` `aW`, `ip` `ap`, quotes with `i"` `a"`, `i'` and ``i` ``, and brackets with `i(` or `ib`, `i[`, `i{` or `iB`, and `i<`.
- **Shorthands**: `x` `X`, `D` `C`, `s` `S`, `Y`, `r` with a character, `J` to join lines, and `~` to switch case.
- **Insert**: `i` `a` `I` `A`, and `o` `O` to open a line below or above.
- **Paste and undo**: `p` `P` put back what was deleted or copied, `u` undoes and ^r redoes. Everything typed in one stay in insert mode is one change.
- **Visual mode**: `v` selects characters and `V` whole lines. Move to grow the selection, `o` jumps to its other end, then `d`, `c`, `y`, `p`, `J` or `~` act on it.
- **Enter** sends, and **esc** drops a count or a half-typed command. Esc does not leave the composer: `^x k` does.

The composer's title shows the mode: `INSERT` in green, `NORMAL` in blue, `VISUAL` in magenta. Keys typed toward a command, such as `2d`, show on the right of its title until the command is done.

> **Not built yet.** `.` to repeat, search with `/`, marks, macros and named registers. Copy and paste stay inside `bot`; the system clipboard is not used yet.

#### Custom keys

- A key is a name with optional modifiers joined by `+`: `ctrl+k`, `alt+enter`, `shift+tab`, `f5`, `space`, `esc`. A single character, such as `?` or `G`, needs no `shift`.
- A sequence is keys separated by spaces, such as `"g g"`.
- Setting an action replaces all of its default keys in that context. Actions you do not set keep their defaults.
- Two actions bound to the same key in one context is an error that names both.
- **Not yet available:** The TUI checks every context and action name against its action table when it starts. An unknown name is then an error with its file, line and column and the nearest known name, like an unknown key. The TUI does not pass its action table yet, so every name is accepted. The server and `bot config check` do not have the action table, so they accept any name.
- A project's scripts are actions too, named `script.<name>`, in the `threads` and `transcript` contexts. They have no default keys.

```toml
[keys.global]
help = ["?", "f1"]
command_palette = "ctrl+p"

[keys.composer]
send = "ctrl+enter"
newline = "enter"

[keys.threads]
"script.test" = "t"
```

### `[tools]`

Read by the client. The TUI draws no diff viewer, Git client, Markdown reader, file manager or browser: it runs the ones you name here, in the folder of the thread on screen. Under Rex a tool opens in a split beside the thread. In any other terminal the TUI hands the whole screen to the tool and comes back when it exits. A tool you leave unset has no action, and `git` is offered only in a Git repository. The editor is always `$VISUAL` or `$EDITOR`. [Your own tools](./working-with-bots.md#your-own-tools) suggests a program for each kind.

<!-- generated from the schema: config.tools -->

| Key        | Type   | Default | Applies | Project-scoped | Meaning                                                                                                                                                                                                              |
| ---------- | ------ | ------- | ------- | -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `diff`     | string | not set | live    | no             | A diff viewer for the thread's changes, such as `git diff {base} \| ydiff -s`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `git`      | string | not set | live    | no             | A Git client, such as `lazygit`. Offered only in a Git repository. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.             |
| `markdown` | string | not set | live    | no             | A Markdown reader, such as `leaf --watch {file}`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                              |
| `files`    | string | not set | live    | no             | A file manager, such as `yazi`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                |
| `browser`  | string | not set | live    | no             | A terminal browser for a link in the thread, such as `carbonyl {url}`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.         |

<!-- end of generated table -->

```toml
[tools]
diff = "ydiff -s"
git = "lazygit"
markdown = "leaf --watch {file}"
files = "yazi"
browser = "carbonyl {url}"
```

### `[notifications]`

Read by the client. While the TUI runs, it tells the server whether you are using it: focused when the terminal gains focus or you type or click, in the background when the terminal loses focus. The server then sends it what you should hear about, from every thread and bot on that host, and the TUI shows each one in the options bar until your next key, rings the bell and shows a desktop notification as these keys say. The server sends only the events its [`[notify] events`](#notify) names, and `events` here picks from those. A terminal that sends no focus events counts as focused while you type.

<!-- generated from the schema: config.notifications -->

| Key                 | Type             | Default                                        | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                          |
| ------------------- | ---------------- | ---------------------------------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events`            | array of strings | `["decision", "task_finished", "task_failed"]` | live    | no             | What to notify about: `decision` (something waits on you), `task_finished`, `task_failed`, `turn_finished`, `turn_failed`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `bell`              | boolean          | `true`                                         | live    | no             | Ring the terminal bell. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                    |
| `desktop`           | boolean          | `false`                                        | live    | no             | Show an operating system notification, through `osascript` on macOS or `notify-send` on Linux. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                             |
| `skip_when_visible` | boolean          | `true`                                         | live    | no             | Do not notify about the thread that is on screen. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                          |

<!-- end of generated table -->

Under Rex, the pane's status already shows what waits on you, on every device that views it, whatever these keys say.

```toml
[notifications]
events = ["decision", "task_failed"]
desktop = true
```

### `[notify]`

Read by the server. When something waits on you, the server tells the front ends you are using now. A front end reports whether it is in use, in the background or idle; the TUI reports it from terminal focus events and your input. A front end that has not reported is never in use, and you are told through the notifiers. When no front end is in use, the server tries the front ends that registered as notifiers, and then the notifiers below in order until one succeeds. `[notifications]` still decides how a front end in use shows what it is sent. The [wire notifications](./specs/wire/notifications.md) page has the rules.

<!-- generated from the schema: config.notify -->

| Key          | Type             | Default                                        | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                  |
| ------------ | ---------------- | ---------------------------------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events`     | array of strings | `["decision", "task_finished", "task_failed"]` | live    | no             | What to notify about, as in `[notifications]`: `decision`, `task_finished`, `task_failed`, `turn_finished`, `turn_failed`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                         |
| `idle_after` | duration         | `"5m"`                                         | live    | no             | How long a focused front end may go without input before it counts as idle. From `1s` to `1d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                     |
| `notifiers`  | array of tables  | `[{ kind = "system" }]`                        | live    | no             | Where to send what waits on you when no front end is in use, tried in order until one succeeds. See the notifier keys below. Its values are secret: botd shows the names and redacts every value, in `bot config` output, in logs and on the wire. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |

<!-- end of generated table -->

Notifier keys:

<!-- generated from the schema: config.notify.notifiers -->

| Key       | Type             | Used by   | Meaning                                                                                                                                                                                                                                                    |
| --------- | ---------------- | --------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kind`    | string           | all       | `system`, `command` or `webhook`.                                                                                                                                                                                                                          |
| `events`  | array of strings | all       | The events this notifier takes, from the `events` of `[notify]`. Absent means all of them.                                                                                                                                                                 |
| `command` | array of strings | `command` | The program and its arguments, run with no shell, in the server's environment and in your home folder. The notification is JSON on its standard input, and it must exit 0 within 10 seconds. A first item that starts with `~/` is under your home folder. |
| `url`     | string           | `webhook` | Where to `POST` the JSON. `https://`, or `http://` for a loopback address.                                                                                                                                                                                 |
| `secret`  | string           | `webhook` | Signs the body with HMAC-SHA256 in the `X-Botd-Signature` header: an absolute path or one under `~/` to a file that holds the secret, or the name of an environment variable of the server. Never the secret itself.                                       |

<!-- end of generated table -->

A notification carries the question, its choices and the decision's id, never a token, so a notifier can show an ask but cannot answer it. Nothing leaves the machine unless you add a `command` or `webhook` notifier. With `notifiers = []` only the front ends in use and the registered notifiers are told, and nothing is recorded when there is none. A `command` notifier runs in the server's own environment, so a script finds `PATH` and `HOME` and also any secret the server's environment holds, in your home folder and in a process group the server kills when the script runs past 10 seconds. It gets the notification as JSON on standard input, and a `webhook` notifier gets it as the body of a `POST`, signed in `X-Botd-Signature` when it has a `secret`. The text is what the agent wrote, so a script that forwards it sends it wherever the script sends it. A webhook's URL can carry a token, so botd treats the whole `notifiers` value as secret: it shows the names and redacts every value, in `bot config` output, in logs, in the diff of a change and on the wire. Every notification sent and every notifier that failed is a `notify.sent` or `notify.failed` step in the [activity log](./commands.md#bot-log).

```toml
[notify]
idle_after = "10m"
notifiers = [
  { kind = "system" },
  { kind = "command", events = ["decision"], command = ["~/.config/botd/scripts/ntfy-push"] },
  { kind = "webhook", events = ["task_failed"], url = "https://hooks.example.com/botd", secret = "~/.config/botd/webhook-secret" },
]
```

### `[schedule]`

Read by the server. Scheduled tasks themselves are created from the TUI, the command line or a bot, and are stored with your threads.

<!-- generated from the schema: config.schedule -->

| Key        | Type    | Default      | Applies | Project-scoped | Meaning                                                                                                                                    |
| ---------- | ------- | ------------ | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `enabled`  | boolean | `true`       | live    | no             | Off, no scheduled task fires. Tasks are kept. An agent's change to it waits for your yes, because it turns every scheduled task on or off. |
| `missed`   | string  | `"run_once"` | live    | no             | A fire time missed while the server was down: `run_once` runs it once after start, `skip` waits for the next.                              |
| `timezone` | string  | `""`         | live    | no             | IANA time zone for daily times, such as `Europe/Amsterdam`. Empty means the server machine's time zone.                                    |

<!-- end of generated table -->

```toml
[schedule]
missed = "skip"
timezone = "America/New_York"
```

### `[bots]`

Read by the server. Each bot is its own file. See [Bot files](#bot-files).

<!-- generated from the schema: config.bots -->

| Key        | Type    | Default   | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                 |
| ---------- | ------- | --------- | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `default`  | string  | `"chief"` | live    | no             | The bot that plain `bot`, `bot run` and `bot capture` use when none is named. `chief` is the bot botd writes on first start. Empty means each command must name one. The name is checked against `bots/` when it is used, not when the file loads. An agent's change to it waits for your yes, because it changes which bot answers when you name none. |
| `max_hops` | integer | `6`       | live    | no             | How many steps from one bot to another one action may cause: a message, a handed-off task or an escalation counts one, and what the bot that receives it does in turn counts the next. A step past the limit is refused and raised to you. `0` lets no bot reach another. No agent changes it, because it holds for every bot at once.                  |

<!-- end of generated table -->

```toml
[bots]
default = "writer"
```

`max_hops` is the most bot-to-bot steps that may follow one action of yours: a message, a hand-off or an escalation from one bot to another is a step, and so is each one a bot sends after reading one. A step past the limit is refused, and an item in your [decision queue](./commands.md#bot-decide) says so. `0` lets no bot reach another. See [Access](#access).

### `[ask]`

Read by the client. How `bot ask` starts a session. An ask is a plain session like any other: it is kept, listed by `bot sessions` and resumed with `bot ask -r` or `bot attach --session`. It goes to no bot, so it gets no priming and files no task. See [`bot ask`](./commands.md#bot-ask).

<!-- generated from the schema: config.ask -->

| Key             | Type             | Default                                                          | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                    |
| --------------- | ---------------- | ---------------------------------------------------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `mode`          | string           | `"once"`                                                         | live    | no             | After the first reply: `once` prints it and exits, `continue` waits in the terminal for another question, `tui` opens the session in the TUI.                                                                                                              |
| `run_in`        | string           | `"scratch"`                                                      | live    | no             | Where an ask runs: `scratch` (a folder of its own under botd's data directory) or `here` (the project around the current directory, as `bot new` finds it). An agent's change to it waits for your yes, because it changes where your next `bot ask` runs. |
| `preset`        | string           | `""`                                                             | live    | no             | A preset whose model, options, instructions, permission mode and tools an ask uses instead of the keys below. Empty means the keys below. An agent's change to it waits for your yes, because it changes which preset your next `bot ask` runs with.       |
| `model`         | string           | `threads.default_model`                                          | live    | no             | `profile/model`. An agent's change to it waits for your yes, because it changes the model your next `bot ask` runs on.                                                                                                                                     |
| `model_options` | table            | `threads.default_model_options`                                  | live    | no             | Model options by id. An agent's change to it waits for your yes, because it changes the model your next `bot ask` runs on.                                                                                                                                 |
| `tools`         | array of strings | `["web"]`                                                        | live    | no             | The kinds of tool an ask may use, as in a preset. `bot ask --here` adds `read`. An agent's change to it waits for your yes, because it changes which tools an agent may use.                                                                               |
| `instructions`  | string           | `"Answer briefly, in plain text that reads well in a terminal."` | live    | no             | Given to the agent ahead of the first question. An agent's change to it waits for your yes, because it is what an agent is told when you ask.                                                                                                              |

<!-- end of generated table -->

```toml
[ask]
mode = "continue"
model = "claude/haiku"
tools = ["web", "read"]
```

### `[memory]`

Read by the server at start. Which memory server bots use. See [`bot memory`](./commands.md#bot-memory).

<!-- generated from the schema: config.memory -->

| Key      | Type   | Default     | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| -------- | ------ | ----------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `server` | string | `"botmemd"` | boot    | no             | Where the memory server is: `botmemd` (its socket in this machine's runtime directory), the path of a Unix socket, or an `http://` or `https://` URL. `off` turns memory off. Over TCP the address must be HTTPS unless it is loopback. Tokens for a server over TCP are not config: `bot memory login <bot>` stores them in `client/memory-tokens.toml`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |

<!-- end of generated table -->

```toml
[memory]
server = "http://127.0.0.1:4673"
```

### `[botmemd]`

Read by botmemd at start. How it fills a priming. The formula these keys feed is on the [botmemd](./botmemd.md#how-a-priming-is-filled) page.

<!-- generated from the schema: config.botmemd -->

| Key                  | Type     | Default | Applies | Project-scoped | Meaning                                                                                                                                                                                              |
| -------------------- | -------- | ------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `citation_weight`    | integer  | `50`    | boot    | no             | Percent of weight each fresh citation adds to a match in the cued layer. `0` ranks by text alone. An agent's change to it waits for your yes, because it changes what every bot remembers and reads. |
| `citation_half_life` | duration | `"30d"` | boot    | no             | How long until a citation counts half. From `1d` to `3650d`. An agent's change to it waits for your yes, because it changes what every bot remembers and reads.                                      |
| `recent_window`      | duration | `"14d"` | boot    | no             | How far back the recent layer reaches for the bot's episodes. From `1h` to `3650d`. An agent's change to it waits for your yes, because it changes what every bot remembers and reads.               |
| `due_window`         | duration | `"7d"`  | boot    | no             | How soon an intent must fall due to stand in the recent layer. From `1h` to `3650d`. An agent's change to it waits for your yes, because it changes what every bot remembers and reads.              |
| `search_chars`       | integer  | `1000`  | boot    | no             | How many characters of the event the cued layer searches with. An agent's change to it waits for your yes, because it changes what every bot remembers and reads.                                    |

<!-- end of generated table -->

```toml
[botmemd]
citation_weight = 0
recent_window = "30d"
```

## Bot files

`$XDG_CONFIG_HOME/botd/bots/<name>.toml`. The file name without `.toml` is the bot's name: lowercase letters, digits and `-`. A bot is a long-lived agent with one standing thread. Its working directory is its home, `$XDG_DATA_HOME/botd/bots/<name>/`, where it keeps its own notes. Changes apply from its next turn.

A bot's `id` keeps its standing thread and its history when you rename the file. botd writes one into chief's file. Without an `id` key, the id comes from the file name, so renaming the file makes a new bot: add `id = "…"` (any lowercase UUID) before you rename one.

A bot can also have a soul, `bots/<name>.soul.md`, a Markdown file that says how it sounds, what it values and what it will not do. A `soul` key names a shared soul file instead. See [Souls](./souls.md).

A bot can have skills: Agent Skills folders in `$XDG_CONFIG_HOME/botd/skills/`, named by a `skills` key, which the bot loads when a job calls for them. Bots, teams and skills can also come from a marketplace. See [Skills](https://github.com/odonckers/botd/blob/main/plans/skills.md) and [Marketplace](https://github.com/odonckers/botd/blob/main/plans/marketplace.md). Neither is built yet.

An `[access]` table in the file says whom the bot may reach and what it may do. See [Access](#access).

<!-- generated from the schema: bot -->

| Key               | Type   | Default                         | Meaning                                                                                                                                                                                                                                                                                         |
| ----------------- | ------ | ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `id`              | string | derived from the name           | The bot's stable id, which keeps its standing thread and its history when the file is renamed. Without it the id comes from the file name. No two files may have one id. No agent changes it, because the id makes a bot the bot it is, with its history and memory.                            |
| `description`     | string | `""`                            | Shown beside the bot in the TUI and in `bot run --help`.                                                                                                                                                                                                                                        |
| `instructions`    | string | required                        | Standing instructions, given to the agent ahead of everything else in its thread.                                                                                                                                                                                                               |
| `model`           | string | `threads.default_model`         | `profile/model`.                                                                                                                                                                                                                                                                                |
| `model_options`   | table  | `threads.default_model_options` | Model options by id.                                                                                                                                                                                                                                                                            |
| `permission_mode` | string | `threads.permission_mode`       | The bot's own permission mode. Worker threads it starts take theirs from their preset or `[threads]`. An agent's change to it waits for your yes, because it changes a permission mode.                                                                                                         |
| `soul`            | string | `bots/<name>.soul.md`           | The bot's soul file, relative to `$XDG_CONFIG_HOME/botd/`, and under it: no absolute path and no `..`. Empty means no soul. A file named here that does not exist is an error that names it. An agent's change to it waits for your yes, because it names the file the bot's soul is read from. |

<!-- end of generated table -->

### Changing a bot

botd looks at the `bots/` directory every two seconds and applies an added, edited or removed file without a restart, from the bot's next turn. A bot whose file names no model, options or permission mode takes them from `[threads]`, so a change there reaches it too.

- A file that does not load, or names a profile that is not configured, is reported in the server log and leaves its bot as it was. A server that starts while the file is broken runs that bot with no soul and no instructions until it is fixed.
- A `bots/` directory that cannot be listed changes nothing: no bot is removed because botd could not read the folder.
- A bot is never named `botd` or for you. `botd` is the daemon's own name in the [origin](./commands.md#who-wrote-a-step) of what it writes, and your name, the account that runs the daemon, is your own address, so a bot of that name would write as you. A file that names either is reported and ignored, as is a bot another bot tries to create under either.
- No two files may have the same `id`. botd uses the first, by name, and reports the second with both paths.
- Change a bot's profile and its standing thread is archived and replaced. Changing only the model or the permission mode keeps the same thread.
- Delete a file and the bot leaves the shell. Its threads and its memory stay.

### chief

The first time botd starts and finds no `bots/` directory, it writes one bot file, `chief.toml`, and its soul, [`chief.soul.md`](./souls.md#chiefs-soul), and `[bots] default` already names it. chief is an ordinary bot. Edit it, rename it or delete it, and botd leaves your change alone: it never writes the file again. To get the original back, delete the whole `bots/` directory while botd is stopped.

```text
# ~/.config/botd/bots/chief.toml
id = "<a new id, written once>"
description = "Your first bot. Takes any task, and sets botd up with you."
instructions = """
You are chief, the first bot on this machine. Take any task I hand you,
plan it, and start worker threads for it. Raise a decision when you need me.

You also set botd up for me. When I ask for another bot, a routine, a
script or a change in settings, make it with `bot`, then show me what
you wrote. Ask when you are not sure what I want. A change to access
waits for my yes in the decision queue, so tell me when one is there.
"""

[access]
talk_to = ["all"]
delegate_to = ["all"]
oversee = "team"
sessions = "start"
create_bots = "ask"
configure = ["self", "settings", "all"]
```

The file names no model, so chief runs on `threads.default_model`: by default the first enabled profile, Claude Code or Codex. Its `[access]` lets it message and hand tasks to every bot, read the bots below it, and write new bots, which you see whole in the decision queue first. Its `sessions` lets it open plain sessions on a project with `bot new`. Its `configure` lets it change any setting, any bot's file and its own soul through `bot`, though a change to any `[access]` table, `ask_before` list or permission mode waits for your yes, and chief can never give any bot more access than it has itself. A soul it changes waits for your yes too, because `soul` is `ask` by default. See [Set up your bots](./setup.md).

### Access

The `[access]` table of a bot file says what the bot may do beyond its own tasks. With no table, a bot reaches no other bot, starts worker threads for its own tasks, and opens no session. Nothing here limits you: you can message any bot.

<!-- generated from the schema: bot.access -->

| Key           | Type             | Default  | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| ------------- | ---------------- | -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `reports_to`  | string           | `""`     | The bot this one reports to. Empty means it reports to you. A loop, or a name with no bot file, makes the file unusable and names the bots involved. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                                      |
| `talk_to`     | array of strings | `[]`     | Bots it may message on its own: names, and the groups `manager`, `reports`, `team`, `peers` and `all`. A bot may always answer a message it received. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                                     |
| `delegate_to` | array of strings | `[]`     | Bots it may hand tasks to, named as in `talk_to`. The outcome comes back to it, and its own task waits for it. Empty by default: a bot hands a task to no bot until its file says so. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                     |
| `escalate`    | boolean          | `true`   | Whether it may take a question or blocker to the bot it reports to, and so message that bot about a task they share. A bot that reports to you escalates as a decision in your queue. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                     |
| `oversee`     | string           | `"none"` | Whose steps in `bot log` it may read: `none`, `reports` or `team`. A bot that oversees a bot may also message it about a task they share. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                                                 |
| `sessions`    | string           | `"none"` | What it may do with plain sessions through `bot`: `none`, `start` (open them with `bot new`, in a project it names, and read, message and stop the ones it opened) or `manage` (also list the newest plain sessions with `bot sessions`, and read, message and stop any plain session). A session it opens runs in no wider a permission mode than its own, and a bot has at most 3 open at once. A message into a session that runs wider than the bot, in permission mode or tools, waits for your yes. An agent's change to it waits for your yes, because it changes a bot's `[access]` table. |
| `create_bots` | string           | `"no"`   | `no`, `ask` (you see the whole file in the decision queue before it is written) or `yes`. A new bot reports to its maker or below and never has more access than its maker. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                               |
| `configure`   | array of strings | `[]`     | What it may change through `bot`: `self` (its own file and soul), `settings` (`config.toml` and the presets), bot names, and the groups `manager`, `reports`, `team`, `peers` and `all`. A change to any `[access]` table, `ask_before` list or permission mode always waits for your yes, and a bot never gives any bot more access than it has. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                         |
| `soul`        | string           | `"ask"`  | What happens when it changes a soul it may configure: `ask` (the diff waits for your yes), `tell` (written at once, and the diff is in `bot log`) or `locked` (only you can change it). The setting of the bot whose soul changes decides. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                |
| `ask_before`  | array of strings | `[]`     | Steps that wait for your approval: `message_bot` (which also holds an escalation to a bot), `hand_off_task`, `start_worker`, `start_session`, `read_session`, `message_session`, `stop_session`, `create_bot` and `configure`. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                            |

<!-- end of generated table -->

`talk_to` and `delegate_to` take bot names and these groups, worked out from the bot files at each request: `manager` (the bot this one reports to), `reports` (bots that report to this one), `team` (every bot below it), `peers` (bots with the same manager, and bots that report to you are peers of each other) and `all`. A bot is never in its own list, so `all` leaves it out. A group name is not a bot name, so a file called `team.toml` is not used. The address of a bot on a linked daemon, such as `support@acme`, is not accepted yet.

```toml ~/.config/botd/bots/writer.toml
description = "Drafts posts and docs."
instructions = "You write. Ask the researcher for facts, and take anything you cannot settle to chief."

[access]
reports_to = "chief"
talk_to = ["peers"]
delegate_to = []
ask_before = ["hand_off_task"]
```

**Checked when the request arrives.** An agent's request to message, hand off to, escalate to or create a bot is checked against the files as they are at that moment, so an edit applies to the bot's next request. A refusal changes nothing, says which key would allow the request, and is a step in [`bot log`](./commands.md#bot-log). A refusal never says whether a bot you may not reach exists: it answers that no bot you can reach has that name. An agent cannot change any of these keys through botd's tools: a bot never gives itself or another bot more access.

**What the table binds.** Access binds the tools botd gives an agent. It does not bind an agent that can write the folder the bot files are in: an agent that may run commands or edit files where it likes, as the permission modes `auto` and `full_access` allow, can edit a bot file, and botd reads the edit as yours. Keep every bot's project and home out of `$XDG_CONFIG_HOME/botd/`, run a bot that must not widen itself in a mode that holds edits and commands for your approval, and watch `bot log` for edits you did not make.

**The tree.** `reports_to` names the bot above this one. A file whose `reports_to` names a bot with no file, or that is part of a loop, is not used, and the server log names the bots involved. A bot whose file stops loading keeps its place in the tree, its soul and its instructions, and reaches no bot until the file loads again: `talk_to` and `delegate_to` read as empty, `oversee` as `none`, `create_bots` as `no` and `escalate` as off, and its `ask_before` holds as it did. So an edit that was meant to narrow a bot's access and has a typo narrows it all the way, and the log says which file is broken.

**Which keys act.** Every key of the table acts, through the tools on the [agent tool endpoint](./specs/agent-tools.md) and `bot log`. `oversee` and `escalate` also give reach: a bot may message the bot it reports to, if `escalate` is on, and every bot it oversees, about a task they share, whatever its `talk_to` says.

**Changing settings.** `configure` names what a bot may change with `bot config set`, `bot config unset` and `bot soul edit`: `self` (its own bot file and soul), `settings` (`config.toml` and the preset files), bot names, and the groups. A bot with no `configure` changes nothing, and an agent that asks is refused with the key that would allow it. Every change is checked against the config schema before a file is written, written to the same TOML file you edit, and logged as a `config.changed` step in [`bot log`](./commands.md#bot-log) with its diff and the bot that made it. What waits for your yes, in the decision queue:

- every key under `[access]` and every `ask_before` list in a bot file;
- anything that changes what a session may run, where, or on what instructions or model: `permission_mode`, `tools`, `run_in`, `preset`, `model`, `model_options` and `instructions` in `[ask]`, in a bot file or in a preset, `plan` in a preset, `threads.default_model`, `threads.default_model_options`, `threads.run_in`, the `instructions` and `writer_model` of `[git]`, and `worktrees.remove_*`;
- what starts or redirects work on its own: `bots.default` and `schedule.enabled`;
- what hides a question or remaps a key in your terminal: `tui.confirm_destructive` and `keys`;
- a change to the file of another bot, whatever the key, unless that bot reports to the bot that asks or below it, has no more `[access]` than it and runs in no wider permission mode, because what the asker writes into such a bot's instructions or model steers more than the asker may do itself;
- every table of `config.toml` that can run commands, open the network, name a credential or reach another server: `[profiles]`, `[providers]`, `[server]`, `[store]`, `[hosts]`, `[notifications]`, `[memory]` and `[botmemd]`.

Each key of the tables below says which of these it is: **free** for an agent with `configure`, **waits** for your yes, or **never** for an agent. The same column is in `bot config schema`.

A bot never gives itself or another bot more than it has: a `reports_to` that moves a bot out of its place, a name added to `talk_to` or `delegate_to` that the bot does not reach itself, or a wider `create_bots`, `configure`, `soul` or `permission_mode` is refused before it is shown to you. A bot's `id`, `threads.ask_before`, `threads.permission_mode` and `bots.max_hops` are yours alone, and a key that holds a secret cannot be set or unset by an agent. Keys are compared as parsed, so a quoted or spaced spelling of a key is the same key. A secret never appears in a diff, in the approval or in `bot log`, not as a changed line and not as the line next to one, and unsetting one shows that it was removed and not what it held.

`soul` says what happens when the bot changes a soul it may configure, and the setting of the bot whose soul changes decides: `ask` (the diff waits for your yes, the default), `tell` (written at once, and the diff is in `bot log`) or `locked` (only you can change it). A bot changes only a soul that is its own file, `bots/<name>.soul.md`: a change that points a bot's `soul` at another path, and a soul that another declared bot reads too, are yours alone. Other edits to a bot whose `soul` you pointed elsewhere go through as usual. The approval of a change that moves a bot under the bot that asks says that it widens that bot's own reach.

The skill botd hands an agent is built for each session when it opens, and says which bot the agent is. A worker is told that it changes no settings. The rules of what an agent may change are in `bot help --agent`, and the skill points there. A change from an agent is made only through a running server. With no server answering, `bot` refuses when `BOTD_AGENT` is set in its environment or in the environment of any process above it, which botd sets for every agent it runs, and it refuses for anyone while a server holds the lock on the data directory or a runtime record names a live process, each looked for where the environment says and where it does not: under the account's home directory and in `/run/user/<uid>`. The server reads the same marker from `/proc/<pid>/environ` of a connecting process and its ancestors, so a `bot` call that removes the variable for itself is still an agent's, and an agent it cannot tie to a thread changes nothing. This is a guard against a `bot` command doing what the server would refuse, and it is not a sandbox: an agent that can run a shell can still edit the files directly, or start `bot` from a process botd cannot trace to the agent, and what it writes that way is not checked. Keep an agent that must not do that in a permission mode that does not allow a shell.

**Not built yet.** `skills` (what happens when the bot writes a [skill](https://github.com/odonckers/botd/blob/main/plans/skills.md#bots-that-write-skills)) is specified and not accepted yet: the server rejects it as an unknown key, so that no file says more than botd does. So are the steps `run_script` and `send` of `ask_before`. `configure` takes no `routines` or `scripts` until there are such files.

**Sessions.** `sessions` lets a bot open, list, read, message and stop plain sessions through `bot`, from its shell. `none` (the default) refuses all of it. `start` lets it run `bot new --project <folder> <prompt>`, which opens a session on a project folder and sends it the prompt as its first message; the project must be a folder that exists, and botd resolves its symbolic links and refuses a path with a `..` part. It also lets the bot read, message and stop the sessions it opened, with `bot session show`, `send` and `stop`. `manage` adds `bot sessions`, which lists the newest 100 plain sessions that are not archived, and lets the bot read, message and stop any plain session, whoever opened it. A bot's standing thread and a worker thread are never reached this way: they are not sessions. Only the bot's own threads may do any of it, and a worker may not. It goes through `bot`, not the tool endpoint, so a bot that cannot run `bot` cannot open or reach sessions. A session a bot opens is a session like any other, and you can attach to it, read it and stop it. It carries the bot as its origin, so the log says which bot opened it, and the thread records the bot as the one that opened it. A message a bot sends into a session reaches it framed with the bot's name, so the agent in the session knows it is not you, and the log says which bot sent it. A session runs on the bot's own harness and model, in no wider a permission mode than the bot's own thread runs in and with no more tools. It starts with no bot and no tasks, and it has no agent tools, so it cannot open sessions in turn. A bot has at most 3 sessions it opened that are open at once: not archived, with a turn running or waiting. A call past that is refused, and the bot can try again when one finishes or you archive it. `start_session` in `ask_before` holds the step: the decision shows the bot, the resolved project, the profile and model, the permission mode, the tools and the prompt whole, and the session opens when you approve, only if the folder still resolves to the same place. `read_session`, `message_session` and `stop_session` hold the three ways of reaching a session in the same way: the decision shows the bot, the session's id, title and project and, for a message, the text whole, and the step is done when you approve, only if the bot may still reach the session. A `message_session` into a session that runs in a wider permission mode than the bot, or with a kind of tool the bot lacks, waits for your yes whatever `ask_before` says, and the decision names the session's mode and tools, because the message makes the session do work the bot could not. `stop_session` also withdraws the decisions the session has open. `start_session` never holds `bot sessions`. A refused call is a step in the bot's thread, and so is a held one. A call with an invalid project, title or prompt is refused and is not logged as a refusal of the bot's access.

**Approvals.** `ask_before` lists the steps that wait for your yes:

| Step | What waits |
| --- | --- |
| `message_bot` | A message to another bot, and an escalation to the bot above. |
| `hand_off_task` | Handing a task to another bot. |
| `start_worker` | Starting a worker thread. |
| `start_session` | Opening a plain session with `bot new`. |
| `read_session` | Reading a plain session with `bot session show`. |
| `message_session` | Sending a message into a plain session with `bot session send`. |
| `stop_session` | Stopping a plain session's work with `bot session stop`. |
| `create_bot` | Writing a new bot file. |
| `configure` | Any change with `bot config set`, `bot config unset` or `bot soul edit` by this bot, whether or not it would wait anyway. |

A gated step is an approval in the [decision queue](./commands.md#bot-decide), showing everything the step would do, whole. The agent that asked is told so and goes on with other work. When you approve, botd does the step, checking access again, and tells the agent what came of it. When you deny, the agent is told that, with your words. A step in `[threads] ask_before` or in the bot's file is gated, and one list cannot lift what the other asks for. `create_bots = "ask"` gates `create_bot` too. An escalation by a bot that reports to you is not gated, because it is already a decision in your queue.

**New bots never outrank their maker.** A bot file written by `create_bot` reports to its maker or to a bot below it. Its `talk_to` and `delegate_to` reach no bot its maker may not reach in the same way. `create_bot` takes bot names for those two lists, and no group, because a group would mean other bots for the new bot than for its maker. Its `escalate`, `oversee` and `create_bots` are no more than its maker's, its `ask_before` holds every step its maker's does, and its permission mode is no higher than its maker's. It never takes the name of a bot that was removed, or of a file that does not load, and never a name that has a soul file, so a new bot cannot inherit the history, memory or soul of another.

## Preset files

`$XDG_CONFIG_HOME/botd/presets/<name>.toml`. A [preset](./glossary.md#terms) is a starting point for a worker thread, which you start yourself, fan out to several presets at once, or let a bot start. The file name without `.toml` is the preset's name. Changes apply to threads started afterwards.

<!-- generated from the schema: preset -->

| Key               | Type             | Default                            | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ----------------- | ---------------- | ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `description`     | string           | `""`                               | Shown in the preset picker and to bots choosing a preset.                                                                                                                                                                                                                                                                                                                                                                      |
| `instructions`    | string           | required                           | Given to the agent ahead of the prompt. An agent's change to it waits for your yes, because it is what an agent is told when a session starts from the preset.                                                                                                                                                                                                                                                                 |
| `ask_before`      | array of strings | `[]`                               | Steps that wait for your approval in every thread a bot starts from the preset, on top of its bot's own `ask_before` and `[threads] ask_before`, and the steps the thread that started it holds. The list is read when the thread starts, so a change applies to threads started afterwards. An agent's change to it waits for your yes, because it changes which steps wait for your yes in a thread started from the preset. |
| `model`           | string           | `threads.default_model`            | `profile/model`. An agent's change to it waits for your yes, because it changes the model a session from the preset runs on, and `bot ask` uses the preset you name in `ask.preset`.                                                                                                                                                                                                                                           |
| `model_options`   | table            | `threads.default_model_options`    | Model options by id. An agent's change to it waits for your yes, because it changes the options of the model a session from the preset runs on.                                                                                                                                                                                                                                                                                |
| `permission_mode` | string           | `threads.permission_mode`          | As in `[threads]`. An agent's change to it waits for your yes, because it changes a permission mode.                                                                                                                                                                                                                                                                                                                           |
| `plan`            | boolean          | `false`                            | Start in plan mode, where the agent proposes a plan before it edits. Needs a harness with plan mode. An agent's change to it waits for your yes, because it changes whether a session from the preset plans before it edits.                                                                                                                                                                                                   |
| `run_in`          | string           | `threads.run_in`                   | `project` or `worktree`. An agent's change to it waits for your yes, because it changes where a session from the preset runs.                                                                                                                                                                                                                                                                                                  |
| `tools`           | array of strings | `["read", "edit", "shell", "web"]` | The kinds of tool the agent may use: `web` (search and fetch pages), `read` (read files), `edit` (change files) and `shell` (run commands). botd never emulates a limit: a thread whose harness cannot hold the agent to this list does not start. An agent's change to it waits for your yes, because it changes which tools an agent may use.                                                                                |

<!-- end of generated table -->

```toml ~/.config/botd/presets/reviewer.toml
description = "Reads the working tree changes and reports bugs, without editing."
model = "codex/gpt-5-codex"
permission_mode = "approval_required"
plan = true
instructions = "You are a code reviewer. Report bugs and missing tests, most serious first. Do not edit files."
```

**A bot starts a worker from a preset** with `preset` in `start_worker`. The preset is read when the call is made and resolved to what the worker runs. The profile, model and options are the preset's, or `threads.default_model` and `threads.default_model_options` where it says none. The permission mode is the call's `permission_mode` if it has one, else the preset's, else `threads.permission_mode`; the argument replaces the preset's mode, and only the result is checked. A mode the call or the preset names that is wider than the bot's own refuses the step, and a mode that only `threads.permission_mode` supplies is cut to the bot's, so a preset never gives a worker more than the bot that starts it has. A tool the bot lacks refuses the step too. A preset with `plan = true` or `run_in = "worktree"` is refused for a bot, because a bot-started worker has neither yet. The preset's `instructions` go ahead of the prompt. A preset that runs on another profile or model than the bot's is held for your yes, whatever `ask_before` says, and the approval names the preset, the profile and model, the mode, the tools, the steps held and the instructions and prompt whole. It is done only if the preset resolves to the same text when you approve, so editing the preset in between refuses the step. The preset's `ask_before` is copied onto the thread when it starts, so later edits to the file change threads started afterwards and leave this one as it was. The worker's own steps wait for your yes in those steps, on top of the lists in its bot's file and in `[threads]`, and a worker it starts holds the same steps in turn: a step held for a thread is held in every thread below it.

## Workflow files

`$XDG_CONFIG_HOME/botd/workflows/<name>.toml`. A workflow is a declarative file of steps. Its format is not specified yet.

## Settings by folder: `[[folders]]`

A `[[folders]]` entry in `config.toml` names a folder and sets project-scoped keys for every project under it. Use it to give all the projects in one place the same settings, above all `threads.default_model`: the model names a profile, and a profile has its own sign-in, so a folder can choose the account its projects use.

| Key    | Type   | Meaning                                                                                                                  |
| ------ | ------ | ------------------------------------------------------------------------------------------------------------------------ |
| `path` | string | Required. The folder: an absolute path, or one starting with `~/`. A relative path is an error. It applies to every project under it. |

An entry also holds the tables of `.botd.toml`, with the same project-scoped keys of `[threads]`, `[worktrees]` and `[git]`, written as `[folders.threads]` and so on. It has no scripts and no worktree setup, which only a project's own file may hold. The permission mode is never project-scoped, so no entry can set it.

A folder holds a project when the project's root is the folder or inside it, compared by path components after links are resolved. `~/work` holds `~/work/shop`, and does not hold `~/workshop`. When several entries hold a project, the narrower folder overrides the wider one, whatever order they have in the file. The project's `.botd.toml`, environment variables and flags override all of them.

```toml
[threads]
default_model = "claude-personal/opus"

[[folders]]
path = "~/work"

[folders.threads]
default_model = "claude-work/opus"

[[folders]]
path = "~/work/side-project"

[folders.threads]
default_model = "claude-personal/opus"
```

A new session, an ask that runs in a project and a worker of a bot whose file names no model or model options, on a task with a project, take the model of the project they start in, so `threads.default_model` set in an entry picks the profile. The server reads these layers when the thread starts, and `describe_server` answers them when a client names a project ([Defaults by project](./specs/wire/frames.md#defaults-by-project)). A thread that has started keeps its profile. A client that talks to a server without that field gets the server's own default model.

An error in an entry, such as a key that is not project-scoped, is an error in `config.toml`: it is reported with its file and line, and a server does not start with it. That differs from a project file, which botd ignores as a whole when it has an error. `bot config get` shows the entry's file and line as the layer a value came from. [Two Claude sign-ins, picked by folder](./harnesses.md#two-sign-ins-picked-by-folder) shows the entries in use.

## Project file: .botd.toml

A project may carry `.botd.toml` at its repository root. It holds scripts, worktree setup, and project-scoped overrides of `[threads]`, `[worktrees]` and `[git]`. Only keys marked project-scoped in the tables above are allowed. Anything else makes botd ignore the whole file and say why.

A project file arrives with a clone or a pull, so botd never runs its commands unseen. A script or setup command runs only after you approved that exact command text for that project on that server. When the command text changes, botd asks again.

<!-- generated from the schema: project -->

| Key                                 | Type             | Default  | Meaning                                                                                                                                                                                                                                                                      |
| ----------------------------------- | ---------------- | -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `scripts.<name>.command`            | string           | required | A shell command, run with `sh -c` in the thread's folder (the project or its worktree). `<name>` is lowercase letters, digits and `-`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `scripts.<name>.description`        | string           | `""`     | Shown in the command palette.                                                                                                                                                                                                                                                |
| `worktree.setup`                    | array of strings | `[]`     | Commands run in order in each new worktree, before the agent starts. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                   |
| `worktree.wait_for_setup`           | boolean          | `true`   | Hold the thread's first turn until setup finishes. Off, the agent starts while setup runs.                                                                                                                                                                                   |
| `worktree.teardown`                 | array of strings | `[]`     | Commands run in a worktree just before botd removes it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                |
| `threads.*`, `worktrees.*`, `git.*` | as above         | inherit  | Project-scoped keys from those tables.                                                                                                                                                                                                                                       |

<!-- end of generated table -->

Scripts and setup commands get `BOTD_PROJECT_ROOT` (the main checkout) and `BOTD_WORKTREE_PATH` (the folder they run in) in their environment.

```toml ~/code/shop/.botd.toml
[scripts.test]
command = "cargo test --workspace"
description = "Run the test suite"

[scripts.dev]
command = "cargo run -- serve"

[worktree]
setup = ["cp ../shop/.env .env", "cargo fetch"]

[threads]
run_in = "worktree"

[git]
branch_prefix = "shop"
commit_style = "conventional_commits"
```

## Environment variables

Any key in a table that is not a map can be set as `BOTD_<TABLE>_<KEY>`, in upper case. The first part after `BOTD_` is the table, and the rest is the key. Values are parsed as the key's type. Arrays are comma-separated, or a TOML array when the value starts with `[`. A value that starts with `[` and is not a TOML array is an error. For example:

```sh
BOTD_STORE_DURABILITY=full
BOTD_SERVER_LISTEN=0.0.0.0:7443,[::]:7443
BOTD_SERVER_LISTEN='["[::]:7443"]'
BOTD_TUI_REX=off
```

Keys under `[profiles.<profile>]`, `[providers.<provider>]`, `[hosts.<name>]` and `[keys.<context>]` cannot be set this way, because their names may contain underscores. A `BOTD_` variable that starts with a table name but names an unknown key is an error, like an unknown key in the file. botd sets `BOTD_PROJECT_ROOT` and `BOTD_WORKTREE_PATH` for the commands it runs. These name no table and are not configuration.

botd also reads the XDG base directory variables:

<!-- generated from the schema: xdg -->

| Variable          | Default          | What it moves                                                                                   |
| ----------------- | ---------------- | ----------------------------------------------------------------------------------------------- |
| `XDG_CONFIG_HOME` | `~/.config`      | `botd/` with `config.toml` and the preset folders.                                              |
| `XDG_DATA_HOME`   | `~/.local/share` | `botd/` with the database cluster and worktrees.                                                |
| `XDG_STATE_HOME`  | `~/.local/state` | `botd/` with logs and TUI layout.                                                               |
| `XDG_CACHE_HOME`  | `~/.cache`       | `botd/` with harness caches.                                                                    |
| `XDG_RUNTIME_DIR` | none             | `botd/` with the socket and the runtime record. Unset, these go to `$XDG_STATE_HOME/botd/run/`. |

<!-- end of generated table -->
