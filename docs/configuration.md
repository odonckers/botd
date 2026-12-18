---
title: Configuration
description: Where botd keeps its files, how its settings are layered and reloaded, and every key in its TOML config files, with types and defaults.
---

> **Draft specification.** This page describes software that is still being built. Names, defaults and behavior can change. The reference tables are generated from the schema in `crates/botd-config`, and a test fails when they differ from it.

All settings live in TOML files under the XDG config directory. No setting is stored in the database. The settings screen and `bot config set` edit the same files and keep your comments.

## Directory layout

botd uses the XDG base directories on Linux and macOS alike. When a variable is unset, the default in brackets applies.

<!-- generated from the schema: layout -->

| Path                                               | Contents                                                                                  | Safe to delete?                                                               |
| -------------------------------------------------- | ----------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/botd/config.toml` (`~/.config`)  | Settings. See [config.toml](#configtoml).                                                 | Yes. Every key has a default.                                                 |
| `$XDG_CONFIG_HOME/botd/.config.toml.lock`          | The lock `bot config set` and `unset` hold while they edit `config.toml`.                 | Yes, when no edit is running.                                                 |
| `$XDG_CONFIG_HOME/botd/bots/*.toml`                | One file per bot, and its soul as `<name>.soul.md`. See [Bot files](#bot-files).          | Yes. The bot stops existing.                                                  |
| `$XDG_CONFIG_HOME/botd/profiles/*.toml`            | One file per profile. See [Profile files](#profile-files).                                | Yes. The profile stops existing.                                              |
| `$XDG_CONFIG_HOME/botd/workflows/*.toml`           | One file per workflow.                                                                    | Yes. The workflow stops existing.                                             |
| `$XDG_DATA_HOME/botd/postgres/` (`~/.local/share`) | The managed PostgreSQL: every thread, turn, task and decision, as an event log.           | No. This is your history.                                                     |
| `$XDG_DATA_HOME/botd/postgres.password`            | The password botd logs in to the managed PostgreSQL with. A secret, readable by you only. | No. botd cannot log in to its database without it.                            |
| `$XDG_DATA_HOME/botd/botd.db`                      | botd's event log before 0.2, imported once into PostgreSQL and kept.                      | Yes, once botd has started and imported it. Until then it holds your history. |
| `$XDG_DATA_HOME/botd/server.lock`                  | The lock that keeps a second server from opening the database.                            | Not while the server runs.                                                    |
| `$XDG_DATA_HOME/botd/attachments/`                 | Files and images you attached, stored by content hash.                                    | No. Threads refer to them.                                                    |
| `$XDG_DATA_HOME/botd/worktrees/`                   | Git worktrees botd created for threads.                                                   | No. Remove worktrees from botd instead.                                       |
| `$XDG_DATA_HOME/botd/bots/<name>/`                 | Each bot's home directory, where it keeps its own notes.                                  | Only if you want the bot to lose its notes.                                   |
| `$XDG_DATA_HOME/botd/asks/<session>/`              | The folder of each `bot ask` session that runs outside a project.                         | Yes. The sessions stay in the history, but files an ask left there are gone.  |
| `$XDG_DATA_HOME/botd/server/`                      | The server's TLS certificate and private key.                                             | Every paired device must pair again.                                          |
| `$XDG_DATA_HOME/botd/client/credentials.toml`      | Device tokens and pinned certificates for the hosts this client paired with.              | You must pair with those hosts again.                                         |
| `$XDG_DATA_HOME/botd/client/memory-tokens.toml`    | Tokens for a memory server reached over TCP, one per bot.                                 | You must run `bot memory login` again.                                        |
| `$XDG_DATA_HOME/botd/memory/minds/<mind>/`         | botmemd's memories, one Markdown file each, and `forgotten/` in each mind.                | No. These are the memories.                                                   |
| `$XDG_STATE_HOME/botd/memory/` (`~/.local/state`)  | botmemd's log of primings, one line each.                                                 | Yes. Citations in later turns no longer match earlier primings.               |
| `$XDG_STATE_HOME/botd/log/`                        | Logs.                                                                                     | Yes.                                                                          |
| `$XDG_STATE_HOME/botd/processes.toml`              | The provider processes the server started, so a later start can stop any left behind.     | Not while the server runs.                                                    |
| `$XDG_STATE_HOME/botd/tui.toml`                    | Panel sizes.                                                                              | Yes. Panels go back to their default sizes.                                   |
| `$XDG_CACHE_HOME/botd/` (`~/.cache`)               | Provider probe results and model catalogs.                                                | Yes. They are rebuilt.                                                        |
| `$XDG_CACHE_HOME/botd/memory/`                     | botmemd's search index and citation counts.                                               | Yes. They are rebuilt from the files.                                         |
| `$XDG_RUNTIME_DIR/botd/server.sock`                | The local socket clients connect to. Falls back to `$XDG_STATE_HOME/botd/run/`.           | Not while the server runs.                                                    |
| `$XDG_RUNTIME_DIR/botd/server.json`                | The running server's process id, socket path and TCP address.                             | Not while the server runs.                                                    |
| `$XDG_RUNTIME_DIR/botd/memory.sock`                | botmemd's socket. Falls back to `$XDG_STATE_HOME/botd/run/`.                              | Not while botmemd runs.                                                       |

<!-- end of generated table -->

Secrets (the private key, token hashes, saved device tokens) are written readable only by you. botd writes nowhere else, except inside a project's git repository (worktrees and refs under `refs/botd/`) and wherever a provider CLI writes on its own. One exception: when you make `config.toml` a symbolic link, `bot config set` and `unset` write through to the file it points to. They create no directory outside the botd directories.

## Layering and reload

Each process reads these layers in order. A later layer overrides an earlier one key by key.

1. Built-in defaults.
2. `config.toml`.
3. The project's `.botd.toml`, for project-scoped keys only.
4. `BOTD_*` environment variables. See [Environment variables](#environment-variables).
5. Command-line flags, including `-c table.key=value`, which you can repeat.

**Each machine's file configures that machine.** A server reads its own `config.toml`. A client reads `[hosts]`, `[tui]`, `[keys]`, `[notifications]` and `[ask]` from its own file. When the client and the server run on the same machine, one file holds both. A client changes a remote server's settings only by asking that server to edit its own file.

**Unknown keys are errors.** A key the schema does not define, or a value of the wrong type, is reported with its file, line and the nearest valid key. A server does not start with an invalid file. A running server that sees an invalid edit keeps its last valid configuration and shows the error in connected clients. A project file that sets a key that is not project-scoped, or whose overrides break a rule between keys, is ignored as a whole, and the client shows why. So is a project file that is a symbolic link, is not a regular file, is larger than 1 MiB or is not UTF-8. botd reads no configuration file larger than 1 MiB, and `config.toml` must also be a regular file or a link to one.

**Reload.** The server and the TUI watch their files. A key marked **live** applies at once. A key marked **boot** applies at the next start. **Not yet available:** `bot config get` shows a changed boot key as pending until the restart. Provider keys that are live apply to the next session that starts. Sessions already running keep the old value. **Not yet available:** the server looks at `config.toml` every two seconds, but so far applies only `store.inline_limit` from it. A change to any other server key, a provider key included, applies at the next start.

### The `bot config` command

| Command                           | What it does                                                                                            |
| --------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `bot config path [kind]`       | Prints a directory: `config`, `data`, `state`, `cache` or `runtime`. With no kind, prints all five.     |
| `bot config get <key>`         | Prints the effective value and the layer it came from.                                                  |
| `bot config set <key> <value>` | Validates the value, then writes it to the file in place. An invalid value changes nothing.             |
| `bot config unset <key>`       | Removes the key from the file, so the default applies.                                                  |
| `bot config check [file]`      | Validates `config.toml`, or the given bot, profile or `.botd.toml` file, and prints every error.        |
| `bot config schema`            | Prints the schema as JSON Schema, for editor completion. `--format markdown` prints this page's tables. |

Keys are written as `table.key`, for example `threads.permission_mode` or `providers.work.binary`. A table value such as `providers.work.env_files` is set whole, as a TOML inline table: `bot config set providers.work.env_files '{ ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic-work" }'`. Do not put a secret in the arguments of `bot config set` or a `-c` flag: other processes on the machine can read them, and your shell may keep them in its history. Write the secret to a file only you can read and name the file in `env_files`, or edit `config.toml` in your editor. When `bot config set` writes a secret value, it makes `config.toml` readable only by you and says so. `get`, `set` and `unset` act on this machine's file. **Not yet available:** for server tables they act on the file of the host you name with `--host`, or the default host.

`set` and `unset` hold a lock on `.config.toml.lock` beside `config.toml` while they edit, so two edits at once both land. When another edit holds the lock, they print `waiting for another bot config edit to finish` and wait. When `config.toml` is a symlink, they write to the file it points to, and create that file if it does not exist yet and its directory does. They create no directory outside the botd directories. They refuse to change a file you cannot write, unless the edit changes nothing. A new `config.toml` is readable only by you.

`bot config` exits with status 2 for a usage error, such as an unknown key or an invalid value in an argument or a `-c` flag, and with status 3 when a configuration file or `BOTD_*` variable is invalid. `bot config check` on a workflow file exits with status 2, because workflow files have no schema yet.

## config.toml

Every table is optional. An empty file is valid.

### `[server]`

Read by the server.

<!-- generated from the schema: config.server -->

| Key                       | Type             | Default      | Applies | Project-scoped | Meaning                                                                                                                                               |
| ------------------------- | ---------------- | ------------ | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `listen`                  | array of strings | `[]`         | boot    | no             | TCP addresses to listen on with TLS, in addition to the local socket, such as `"0.0.0.0:7443"`. Empty means no TCP listener.                          |
| `name`                    | string           | `""`         | live    | no             | The name clients show for this server. Empty means the machine's host name.                                                                           |
| `default_device_role`     | string           | `"operator"` | live    | no             | The role a newly paired device gets: `operator` (can do everything) or `observer` (can read, cannot change anything). `bot pair --role` overrides it. |
| `keep_awake`              | boolean          | `true`       | live    | no             | Keep the machine from sleeping while any turn is running.                                                                                             |
| `provider_probe_interval` | duration         | `"5m"`       | live    | no             | How often the server checks each provider's install and sign-in state. From `10s` to `1d`.                                                            |
| `log_level`               | string           | `"info"`     | live    | no             | `error`, `warn`, `info`, `debug` or `trace`.                                                                                                          |
| `log_retention`           | duration         | `"14d"`      | live    | no             | Log files older than this are deleted. From `1h` to `3650d`.                                                                                          |

<!-- end of generated table -->

```toml
[server]
listen = ["100.64.0.12:7443"]   # a tailnet address
name = "home-mac"
default_device_role = "observer"
```

### `[store]`

Read by the server.

<!-- generated from the schema: config.store -->

| Key            | Type   | Default     | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                |
| -------------- | ------ | ----------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `database`     | string | `"managed"` | boot    | no             | `managed` runs botd's own PostgreSQL in `$XDG_DATA_HOME/botd/postgres/`, on a Unix socket only. A `postgres://user@host/database` URL uses your own server instead. It names the user, and holds no password: that comes from the `PGPASSWORD` environment variable, or from the password file `PGPASSFILE` names (`~/.pgpass` when unset). Only `sslmode`, `connect_timeout` and `application_name` may follow a `?`. |
| `postgres_bin` | string | `""`        | boot    | no             | The directory with `initdb`, `postgres` and `pg_ctl` for the managed database, which must be PostgreSQL 16 or newer. Empty means botd looks on `PATH`, where `pg_config --bindir` points, in `/usr/lib/postgresql/*/bin` and in Homebrew's `postgresql@*/bin`, and uses the first that has all three, the newest version first.                                                                                        |
| `durability`   | string | `"full"`    | boot    | no             | `full` flushes each commit to disk before it is acknowledged, so an accepted task survives a power cut: `synchronous_commit = on`. `normal` is `synchronous_commit = off`, which is faster and can lose the last moments of work on a power cut.                                                                                                                                                                       |
| `inline_limit` | size   | `"64KiB"`   | live    | no             | The largest step body the activity log keeps in its row. A larger body, such as a long tool output, is stored as an attachment file by content hash and the row links it. Bodies are redacted before this applies, so a secret is in neither place. From `0B` to `1GiB`.                                                                                                                                               |

<!-- end of generated table -->

```toml
[store]
durability = "normal"
```

With the default `database = "managed"`, the server runs `initdb` once to create the cluster in `$XDG_DATA_HOME/botd/postgres/`, then starts `postgres` as its own child process before the engine and stops it after the engine. The cluster listens on no network port. It has a Unix socket in the runtime directory, `$XDG_RUNTIME_DIR/botd/.s.PGSQL.5432`, in a folder and with permissions only you can use, and it needs PostgreSQL 16 or newer installed. If a server was killed and left its `postgres` running, the next start stops it and starts a fresh one. The cluster shuts down by itself when the server's process ends, however it ends.

The cluster has one role, `botd`, and logging in to the socket takes a password. `initdb` sets it from a random one that botd writes first to `$XDG_DATA_HOME/botd/postgres.password`, readable by you only and kept outside the cluster's directory. That keeps out a process that only finds the socket, such as a tool that tries it. It does not keep out an agent that runs with all your rights, which can read the file too. Keep the file with the cluster: without it botd cannot log in, and says so. A cluster belongs to the major version of PostgreSQL that made it. If the one botd finds is another version, botd stops and names both; set `postgres_bin` to the directory of the version that made it, or convert the cluster with `pg_upgrade`.

botd does not run as root, because `initdb` refuses to. Start it as a user, or set `database` to a URL.

If `$XDG_DATA_HOME/botd/botd.db` is there, botd imported its log into an empty database once, with every event, receipt and pending effect and the numbers they had, and rebuilt the read models from it. It does that only while the database holds no log. The file is opened to read and is never changed, and stays where it is.

With a URL, botd connects to your server and starts nothing. It creates its tables in the `public` schema of the database the URL names, so create that database first. It also creates the roles that limit what an agent reads from the [activity log](./log.md#what-an-agent-can-read), which belong to the whole server and carry the log's id in their names, so the user needs `CREATEROLE`. The URL has the form `postgres://user@host[:port]/database`, with the user always named, and botd refuses one that holds a password anywhere, whatever its shape. Write a `:`, `/`, `?`, `@` or `#` in the user name as `%3A`, `%2F`, `%3F`, `%40` or `%23`. Connections are not encrypted yet, so use a socket (`postgres://you@%2Fvar%2Frun%2Fpostgresql/botd`) or a network you trust.

The activity log's migration also takes away from `PUBLIC`, in the database the URL names and in no other, the right to call the functions that take an advisory lock: `pg_advisory_lock`, `pg_advisory_xact_lock`, their `_shared` forms and their `pg_try_` forms. The right is kept by a superuser and by the functions' owner, so botd and your own tools that run as one are not affected. An agent's question runs as a role of its own, and any role may take any advisory lock by default, so without this an agent could hold a lock for as long as its statement runs. botd's writers take none and are not held up by one: they lock a table no agent can lock. The revoke only closes a door botd does not use. If the user in the URL may not revoke (it is neither a superuser nor the owner of the functions), PostgreSQL refuses, botd skips it and goes on, and nothing else changes. If another program in that database needs advisory locks as an ordinary role, give the right back with `GRANT EXECUTE ON FUNCTION pg_advisory_lock(bigint) TO PUBLIC`, and the same for each of the others.

`durability = "full"` is `synchronous_commit = on` and `"normal"` is `synchronous_commit = off`.

The same database holds the activity log. botd records each prompt it sends, reply it receives, tool call, wait for the model, decision, memory call and refused command as a row of the `steps` table, with the time it happened, and joins them with the domain events in the `activity` view. A step that takes time has a `start` row and an `end` row, which the `spans` view pairs. Recording never makes a turn wait: steps go to a queue that one writer empties in batches, and when the database stays away so long that the queue fills (4096 steps or 64 MiB), the oldest queued steps are dropped and a `log.dropped` step says how many. A step is redacted before it is queued: the database password, the values of config keys marked secret, the values the credential keys lead to (the variables `inherit_env` passes through and what each file in `env_files` holds), and the same values in what a provider prints or a tool reads, never reach the log. Events are redacted too, before they are written.

A step body larger than `inline_limit` is stored as a file in `$XDG_DATA_HOME/botd/attachments/`, named by its content hash, and the row links it. The limit applies to bodies written after it changes. A body whose file cannot be written is lost: its row keeps the summary and a body that says so, and the command it belongs to is not failed.

Read the log with `bot log`, described in the [activity log](./log.md).

> **Not yet available.** `bot backup` comes later in milestone 3.

### `[threads]`

Read by the server. Applies to new threads, including worker threads, unless a profile or bot file sets its own value.

<!-- generated from the schema: config.threads -->

| Key                     | Type             | Default       | Applies | Project-scoped | Meaning                                                                                                                                                                                                                 |
| ----------------------- | ---------------- | ------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `default_model`         | string           | `""`          | live    | yes            | `instance/model`, such as `claude/opus`. Empty means the first enabled provider instance and its own default model.                                                                                                     |
| `default_model_options` | table            | `{}`          | live    | yes            | Model options by id, such as `effort = "high"`. Each provider lists its options in the model picker and in `bot providers`. An option the model lacks is ignored.                                                       |
| `permission_mode`       | string           | `"auto"`      | live    | no             | `approval_required`, `auto_accept_edits`, `auto` or `full_access`. A mode the provider lacks is shown as unavailable and never emulated.                                                                                |
| `ask_before`            | array of strings | `[]`          | live    | no             | Steps that wait for your approval in every thread of every bot, on top of the bot's own `ask_before`: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `create_bot`, `run_script`, `send`, `configure`. |
| `run_in`                | string           | `"project"`   | live    | yes            | Where a new thread runs: `project` (the project folder) or `worktree` (a new git worktree and branch).                                                                                                                  |
| `follow_up`             | string           | `"steer"`     | live    | yes            | A message sent while a turn runs: `steer` sends it into the running turn, `queue` holds it for the next turn. When the provider declines a steer, the message is queued.                                                |
| `idle_compaction`       | string           | `"on_return"` | live    | no             | When to compact a long idle thread: `on_return` (when you send the next message), `before_cache_expires`, or `off`.                                                                                                     |

<!-- end of generated table -->

Permission modes, from most to least careful:

| Mode                | The agent asks before                        |
| ------------------- | -------------------------------------------- |
| `approval_required` | Editing files and running commands.          |
| `auto_accept_edits` | Running commands. File edits go ahead.       |
| `auto`              | Only what the provider's own reviewer flags. |
| `full_access`       | Nothing.                                     |

Every turn's file changes are checkpointed, so you can revert edits in any mode.

```toml
[threads]
default_model = "claude/opus"
default_model_options = { effort = "high" }
permission_mode = "auto"
run_in = "worktree"
```

`ask_before` lists steps that wait for your approval in every thread of a bot, on top of the bot's own `[access] ask_before`. [Access](#access) says which steps there are and how a gated step waits. A plain session has no agent tools yet, so nothing in it can be gated until the steps that reach outside it exist.

### `[worktrees]`

Read by the server. Worktrees are created under `$XDG_DATA_HOME/botd/worktrees/`.

<!-- generated from the schema: config.worktrees -->

| Key                       | Type     | Default       | Applies | Project-scoped | Meaning                                                                                                                                                                    |
| ------------------------- | -------- | ------------- | ------- | -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `start_from_origin`       | boolean  | `true`        | live    | yes            | Branch a new worktree from the remote's copy of the base branch instead of the local one.                                                                                  |
| `submodules`              | string   | `"recursive"` | live    | yes            | Submodules to check out in a new worktree: `recursive`, `top_level` or `none`.                                                                                             |
| `remove_on_thread_delete` | boolean  | `false`       | live    | yes            | Remove a thread's worktree and branch when you delete the thread.                                                                                                          |
| `remove_after`            | duration | `""`          | live    | yes            | Remove a worktree this long after its thread was last active. Empty means never. A worktree with uncommitted changes is never removed automatically. From `1h` to `3650d`. |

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

| Key                   | Type     | Default              | Applies | Project-scoped | Meaning                                                                                                                           |
| --------------------- | -------- | -------------------- | ------- | -------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| `fetch_interval`      | duration | `"5m"`               | live    | no             | How often to fetch each open project's remote in the background. Empty turns background fetch off. From `30s` to `7d`.            |
| `branch_naming`       | string   | `"static"`           | live    | yes            | How worktree branches are named: `static` (prefix and a short id) or `generated` (a model names it from the first message).       |
| `branch_prefix`       | string   | `"botd"`             | live    | yes            | Prefix for new branches, followed by `/`.                                                                                         |
| `branch_instructions` | string   | `""`                 | live    | yes            | Extra instructions for `generated` branch names.                                                                                  |
| `writer_model`        | string   | `""`                 | live    | yes            | `instance/model` used to write commit messages, pull request text and generated branch names. Empty means the thread's own model. |
| `commit_style`        | string   | `"repo_conventions"` | live    | yes            | `repo_conventions` (follow the repository's history), `conventional_commits`, or `custom`.                                        |
| `commit_instructions` | string   | `""`                 | live    | yes            | Instructions for commit and pull request text. Required when `commit_style` is `custom`.                                          |
| `follow_pr_template`  | boolean  | `true`               | live    | yes            | Fill in the repository's pull request template when it has one.                                                                   |

<!-- end of generated table -->

```toml
[git]
branch_naming = "generated"
branch_prefix = "od"
commit_style = "conventional_commits"
writer_model = "claude/haiku"
```

### `[providers.<instance>]`

Read by the server. Each table is one provider instance: one account on one provider CLI. Two instances of the same driver share no session, credential, model catalog or environment, so you can keep a work account and a personal account apart.

Two instances exist without any configuration: `claude` (driver `claude`) and `codex` (driver `codex`). A table with either name changes it. An instance with no table runs only when its CLI is on `PATH`, so with Claude Code installed, `bot new` works with no config file and runs on Claude Code's own default model. Any other name needs a `driver`. Claude Code and Codex are the only drivers so far. Other providers are not available yet.

<!-- generated from the schema: config.providers -->

| Key             | Type                    | Default                 | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| --------------- | ----------------------- | ----------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `driver`        | string                  | the instance name       | boot    | no             | `claude` or `codex`. Required for any instance not named `claude` or `codex`.                                                                                                                                                                                                                                                                                                                                                                              |
| `enabled`       | boolean                 | `true`                  | live    | no             | Turn the instance off without deleting its table. Threads on a disabled instance stay readable.                                                                                                                                                                                                                                                                                                                                                            |
| `display_name`  | string                  | `""`                    | live    | no             | Label in the model picker. Empty means the instance name.                                                                                                                                                                                                                                                                                                                                                                                                  |
| `binary`        | string                  | `"claude"` or `"codex"` | live    | no             | The executable, as a path or a name looked up on `PATH`.                                                                                                                                                                                                                                                                                                                                                                                                   |
| `home`          | string                  | `""`                    | live    | no             | The CLI's own config directory, passed as `CLAUDE_CONFIG_DIR` or `CODEX_HOME`: an absolute path or one under `~/`. Empty means the CLI's default. Set it to give an instance its own sign-in.                                                                                                                                                                                                                                                              |
| `args`          | array of strings        | `[]`                    | live    | no             | Extra arguments for the CLI, one array item per argument. The Claude Code driver does not pass them yet.                                                                                                                                                                                                                                                                                                                                                   |
| `env`           | table of secret strings | `{}`                    | live    | no             | Environment variables to set. Its values are secret: botd shows the names and redacts every value, in `bot config` output, in logs and on the wire.                                                                                                                                                                                                                                                                                                        |
| `inherit_env`   | array of strings        | `[]`                    | live    | no             | Names of variables to pass through from the server's own environment. Nothing else is passed except the basics (`PATH`, `HOME`, `USER`, `SHELL`, `LANG`, `TERM`, `TMPDIR`) and the proxy and certificate variables (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, in either case, `SSL_CERT_FILE` and `NODE_EXTRA_CA_CERTS`). Names a credential: holds a file path or a variable name, never the credential itself.                                            |
| `env_files`     | table of strings        | `{}`                    | live    | no             | Variables whose value is read from a file, such as an API key. Never a Claude plan's token: a plan signs in through `claude` itself, and `CLAUDE_CODE_OAUTH_TOKEN` and the CLI's other plan-token variables are refused here, in `env` and in `inherit_env`. The file must be yours, and no other user may read or write it: the instance is not started otherwise. Names a credential: holds a file path or a variable name, never the credential itself. |
| `hidden_models` | array of strings        | `[]`                    | live    | no             | Model ids to leave out of the model picker.                                                                                                                                                                                                                                                                                                                                                                                                                |
| `idle_timeout`  | duration                | `"5m"`                  | live    | no             | Close a session's process after this long with no turn running. The thread resumes in a new process on the next message. From `10s` to `7d`.                                                                                                                                                                                                                                                                                                               |

<!-- end of generated table -->

```toml
[providers.claude]
binary = "/opt/homebrew/bin/claude"

[providers.claude-work]
driver = "claude"
display_name = "Claude (work)"
home = "~/.config/claude-work"
env_files = { ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic-work" }

[providers.codex]
args = ["-c", "model_reasoning_summary=detailed"]
inherit_env = ["HTTPS_PROXY"]
hidden_models = ["gpt-4.1"]
```

### `[hosts.<name>]`

Read by the client. Each table is a server this client can reach, with the routes to try in order. The pinned certificate and device token for a host are kept in `$XDG_DATA_HOME/botd/client/credentials.toml`, not here. `bot host add` writes these tables for you.

A host named `local` always exists. It reaches the server on this machine through the local socket. `bot` and `bot run` use the host marked `default`, or `local` when none is.

<!-- generated from the schema: config.hosts -->

| Key         | Type            | Default                                            | Applies | Project-scoped | Meaning                                                                                                                    |
| ----------- | --------------- | -------------------------------------------------- | ------- | -------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `routes`    | array of tables | `[{ kind = "socket" }]` for `local`, else required | boot    | no             | Routes to try in order. The first that connects is used. See the route keys below.                                         |
| `default`   | boolean         | `false`                                            | boot    | no             | Connect to this host when none is named. At most one host may set it.                                                      |
| `autostart` | boolean         | `true`                                             | boot    | no             | When a `socket` route finds no server running, start one in the background and wait for it. Has no effect on other routes. |

<!-- end of generated table -->

Route keys:

<!-- generated from the schema: config.hosts.routes -->

| Key       | Type             | Used by  | Meaning                                                                                                                                   |
| --------- | ---------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `kind`    | string           | all      | `socket`, `bridge` or `tcp`.                                                                                                              |
| `path`    | string           | `socket` | Socket path. Empty means this machine's default socket.                                                                                   |
| `command` | array of strings | `bridge` | A command whose standard input and output become the connection. `bot host add --ssh <host>` writes `["ssh", "<host>", "bot", "bridge"]`. |
| `address` | string           | `tcp`    | `host:port` of a server's TCP listener. Needs pairing first.                                                                              |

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

| Key                      | Type    | Default      | Applies | Project-scoped | Meaning                                                                                                                                                    |
| ------------------------ | ------- | ------------ | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rex`                    | string  | `"auto"`     | boot    | no             | Rex integration: `auto` detects Rex from its environment variables and a status query. `off` never uses it.                                                |
| `mouse`                  | boolean | `true`       | live    | no             | Capture mouse clicks and scrolling. Turn it off to let the terminal select text.                                                                           |
| `border`                 | string  | `"rounded"`  | live    | no             | The lines drawn around the conversation, the composer and the task pane: `rounded`, `plain`, `thick`, `double`, or `none` for no lines at all.             |
| `panes`                  | string  | `"boxed"`    | live    | no             | How the panes sit together: `boxed` draws a box around each pane, `relaxed` adds a space around each box, and `compact` draws only one line between panes. |
| `layout`                 | string  | `"auto"`     | live    | no             | `wide` (panels side by side), `narrow` (one panel at a time with a tab bar), or `auto`.                                                                    |
| `narrow_below`           | integer | `100`        | live    | no             | With `layout = "auto"`, use the narrow layout when the terminal is narrower than this many columns.                                                        |
| `tool_calls`             | string  | `"show_all"` | live    | no             | Tool calls in the transcript: `show_all`, `hide_successful` or `hide_all`.                                                                                 |
| `diff_layout`            | string  | `"unified"`  | live    | no             | `unified` or `split` (old and new side by side, in the wide layout only).                                                                                  |
| `diff_ignore_whitespace` | boolean | `false`      | live    | no             | Hide changes that only touch whitespace.                                                                                                                   |
| `word_wrap`              | boolean | `true`       | live    | no             | Wrap long lines in the transcript. Off, long lines scroll sideways.                                                                                        |
| `time_format`            | string  | `"24h"`      | live    | no             | `24h` or `12h`.                                                                                                                                            |
| `thread_sort`            | string  | `"updated"`  | live    | no             | Order threads within a project by `updated` or `created`.                                                                                                  |
| `confirm_destructive`    | boolean | `true`       | live    | no             | Ask before deleting a thread, reverting a checkpoint or cancelling a task.                                                                                 |

<!-- end of generated table -->

```toml
[tui]
mouse = false
narrow_below = 80
tool_calls = "hide_successful"
```

### `[keys]`

Read by the client. Bindings are grouped by context: `[keys.global]` applies everywhere, and each panel or overlay has its own context. The key reference that lists every action, its contexts and its default keys is generated from the client and returns with it.

<!-- generated from the schema: config.keys -->

| Key                       | Type                       | Default                   | Applies | Project-scoped | Meaning                                                                      |
| ------------------------- | -------------------------- | ------------------------- | ------- | -------------- | ---------------------------------------------------------------------------- |
| `keys.<context>.<action>` | string or array of strings | the action's default keys | live    | no             | The keys bound to an action in a context. An empty array unbinds the action. |

<!-- end of generated table -->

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

### `[notifications]`

Read by the client. The TUI notifies you about events from every thread and bot on the hosts it is connected to, while it runs.

<!-- generated from the schema: config.notifications -->

| Key                 | Type             | Default                                        | Applies | Project-scoped | Meaning                                                                                                                    |
| ------------------- | ---------------- | ---------------------------------------------- | ------- | -------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `events`            | array of strings | `["decision", "task_finished", "task_failed"]` | live    | no             | What to notify about: `decision` (something waits on you), `task_finished`, `task_failed`, `turn_finished`, `turn_failed`. |
| `bell`              | boolean          | `true`                                         | live    | no             | Ring the terminal bell.                                                                                                    |
| `desktop`           | boolean          | `false`                                        | live    | no             | Show an operating system notification, through `osascript` on macOS or `notify-send` on Linux.                             |
| `skip_when_visible` | boolean          | `true`                                         | live    | no             | Do not notify about the thread that is on screen.                                                                          |

<!-- end of generated table -->

Under Rex, the pane's status already shows what waits on you, on every device that views it, whatever these keys say.

```toml
[notifications]
events = ["decision", "task_failed"]
desktop = true
```

### `[notify]`

> **Not yet available.** The server does not route notifications yet. Until it does, the TUI notifies with the keys above.

Read by the server. When something waits on you, the server tells the front ends you are using now. A front end reports whether it is in use, in a background tab or idle; the TUI learns this from terminal focus events and your input, and from Rex's tab. When no front end is in use, the server tries these notifiers in order until one succeeds. `[notifications]` still decides how a front end in use shows what it is sent.

| Key          | Type             | Default                                        | Meaning                                                                                                                                                  |
| ------------ | ---------------- | ---------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events`     | array of strings | `["decision", "task_finished", "task_failed"]` | What to notify about, as in `[notifications]`.                                                                                                           |
| `idle_after` | duration         | `"5m"`                                         | How long a focused front end may go without input before it counts as idle.                                                                             |
| `notifiers`  | array of tables  | `[{ kind = "system" }]`                        | Each has `kind` and an optional `events`. `system` uses the operating system's notifications. `command` runs `command` with the notification as JSON on standard input. `webhook` posts the JSON to `url`, signed with `secret` (a file path or environment variable name). |

A notification carries the question, its choices and the decision's id, never a token, so a notifier can show an ask but cannot answer it. Nothing leaves the machine unless you add a `command` or `webhook` notifier. Any front end can also register as a notifier over the wire protocol.

```text
[notify]
notifiers = [
  { kind = "system" },
  { kind = "command", events = ["decision"], command = ["~/.config/botd/scripts/ntfy-push"] },
]
```

### `[schedule]`

Read by the server. Scheduled tasks themselves are created from the TUI, the command line or a bot, and are stored with your threads.

<!-- generated from the schema: config.schedule -->

| Key        | Type    | Default      | Applies | Project-scoped | Meaning                                                                                                       |
| ---------- | ------- | ------------ | ------- | -------------- | ------------------------------------------------------------------------------------------------------------- |
| `enabled`  | boolean | `true`       | live    | no             | Off, no scheduled task fires. Tasks are kept.                                                                 |
| `missed`   | string  | `"run_once"` | live    | no             | A fire time missed while the server was down: `run_once` runs it once after start, `skip` waits for the next. |
| `timezone` | string  | `""`         | live    | no             | IANA time zone for daily times, such as `Europe/Amsterdam`. Empty means the server machine's time zone.       |

<!-- end of generated table -->

```toml
[schedule]
missed = "skip"
timezone = "America/New_York"
```

### `[bots]`

Read by the server. Each bot is its own file. See [Bot files](#bot-files).

<!-- generated from the schema: config.bots -->

| Key        | Type    | Default   | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                   |
| ---------- | ------- | --------- | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `default`  | string  | `"chief"` | live    | no             | The bot that plain `bot`, `bot run` and `bot capture` use when none is named. `chief` is the bot botd writes on first start. Empty means each command must name one. The name is checked against `bots/` when it is used, not when the file loads.                        |
| `max_hops` | integer | `6`       | live    | no             | How many steps from one bot to another one action may cause: a message, a handed-off task or an escalation counts one, and what the bot that receives it does in turn counts the next. A step past the limit is refused and raised to you. `0` lets no bot reach another. |

<!-- end of generated table -->

```toml
[bots]
default = "writer"
```

`max_hops` is the most bot-to-bot steps that may follow one action of yours: a message, a hand-off or an escalation from one bot to another is a step, and so is each one a bot sends after reading one. A step past the limit is refused, and an item in your [decision queue](./tasks.md#decisions) says so. `0` lets no bot reach another. See [Access](#access).

### `[ask]`

Read by the client. How `bot ask` starts a session. An ask is a plain session like any other: it is kept, listed by `bot sessions` and resumed with `bot ask -r` or `bot attach --session`. It goes to no bot, so it gets no priming and files no task. See [Quick questions](./ask.md).

<!-- generated from the schema: config.ask -->

| Key             | Type             | Default                                                          | Applies | Project-scoped | Meaning                                                                                                                                                     |
| --------------- | ---------------- | ---------------------------------------------------------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `mode`          | string           | `"once"`                                                         | live    | no             | After the first reply: `once` prints it and exits, `continue` waits in the terminal for another question, `tui` opens the session in the TUI.               |
| `run_in`        | string           | `"scratch"`                                                      | live    | no             | Where an ask runs: `scratch` (a folder of its own under botd's data directory) or `here` (the project around the current directory, as `bot new` finds it). |
| `profile`       | string           | `""`                                                             | live    | no             | A profile whose model, options, instructions, permission mode and tools an ask uses instead of the keys below. Empty means the keys below.                  |
| `model`         | string           | `threads.default_model`                                          | live    | no             | `instance/model`.                                                                                                                                           |
| `model_options` | table            | `threads.default_model_options`                                  | live    | no             | Model options by id.                                                                                                                                        |
| `tools`         | array of strings | `["web"]`                                                        | live    | no             | The kinds of tool an ask may use, as in a profile. `bot ask --here` adds `read`.                                                                            |
| `instructions`  | string           | `"Answer briefly, in plain text that reads well in a terminal."` | live    | no             | Given to the agent ahead of the first question.                                                                                                             |

<!-- end of generated table -->

```toml
[ask]
mode = "continue"
model = "claude/haiku"
tools = ["web", "read"]
```

### `[memory]`

Read by the server at start. Which memory server bots use. See [Memory](./memory/index.md).

<!-- generated from the schema: config.memory -->

| Key      | Type   | Default     | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                   |
| -------- | ------ | ----------- | ------- | -------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `server` | string | `"botmemd"` | boot    | no             | Where the memory server is: `botmemd` (its socket in this machine's runtime directory), the path of a Unix socket, or an `http://` or `https://` URL. `off` turns memory off. Over TCP the address must be HTTPS unless it is loopback. Tokens for a server over TCP are not config: `bot memory login <bot>` stores them in `client/memory-tokens.toml`. |

<!-- end of generated table -->

```toml
[memory]
server = "http://127.0.0.1:4673"
```

### `[botmemd]`

Read by botmemd at start. How it fills a priming. The formula these keys feed is on the [botmemd](./memory/botmemd.md#how-a-priming-is-filled) page.

<!-- generated from the schema: config.botmemd -->

| Key                  | Type     | Default | Applies | Project-scoped | Meaning                                                                                           |
| -------------------- | -------- | ------- | ------- | -------------- | ------------------------------------------------------------------------------------------------- |
| `citation_weight`    | integer  | `50`    | boot    | no             | Percent of weight each fresh citation adds to a match in the cued layer. `0` ranks by text alone. |
| `citation_half_life` | duration | `"30d"` | boot    | no             | How long until a citation counts half. From `1d` to `3650d`.                                      |
| `recent_window`      | duration | `"14d"` | boot    | no             | How far back the recent layer reaches for the bot's episodes. From `1h` to `3650d`.               |
| `due_window`         | duration | `"7d"`  | boot    | no             | How soon an intent must fall due to stand in the recent layer. From `1h` to `3650d`.              |
| `search_chars`       | integer  | `1000`  | boot    | no             | How many characters of the event the cued layer searches with.                                    |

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

A bot can have skills: Agent Skills folders in `$XDG_CONFIG_HOME/botd/skills/`, named by a `skills` key, which the bot loads when a job calls for them. Bots, teams and skills can also come from a marketplace. See [Skills](./skills.md) and [Marketplace](./marketplace.md). Neither is built yet.

An `[access]` table in the file says whom the bot may reach and what it may do. See [Access](#access).

<!-- generated from the schema: bot -->

| Key               | Type   | Default                         | Meaning                                                                                                                                                                                      |
| ----------------- | ------ | ------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `id`              | string | derived from the name           | The bot's stable id, which keeps its standing thread and its history when the file is renamed. Without it the id comes from the file name. No two files may have one id.                     |
| `description`     | string | `""`                            | Shown beside the bot in the TUI and in `bot run --help`.                                                                                                                                     |
| `instructions`    | string | required                        | Standing instructions, given to the agent ahead of everything else in its thread.                                                                                                            |
| `model`           | string | `threads.default_model`         | `instance/model`.                                                                                                                                                                            |
| `model_options`   | table  | `threads.default_model_options` | Model options by id.                                                                                                                                                                         |
| `permission_mode` | string | `threads.permission_mode`       | The bot's own permission mode. Worker threads it starts take theirs from their profile or `[threads]`.                                                                                       |
| `soul`            | string | `bots/<name>.soul.md`           | The bot's soul file, relative to `$XDG_CONFIG_HOME/botd/`, and under it: no absolute path and no `..`. Empty means no soul. A file named here that does not exist is an error that names it. |

<!-- end of generated table -->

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
create_bots = "ask"
```

The file names no model, so chief runs on `threads.default_model`: by default the first enabled provider, Claude Code or Codex. Its `[access]` lets it message and hand tasks to every bot, read the bots below it, and write new bots, which you see whole in the decision queue first. It has no `configure` or `sessions` yet, because those keys act only when the commands they govern arrive. They will let chief change any setting through `bot` and manage sessions, but never its own access or another bot's without you. See [Set up botd](./setup.md).

### Access

The `[access]` table of a bot file says what the bot may do beyond its own tasks. With no table, a bot reaches no other bot, starts worker threads for its own tasks, and opens no session. Nothing here limits you: you can message any bot.

<!-- generated from the schema: bot.access -->

| Key           | Type             | Default       | Meaning                                                                                                                                                                                    |
| ------------- | ---------------- | ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `reports_to`  | string           | `""`          | The bot this one reports to. Empty means it reports to you. A loop, or a name with no bot file, makes the file unusable and names the bots involved.                                       |
| `talk_to`     | array of strings | `[]`          | Bots it may message on its own: names, and the groups `manager`, `reports`, `team`, `peers` and `all`. A bot may always answer a message it received.                                      |
| `delegate_to` | array of strings | `["reports"]` | Bots it may hand tasks to, named as in `talk_to`. The outcome comes back to it, and its own task waits for it.                                                                             |
| `escalate`    | boolean          | `true`        | Whether it may take a question or blocker to the bot it reports to. A bot that reports to you escalates as a decision in your queue.                                                       |
| `oversee`     | string           | `"none"`      | Whose steps in `bot log` it may read: `none`, `reports` or `team`.                                                                                                                         |
| `sessions`    | string           | `"none"`      | `none`, `start` (open plain sessions on your projects) or `manage` (also read, message and stop sessions it did not open).                                                                 |
| `create_bots` | string           | `"no"`        | `no`, `ask` (you see the whole file in the decision queue before it is written) or `yes`. A new bot reports to its maker or below and never has more access than its maker.                |
| `configure`   | array of strings | `[]`          | What it may change through `bot`: bot names and groups, `self`, and `routines`, `scripts` and `settings`. A change to any `[access]` table or `ask_before` list always waits for your yes. |
| `soul`        | string           | `"ask"`       | What happens when the bot changes its own soul: `ask` (the diff waits for your yes), `tell` (written at once, and you get the diff) or `locked` (only you can change it).                  |
| `skills`      | string           | `"ask"`       | What happens when the bot writes or changes a skill: `ask` (the folder waits for your yes), `tell` (a skill with no scripts is written at once, and you get the diff) or `locked`.         |
| `ask_before`  | array of strings | `[]`          | Steps that wait for your approval: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `create_bot`, `run_script`, `send`, `configure`.                                       |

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

**Checked when the request arrives.** An agent's request to message, hand off to, escalate to or create a bot is checked against the files as they are at that moment, so an edit applies to the bot's next request. A refusal changes nothing, says which key would allow the request, and is a step in [`bot log`](./log.md). An agent cannot change any of these keys: a bot never gives itself or another bot more access.

**The tree.** `reports_to` names the bot above this one. A file whose `reports_to` names a bot with no file, or that is part of a loop, is not used, and the server log names the bots involved. Such a bot keeps the access its last valid file gave it.

**Which keys act today.** `reports_to`, `talk_to`, `delegate_to`, `escalate`, `oversee`, `create_bots` and `ask_before` act, through the tools on the [agent tool endpoint](./protocol/agent-tools.md) and `bot log`. `sessions`, `configure`, `soul` and `skills` are read and checked, and act when the commands they govern arrive: opening sessions, `bot config` and the other `bot` commands an agent runs, and writing a soul or a skill.

**Approvals.** `ask_before` lists the steps that wait for your yes:

| Step | What waits |
| --- | --- |
| `message_bot` | A message to another bot. |
| `hand_off_task` | Handing a task to another bot. |
| `start_worker` | Starting a worker thread. |
| `create_bot` | Writing a new bot file. |
| `start_session`, `run_script`, `send`, `configure` | Accepted, and they act when the step exists. |

A gated step is an approval in the [decision queue](./tasks.md#decisions), showing everything the step would do. The agent that asked is told so and goes on with other work. When you approve, botd does the step, checking access again, and tells the agent what came of it. When you deny, the agent is told that, with your words. A step in `[threads] ask_before` or in the bot's file is gated, and one list cannot lift what the other asks for. A profile's `ask_before` is read and checked, and is used once a thread can start from a profile with agent tools. `create_bots = "ask"` gates `create_bot` too.

**New bots never outrank their maker.** A bot file written by `create_bot` reports to its maker or to a bot below it. Its `talk_to` and `delegate_to` reach no bot its maker may not reach in the same way. `create_bot` takes bot names for those two lists, and no group, because a group would mean other bots for the new bot than for its maker. Its `escalate`, `oversee`, `sessions` and `create_bots` are no more than its maker's, its `ask_before` holds every step its maker's does, its permission mode is no higher than its maker's, and it has no `configure`, so it takes the defaults for `soul` and `skills`.

## Profile files

`$XDG_CONFIG_HOME/botd/profiles/<name>.toml`. A profile is a preset for a worker thread, which you start yourself, fan out to several profiles at once, or let a bot start. The file name without `.toml` is the profile's name. Changes apply to threads started afterwards.

<!-- generated from the schema: profile -->

| Key               | Type             | Default                            | Meaning                                                                                                                                                                                                                                                                                                      |
| ----------------- | ---------------- | ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `description`     | string           | `""`                               | Shown in the profile picker and to bots choosing a profile.                                                                                                                                                                                                                                                  |
| `instructions`    | string           | required                           | Given to the agent ahead of the prompt.                                                                                                                                                                                                                                                                      |
| `model`           | string           | `threads.default_model`            | `instance/model`.                                                                                                                                                                                                                                                                                            |
| `model_options`   | table            | `threads.default_model_options`    | Model options by id.                                                                                                                                                                                                                                                                                         |
| `permission_mode` | string           | `threads.permission_mode`          | As in `[threads]`.                                                                                                                                                                                                                                                                                           |
| `plan`            | boolean          | `false`                            | Start in plan mode, where the agent proposes a plan before it edits. Needs a provider with plan mode.                                                                                                                                                                                                        |
| `run_in`          | string           | `threads.run_in`                   | `project` or `worktree`.                                                                                                                                                                                                                                                                                     |
| `tools`           | array of strings | `["read", "edit", "shell", "web"]` | The kinds of tool the agent may use: `web` (search and fetch pages), `read` (read files), `edit` (change files) and `shell` (run commands). botd never emulates a limit: a thread whose provider cannot hold the agent to this list does not start.                                                          |
| `ask_before`      | array of strings | `[]`                               | Steps that wait for your approval in the threads this profile starts, on top of `threads.ask_before`: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `create_bot`, `run_script`, `send`, `configure`. Read and checked now, and used once a thread with agent tools starts from a profile. |

<!-- end of generated table -->

```toml ~/.config/botd/profiles/reviewer.toml
description = "Reads the working tree changes and reports bugs, without editing."
model = "codex/gpt-5-codex"
permission_mode = "approval_required"
plan = true
instructions = "You are a code reviewer. Report bugs and missing tests, most serious first. Do not edit files."
```

## Workflow files

`$XDG_CONFIG_HOME/botd/workflows/<name>.toml`. A workflow is a declarative file of steps. Its format is not specified yet.

## Project file: .botd.toml

A project may carry `.botd.toml` at its repository root. It holds scripts, worktree setup, and project-scoped overrides of `[threads]`, `[worktrees]` and `[git]`. Only keys marked project-scoped in the tables above are allowed. Anything else makes botd ignore the whole file and say why.

A project file arrives with a clone or a pull, so botd never runs its commands unseen. A script or setup command runs only after you approved that exact command text for that project on that server. When the command text changes, botd asks again.

<!-- generated from the schema: project -->

| Key                                 | Type             | Default  | Meaning                                                                                                                                |
| ----------------------------------- | ---------------- | -------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| `scripts.<name>.command`            | string           | required | A shell command, run with `sh -c` in the thread's folder (the project or its worktree). `<name>` is lowercase letters, digits and `-`. |
| `scripts.<name>.description`        | string           | `""`     | Shown in the command palette.                                                                                                          |
| `worktree.setup`                    | array of strings | `[]`     | Commands run in order in each new worktree, before the agent starts.                                                                   |
| `worktree.wait_for_setup`           | boolean          | `true`   | Hold the thread's first turn until setup finishes. Off, the agent starts while setup runs.                                             |
| `worktree.teardown`                 | array of strings | `[]`     | Commands run in a worktree just before botd removes it.                                                                                |
| `threads.*`, `worktrees.*`, `git.*` | as above         | inherit  | Project-scoped keys from those tables.                                                                                                 |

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

Keys under `[providers.<instance>]`, `[hosts.<name>]` and `[keys.<context>]` cannot be set this way, because their names may contain underscores. A `BOTD_` variable that starts with a table name but names an unknown key is an error, like an unknown key in the file. botd sets `BOTD_PROJECT_ROOT` and `BOTD_WORKTREE_PATH` for the commands it runs. These name no table and are not configuration.

botd also reads the XDG base directory variables:

<!-- generated from the schema: xdg -->

| Variable          | Default          | What it moves                                                                                   |
| ----------------- | ---------------- | ----------------------------------------------------------------------------------------------- |
| `XDG_CONFIG_HOME` | `~/.config`      | `botd/` with `config.toml` and the preset folders.                                              |
| `XDG_DATA_HOME`   | `~/.local/share` | `botd/` with the database cluster and worktrees.                                                |
| `XDG_STATE_HOME`  | `~/.local/state` | `botd/` with logs and TUI layout.                                                               |
| `XDG_CACHE_HOME`  | `~/.cache`       | `botd/` with provider caches.                                                                   |
| `XDG_RUNTIME_DIR` | none             | `botd/` with the socket and the runtime record. Unset, these go to `$XDG_STATE_HOME/botd/run/`. |

<!-- end of generated table -->

## Decisions for the owner

Each line is a choice this draft made, with the alternative.

- `threads.permission_mode` defaults to `auto`, the provider's own automatic mode, which the owner chose. The alternatives are `auto_accept_edits`, `approval_required` and `full_access`.
- `threads.permission_mode` is not project-scoped, so a cloned repository cannot raise its own agents' access. The alternative is to let a project file only lower it.
- `client.autostart` from the network spec is `[hosts.<name>].autostart`, because `config_file` names no `[client]` table. The alternative is a `[client]` table.
- `[notifications]` is read by the client, which sees every event it would notify about. The alternative is a server-side table, which needs a command hook to reach you with no client attached.
- No notification command hook, because a command such as `curl` to a push service breaks the no-egress rule. The alternative is a `notifications.command` key.
- Instances `claude` and `codex` exist without configuration. The alternative is that only declared instances exist.
- Host `local` always exists, and one host may set `default = true`. The alternative is a single `default_host` key outside the `[hosts]` map.
- Provider `args` is a TOML array. The alternative is a shell-style string.
- Provider secrets come from `env_files` and `inherit_env`. The alternative is a secret store or keychain references.
- The worktree folder is fixed under the XDG data directory. The alternative is a `worktrees.directory` key.
- Automatic worktree removal never removes uncommitted changes, with no setting. The alternative is a `keep_when` choice.
- Branch naming has two modes, `static` and `generated`. The alternative is a third, `custom`, meaning generated with instructions.
- `git.fetch_interval` defaults to `"5m"`. The alternative is 30 seconds.
- `[tui]`, `[keys]` and `[notifications]` keys apply live, because the client watches its own file. The alternative is boot, which makes the settings screen need a restart.
- `-c table.key=value` is the generic flag for the command-line layer. The alternative is one flag per key.
- `server.log_retention` and `server.default_device_role` are new keys this draft added.
- Left out, each could be added later: a title model and title instructions, auto-settling and snoozing threads, resuming threads after a usage limit, MCP servers and disabled skills (the provider CLIs keep their own), continuing interrupted turns after a restart (the spec settles them as interrupted), pulling the base branch, sparse checkout and custom worktree layout commands, scripts that run when a thread settles, pull request merge method, removing agent credits, a bot's maximum number of workers, Claude's auto-compact window, interface language, and hidden thread tags.
