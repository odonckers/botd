---
title: Configuration
description: Look up botd file paths, configuration keys and defaults. Check which setting takes precedence and when the daemon reads a change.
---

The main file is `config.toml` in the directory printed by `botd config path config`. An empty file is valid. Use `botd config get KEY` to see which value won and where it came from.

## Default keys

Keyboard shortcuts belong to [Pulse](https://github.com/odonckers/pulse). See [conversation controls](./clients.md#open-a-conversation) and [tool output](./clients.md#read-tool-output). botd rejects `[keys]`.

## Directory layout

`botd paths` shows resolved locations on this machine. The [environment variables](#environment-variables) table lists the base directories. Keep credentials, attachments and database files private.

<!-- generated from the schema: layout -->

| Path                                                     | Contents                                                                                                                              | Safe to delete?                                                                                               |
| -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/botd/config.toml` (`~/.config`)        | Settings. See [config.toml](#configtoml).                                                                                             | Yes. Every key has a default.                                                                                 |
| `$XDG_CONFIG_HOME/botd/.config.toml.lock`                | The lock `botd config set` and `unset` hold while they edit `config.toml`.                                                            | Yes, when no edit is running.                                                                                 |
| `$XDG_CONFIG_HOME/botd/bots/*.toml`                      | One file per bot, and its soul as `<name>.soul.md`. See [Bot files](#bot-files).                                                      | Yes. The bot stops existing.                                                                                  |
| `$XDG_CONFIG_HOME/botd/presets/*.toml`                   | One file per preset. See [Preset files](#preset-files).                                                                               | Yes. The preset stops existing.                                                                               |
| `$XDG_CONFIG_HOME/botd/workflows/*.toml`                 | One file per workflow.                                                                                                                | Yes. The workflow stops existing.                                                                             |
| `$XDG_DATA_HOME/botd/postgres/` (`~/.local/share`)       | The managed PostgreSQL: every thread, turn, task and decision, as an event log.                                                       | No. This is your history.                                                                                     |
| `$XDG_DATA_HOME/botd/postgres.password`                  | The password botd logs in to the managed PostgreSQL with. A secret, readable by you only.                                             | No. botd cannot log in to its database without it.                                                            |
| `$XDG_DATA_HOME/botd/botd.db`                            | botd's event log before 0.2, imported once into PostgreSQL and kept.                                                                  | Yes, once botd has started and imported it. Until then it holds your history.                                 |
| `$XDG_DATA_HOME/botd/backups/botd-<time>/`               | What `botd backup` writes: a folder for each backup, with `database.dump` and `attachments/`. See [Back up and restore](./backup.md). | Yes. Keep a copy somewhere else first: a backup beside the data it protects does not survive losing the disk. |
| `$XDG_DATA_HOME/botd/server.lock`                        | The lock that keeps a second server from opening the database.                                                                        | Not while the server runs.                                                                                    |
| `$XDG_DATA_HOME/botd/attachments/`                       | Files and images you attached, stored by content hash.                                                                                | No. Threads refer to them.                                                                                    |
| `$XDG_DATA_HOME/botd/conversations/<profile>/<id>.jsonl` | Each conversation a `botd` profile holds, as a JSONL file you can read.                                                               | No. The threads that use them cannot resume.                                                                  |
| `$XDG_DATA_HOME/botd/pi-sessions/<profile>/*.jsonl`      | Each session a `pi` profile holds, as pi's own JSONL file.                                                                            | No. The threads that use them cannot resume.                                                                  |
| `$XDG_DATA_HOME/botd/worktrees/`                         | Git worktrees botd created for threads.                                                                                               | No. Remove worktrees from botd instead.                                                                       |
| `$XDG_DATA_HOME/botd/bots/<name>/`                       | Each bot's home directory, where it keeps its own notes.                                                                              | Only if you want the bot to lose its notes.                                                                   |
| `$XDG_DATA_HOME/botd/asks/<session>/`                    | The folder of each `botd ask` session that runs outside a project.                                                                    | Yes. The sessions stay in the history, but files an ask left there are gone.                                  |
| `$XDG_DATA_HOME/botd/server/`                            | The server's TLS certificate and private key.                                                                                         | Every paired device must pair again.                                                                          |
| `$XDG_DATA_HOME/botd/server/devices.json`                | The devices paired over TCP: each one's name, role and the SHA-256 of its token. Readable by you only.                                | Every paired device must pair again.                                                                          |
| `$XDG_DATA_HOME/botd/client/credentials.toml`            | Device tokens and pinned certificates for the hosts this client paired with.                                                          | You must pair with those hosts again.                                                                         |
| `$XDG_DATA_HOME/botd/client/memory-tokens.toml`          | Tokens for a memory server reached over TCP, one per bot.                                                                             | You must run `botd memory login` again.                                                                       |
| `$XDG_STATE_HOME/botd/log/` (`~/.local/state`)           | Logs.                                                                                                                                 | Yes.                                                                                                          |
| `$XDG_STATE_HOME/botd/processes.toml`                    | The harness processes the server started, so a later start can stop any left behind.                                                  | Not while the server runs.                                                                                    |
| `$XDG_CACHE_HOME/botd/` (`~/.cache`)                     | Harness probe results and model catalogs.                                                                                             | Yes. They are rebuilt.                                                                                        |
| `$XDG_RUNTIME_DIR/botd/server.sock`                      | The local socket clients connect to. Falls back to `$XDG_STATE_HOME/botd/run/`.                                                       | Not while the server runs.                                                                                    |
| `$XDG_RUNTIME_DIR/botd/server.json`                      | The running server's process id, socket path and TCP address.                                                                         | Not while the server runs.                                                                                    |

<!-- end of generated table -->

## Layering and reload

Later values override earlier ones for the same key.

1. Built-in defaults
2. `config.toml`
3. Matching [folder settings](#settings-by-folder-folders), widest folder first
4. The project’s `.botd.toml` for project-scoped keys
5. `BOTD_*` environment settings
6. Command-line overrides such as `-c schedule.missed=skip`

The client reads its own host and ask settings. The daemon reads the files on its machine. A local override cannot reconfigure a remote daemon.

**Boot** means a restart is required. **Live** marks settings eligible for reload. The daemon updates thread defaults, the default bot, notification settings, `store.inline_limit` and the default device role while running. Restart after changing a harness profile or provider. A value printed by `config get` reflects the file and overrides. It cannot confirm what an existing session uses.

An invalid main file blocks startup. A running daemon keeps the last valid settings after a bad edit. An invalid project file loses all its overrides. Files must be regular UTF-8 files up to 1 MiB. A project file cannot be a symbolic link.

### The `botd config` command

Keys use dots, as in `schedule.missed`. `botd config set schedule.missed skip` writes a setting. `botd config unset schedule.missed` removes it. Command arguments can appear in shell history and process listings. Use a private file for credentials.

`botd config check` reports a file error with its location. An invalid argument returns 2. An invalid file returns 3. For example, the argument `schedule.missed=never` fails with this diagnostic when passed to `-c`.

```text
-c schedule.missed: `schedule.missed`: `never` is not one of `run_once`, `skip`
```

## config.toml

### `[server]`

The local socket works with the default empty listener list. Adding a TCP address exposes the listener on that interface. Changing the daemon name affects every [author address](./commands.md#who-wrote-a-step).

<!-- generated from the schema: config.server -->

| Key                      | Type             | Default      | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| ------------------------ | ---------------- | ------------ | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `listen`                 | array of strings | `[]`         | boot    | no             | TCP addresses to listen on with TLS, in addition to the local socket, such as `"0.0.0.0:7443"` or a tailnet address. Empty means no TCP listener. A device pairs with `botd pair` before it can connect. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                         |
| `name`                   | string           | `""`         | boot    | no             | The daemon's name, the part after the `@` in every address on this daemon, such as `home-mac` in `chief@home-mac`, and the name clients show for this server. Empty means the machine's host name, cut at its first `.`. Either way the name is tidied the same way: lowercased, any character other than a letter, digit or `-` made `-`, `-` trimmed from both ends and at most 64 characters kept, so a name that is not tidy still starts the server. Changing it changes the address of every person and bot on the daemon. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `default_device_role`    | string           | `"operator"` | live    | no             | The role a newly paired device gets: `operator` (can do everything) or `observer` (can read, cannot change anything). `botd pair --role` overrides it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                           |
| `keep_awake`             | boolean          | `true`       | live    | no             | Keep the machine from sleeping while any turn is running. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `profile_probe_interval` | duration         | `"5m"`       | live    | no             | How often the server checks each harness's install and sign-in state. From `10s` to `1d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `log_level`              | string           | `"info"`     | live    | no             | `error`, `warn`, `info`, `debug` or `trace`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `log_retention`          | duration         | `"14d"`      | live    | no             | Log files older than this are deleted. From `1h` to `3650d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |

<!-- end of generated table -->

```toml
[server]
name = "home-mac"
default_device_role = "observer"
```

### `[store]`

The managed database runs under your account. Keep `postgres.password` with its cluster. The PostgreSQL tools must match the cluster’s major version. A [backup](./backup.md) includes the database and attachments.

An external database must already exist. Use a dedicated database and a role with `CREATEROLE` for [activity log](./commands.md#botd-log) access controls. Setup can restrict advisory lock functions for other users of that database. Keep the connection on a trusted network or a local socket.

<!-- generated from the schema: config.store -->

| Key            | Type   | Default     | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| -------------- | ------ | ----------- | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `database`     | string | `"managed"` | boot    | no             | `managed` runs botd's own PostgreSQL in `$XDG_DATA_HOME/botd/postgres/`, on a Unix socket only. A `postgres://user@host/database` URL uses your own server instead. It names the user, and holds no password: that comes from the `PGPASSWORD` environment variable, or from the password file `PGPASSFILE` names (`~/.pgpass` when unset). Only `sslmode`, `connect_timeout` and `application_name` may follow a `?`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                       |
| `postgres_bin` | string | `""`        | boot    | no             | The directory with `initdb`, `postgres` and `pg_ctl` for the managed database, which must be PostgreSQL 16 or newer. Empty means botd looks on `PATH`, where `pg_config --bindir` points, in `/usr/lib/postgresql/*/bin` and in Homebrew's `postgresql@*/bin`, and uses the first that has all three, the newest version first. `botd backup` and `botd restore` also use `pg_dump` and `pg_restore` from that directory, and with a URL for `store.database` they look there for the ones of the server's version or newer. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `durability`   | string | `"full"`    | boot    | no             | `full` flushes each commit to disk before it is acknowledged, so an accepted task survives a power cut: `synchronous_commit = on`. `normal` is `synchronous_commit = off`, which is faster and can lose the last moments of work on a power cut. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                             |
| `inline_limit` | size   | `"64KiB"`   | live    | no             | The largest step body the activity log keeps in its row. A larger body, such as a long tool output, is stored as an attachment file by content hash and the row links it. Bodies are redacted before this applies, so a secret is in neither place. From `0B` to `1GiB`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                     |

<!-- end of generated table -->

```toml
[store]
durability = "full"
```

### `[threads]`

Defaults apply to new threads. A bot or preset can override them. Check the [harness](./harnesses.md) before relying on a permission mode.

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

```toml
[threads]
permission_mode = "approval_required"
follow_up = "queue"
```

### `[worktrees]`

Worktrees give threads separate Git checkouts. Review uncommitted work before enabling automatic removal.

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
remove_on_thread_delete = false
```

### `[git]`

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
branch_prefix = "review"
commit_style = "conventional_commits"
```

### `[profiles.<profile>]`

A [profile](./glossary.md#where-a-bots-thinking-comes-from) selects a harness. `botd status` lists registered profiles. A valid declaration alone does not guarantee availability. The daemon skips [Codex profiles](./harnesses.md#codex) with the message `this build has no codex adapter`.

<!-- generated from the schema: config.profiles -->

| Key             | Type                    | Default                                       | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| --------------- | ----------------------- | --------------------------------------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `harness`       | string                  | the profile name                              | boot    | no             | The harness the profile runs: `claude` (Claude Code), `codex`, `pi`, `acp` (any Agent Client Protocol agent) or `botd` (botd's own agent loop, botd-loop, which needs a `provider`). Required for any profile not named `claude`, `codex`, `pi` or `mistral`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                 |
| `enabled`       | boolean                 | `true`                                        | live    | no             | Turn the profile off without deleting its table. Threads on a disabled profile stay readable. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `display_name`  | string                  | `""`                                          | live    | no             | Label in the model picker. Empty means the profile name. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `binary`        | string                  | `"claude"`, `"codex"`, `"pi"` or `"vibe-acp"` | live    | no             | The harness's executable, as a path or a name looked up on `PATH`. The botd harness runs none. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `home`          | string                  | `""`                                          | live    | no             | The harness's own config directory, passed as `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PI_CODING_AGENT_DIR` or `VIBE_HOME`: an absolute path or one under `~/`. Empty means the harness's default. Set it to give a profile its own sign-in. An `acp` agent botd does not know has no such variable, so `home` is refused for it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                  |
| `args`          | array of strings        | `[]`                                          | live    | no             | Extra arguments for the harness, one array item per argument. Only the `acp` harness passes them, to start the agent in its ACP mode, as in `args = ["acp"]`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                 |
| `env`           | table of secret strings | `{}`                                          | live    | no             | Environment variables to set. Its values are secret: botd shows the names and redacts every value, in `botd config` output, in logs and on the wire. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                          |
| `inherit_env`   | array of strings        | `[]`                                          | live    | no             | Names of variables to pass through from the server's own environment. Nothing else is passed except the basics (`PATH`, `HOME`, `USER`, `SHELL`, `LANG`, `TERM`, `TMPDIR`) and the proxy and certificate variables (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, in either case, `SSL_CERT_FILE` and `NODE_EXTRA_CA_CERTS`). Names a credential: holds a file path or a variable name, never the credential itself. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                               |
| `env_files`     | table of strings        | `{}`                                          | live    | no             | Variables whose value is read from a file, such as an API key. Never a Claude plan's token: a plan signs in through `claude` itself, and `CLAUDE_CODE_OAUTH_TOKEN` and the CLI's other plan-token variables are refused here, in `env` and in `inherit_env`. The file must be yours, and no other user may read or write it: the profile is not started otherwise. Names a credential: holds a file path or a variable name, never the credential itself. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                     |
| `provider`      | string                  | `""`                                          | boot    | no             | The provider a `botd` profile sends its model calls to: the name of a `[providers.<provider>]` table. Required for the botd harness, and refused for any other, whose harness reaches its own models. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                         |
| `search`        | string                  | `""`                                          | boot    | no             | A script that gives a `botd` profile's `web` tools a search: it gets the query as its one argument and prints the results. Empty means the profile has `fetch` and no `search`. An absolute path or one under `~/`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                           |
| `fetch_allow`   | array of strings        | `[]`                                          | boot    | no             | Hosts a `botd` profile's `fetch` may reach although they are on this machine or its network: names or addresses, with no scheme or port, as in `["docs.internal", "10.0.0.7"]`. `fetch` refuses loopback, private, shared (`100.64.0.0/10`), link-local, unspecified and multicast addresses, so a page the model reads cannot send it to a service on this machine. The host of the provider's `base_url` is always allowed. Behind a proxy (`HTTPS_PROXY`), the proxy resolves names, and botd can check only addresses written in the URL. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `hidden_models` | array of strings        | `[]`                                          | live    | no             | Model ids to leave out of the model picker. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `idle_timeout`  | duration                | `"5m"`                                        | live    | no             | Close a session's process after this long with no turn running. The thread resumes in a new process on the next message. From `10s` to `7d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                                                                  |
| `max_sessions`  | integer                 | `5`                                           | live    | no             | Maximum concurrent sessions for this profile, from 1 to 64. At the limit, a new session replaces the longest-idle session. If all sessions are busy, it waits until one closes. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                                                                                               |

<!-- end of generated table -->

```toml
[profiles.review]
harness = "acp"
binary = "vibe-acp"
```

### `[providers.<provider>]`

A [botd harness](./harnesses.md#the-botd-harness) profile names a provider. This example assumes a local service with an OpenAI-compatible API.

<!-- generated from the schema: config.providers -->

| Key        | Type   | Default                                                                                    | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ---------- | ------ | ------------------------------------------------------------------------------------------ | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `api`      | string | the provider name                                                                          | boot    | no             | The provider's wire format: `mistral` (Mistral's chat completions) or `openai` (any OpenAI-compatible server, such as Fireworks AI, Ollama, LM Studio or vLLM). Required for any provider not named `mistral` or `openai`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                        |
| `base_url` | string | `"https://api.mistral.ai/v1"` for `mistral` and `"https://api.openai.com/v1"` for `openai` | boot    | no             | Where requests go, such as `http://127.0.0.1:11434/v1`. The key goes only there. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                                                                                                  |
| `key_file` | string | no key                                                                                     | boot    | no             | A file that holds the API key: an absolute path or one under `~/`. Leave it out for a server that needs no key, such as one on this machine. The file must be yours, and no other user may read or write it: the profiles that use the provider are not started otherwise. Names a credential: holds a file path or a variable name, never the credential itself. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |
| `model`    | string | `""`                                                                                       | boot    | no             | The model a thread runs on when it names none, such as `mistral-small-latest`: the model behind `profile/default`. Empty means a thread must name its model. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                                                                      |

<!-- end of generated table -->

```toml
[providers.local]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"

[profiles.home]
harness = "botd"
provider = "local"
```

### `[hosts.<name>]`

The client tries routes in order. `botd host add` stores the route here and keeps pairing credentials in the data directory. Without a default host, the client selects `local`.

<!-- generated from the schema: config.hosts -->

| Key         | Type            | Default                                            | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                          |
| ----------- | --------------- | -------------------------------------------------- | ------- | -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `routes`    | array of tables | `[{ kind = "socket" }]` for `local`, else required | boot    | no             | Routes to try in order. The first that connects is used. See the route keys below. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                         |
| `default`   | boolean         | `false`                                            | boot    | no             | Connect to this host when none is named. At most one host may set it. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                      |
| `autostart` | boolean         | `true`                                             | boot    | no             | When a `socket` route finds no server running, start one in the background and wait for it. Has no effect on other routes. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |

<!-- end of generated table -->

Each entry in `routes` has these fields.

<!-- generated from the schema: config.hosts.routes -->

| Key       | Type             | Used by  | Meaning                                                                                                                                                                       |
| --------- | ---------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kind`    | string           | all      | `socket`, `bridge` or `tcp`.                                                                                                                                                  |
| `path`    | string           | `socket` | Socket path. Empty means this machine's default socket.                                                                                                                       |
| `command` | array of strings | `bridge` | A command whose standard input and output become the connection. `botd host add --ssh <host>` writes `["ssh", "<host>", "botd", "bridge"]`.                                   |
| `address` | string           | `tcp`    | `host:port` of a server's TCP listener. Needs pairing first: `botd host add` pairs and adds the route. Until this client has paired with the host, the client passes over it. |

<!-- end of generated table -->

```toml
[hosts.local]
autostart = false
```

### Tables that moved to botui

`[tui]`, `[tools]` and `[notifications]` are invalid in `config.toml`. The daemon’s notification table is `[notify]`.

### `[notify]`

A [notification](./specs/wire/notifications.md) can include question text and choices. Only configure destinations allowed to receive that information.

<!-- generated from the schema: config.notify -->

| Key          | Type             | Default                                        | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------ | ---------------- | ---------------------------------------------- | ------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events`     | array of strings | `["decision", "task_finished", "task_failed"]` | live    | no             | What to notify about: `decision`, `task_finished`, `task_failed`, `turn_finished`, `turn_failed`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                   |
| `idle_after` | duration         | `"5m"`                                         | live    | no             | How long a focused front end may go without input before it counts as idle. From `1s` to `1d`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server.                                                                                                                                                      |
| `notifiers`  | array of tables  | `[{ kind = "system" }]`                        | live    | no             | Where to send what waits on you when no front end is in use, tried in order until one succeeds. See the notifier keys below. Its values are secret: botd shows the names and redacts every value, in `botd config` output, in logs and on the wire. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |

<!-- end of generated table -->

Each entry in `notifiers` has these fields.

<!-- generated from the schema: config.notify.notifiers -->

| Key       | Type             | Used by   | Meaning                                                                                                                                                                                                                                                    |
| --------- | ---------------- | --------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kind`    | string           | all       | `system`, `command` or `webhook`.                                                                                                                                                                                                                          |
| `events`  | array of strings | all       | The events this notifier takes, from the `events` of `[notify]`. Absent means all of them.                                                                                                                                                                 |
| `command` | array of strings | `command` | The program and its arguments, run with no shell, in the server's environment and in your home folder. The notification is JSON on its standard input, and it must exit 0 within 10 seconds. A first item that starts with `~/` is under your home folder. |
| `url`     | string           | `webhook` | Where to `POST` the JSON. `https://`, or `http://` for a loopback address.                                                                                                                                                                                 |
| `secret`  | string           | `webhook` | Signs the body with HMAC-SHA256 in the `X-Botd-Signature` header: an absolute path or one under `~/` to a file that holds the secret, or the name of an environment variable of the server. Never the secret itself.                                       |

<!-- end of generated table -->

```toml
[notify]
idle_after = "10m"
notifiers = []
```

### `[schedule]`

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

The default names a bot in [Bot files](#bot-files).

<!-- generated from the schema: config.bots -->

| Key        | Type    | Default   | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                      |
| ---------- | ------- | --------- | ------- | -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `default`  | string  | `"chief"` | live    | no             | The bot that `botd run` and `botd capture` use when none is named. `chief` is the bot botd writes on first start. Empty means each command must name one. The name is checked against `bots/` when it is used, not when the file loads. An agent's change to it waits for your yes, because it changes which bot answers when you name none. |
| `max_hops` | integer | `6`       | live    | no             | How many steps from one bot to another one action may cause: a message, a handed-off task or an escalation counts one, and what the bot that receives it does in turn counts the next. A step past the limit is refused and raised to you. `0` lets no bot reach another. No agent changes it, because it holds for every bot at once.       |

<!-- end of generated table -->

```toml
[bots]
default = "chief"
```

### `[ask]`

The client reads these settings for [`botd ask`](./commands.md#botd-ask). A resumed session keeps its original settings.

<!-- generated from the schema: config.ask -->

| Key             | Type             | Default                                                          | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                      |
| --------------- | ---------------- | ---------------------------------------------------------------- | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `mode`          | string           | `"once"`                                                         | live    | no             | After the first reply: `once` prints it and exits, `continue` waits in the terminal for another question.                                                                                                                                                    |
| `run_in`        | string           | `"scratch"`                                                      | live    | no             | Where an ask runs: `scratch` (a folder of its own under botd's data directory) or `here` (the project around the current directory, as `botd new` finds it). An agent's change to it waits for your yes, because it changes where your next `botd ask` runs. |
| `preset`        | string           | `""`                                                             | live    | no             | A preset whose model, options, instructions, permission mode and tools an ask uses instead of the keys below. Empty means the keys below. An agent's change to it waits for your yes, because it changes which preset your next `botd ask` runs with.        |
| `model`         | string           | `threads.default_model`                                          | live    | no             | `profile/model`. An agent's change to it waits for your yes, because it changes the model your next `botd ask` runs on.                                                                                                                                      |
| `model_options` | table            | `threads.default_model_options`                                  | live    | no             | Model options by id. An agent's change to it waits for your yes, because it changes the model your next `botd ask` runs on.                                                                                                                                  |
| `tools`         | array of strings | `["web"]`                                                        | live    | no             | The kinds of tool an ask may use, as in a preset. `botd ask --here` adds `read`. An agent's change to it waits for your yes, because it changes which tools an agent may use.                                                                                |
| `instructions`  | string           | `"Answer briefly, in plain text that reads well in a terminal."` | live    | no             | Given to the agent ahead of the first question. An agent's change to it waits for your yes, because it is what an agent is told when you ask.                                                                                                                |

<!-- end of generated table -->

```toml
[ask]
mode = "once"
run_in = "scratch"
```

### `[memory]`

The default connects to [memd](https://github.com/odonckers/memd). The executable and socket setting use the name `botd-mem`. [Memory commands](./commands.md#botd-memory) use the selected service. The transport supports Unix sockets and loopback HTTP. An HTTPS URL can pass validation but fails when the client connects.

<!-- generated from the schema: config.memory -->

| Key      | Type   | Default      | Applies | Project-scoped | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| -------- | ------ | ------------ | ------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `server` | string | `"botd-mem"` | boot    | no             | Where the memory server is: `botd-mem` (its socket in this machine's runtime directory), the path of a Unix socket, or an `http://` or `https://` URL. `off` turns memory off. Over TCP the address must be HTTPS unless it is loopback. Tokens for a server over TCP are not config: `botd memory login <bot>` stores them in `client/memory-tokens.toml`. An agent's change to it waits for your yes, because it can run commands, open the network, name a credential or reach another server. |

<!-- end of generated table -->

```toml
[memory]
server = "botd-mem"
```

## Bot files

`bots/<name>.toml` declares one bot. Its name comes from the filename. Use lowercase letters, digits and hyphens. A [soul](./souls.md) can supply its voice.

<!-- generated from the schema: bot -->

| Key                | Type             | Default                         | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                |
| ------------------ | ---------------- | ------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `id`               | string           | derived from the name           | The bot's stable id, which keeps its standing thread and its history when the file is renamed. Without it the id comes from the file name. No two files may have one id. No agent changes it, because the id makes a bot the bot it is, with its history and memory.                                                                                                                                                                   |
| `contact`          | string           | `"private"`                     | Whether to list this bot in the authenticated contact directory. Public lists it. Private requires an exact address. Internal excludes human contact and messaging. No agent changes it, because only the owner may list a bot in the contact directory.                                                                                                                                                                               |
| `avatar`           | string           | no animation                    | Optional built-in animation for this contact. Use orbit, blink or bounce. No agent changes it, because only the owner chooses a contact icon.                                                                                                                                                                                                                                                                                          |
| `avatar_still`     | string           | no still                        | A local PNG path, `avatars/<slug>.png` under the config directory. A slug holds 1 to 64 lowercase ASCII letters, digits or hyphens. Used alone or as an animation poster. The daemon validates the path and never reads or sends the image. Its values are secret: botd shows the names and redacts every value, in `botd config` output, in logs and on the wire. No agent changes it, because only the owner chooses a contact icon. |
| `internal_senders` | array of strings | `[]`                            | Individually approved local sender UUIDs for an internal bot. A sender must declare its own `id` and also name this bot directly in `talk_to`. Groups and replies do not count. No agent changes it, because only the owner approves individual senders.                                                                                                                                                                               |
| `description`      | string           | `""`                            | Shown beside the bot in front ends and in `botd run --help`.                                                                                                                                                                                                                                                                                                                                                                           |
| `instructions`     | string           | required                        | Standing instructions, given to the agent ahead of everything else in its thread.                                                                                                                                                                                                                                                                                                                                                      |
| `model`            | string           | `threads.default_model`         | `profile/model`.                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `model_options`    | table            | `threads.default_model_options` | Model options by id.                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `permission_mode`  | string           | `threads.permission_mode`       | The bot's own permission mode. Worker threads it starts take theirs from their preset or `[threads]`. An agent's change to it waits for your yes, because it changes a permission mode.                                                                                                                                                                                                                                                |
| `soul`             | string           | `bots/<name>.soul.md`           | The bot's soul file, relative to `$XDG_CONFIG_HOME/botd/`, and under it: no absolute path and no `..`. Empty means no soul. A file named here that does not exist is an error that names it. An agent's change to it waits for your yes, because it names the file the bot's soul is read from.                                                                                                                                        |

<!-- end of generated table -->

### Changing a bot

**Preserve the existing ID when renaming.** If `id` is absent, botd derives it from the name. Record the current UUID from `botd bots --json` on the local operator socket. Set that exact UUID in the original file and verify it before renaming. A new UUID creates a different identity. Keep a copy of the original file and its soul.

The daemon watches the directory for changes. A change of profile replaces the standing thread and archives the old one. Removing a declaration leaves the bot’s history and memory intact. Check the server log for unreadable files, reserved names or duplicate IDs.

### chief

The initial `chief.toml` uses the thread defaults. The ID below stands for the UUID generated on your machine. Keep yours. See [chief’s soul](./souls.md#chiefs-soul) for the matching Markdown file.

```text
# ~/.config/botd/bots/chief.toml
id = "<a new id, written once>"
description = "Your first bot. Takes any task, and sets botd up with you."
instructions = """
You are chief, the first bot on this machine. Take any task I hand you,
plan it, and start worker threads for it. Raise a decision when you need me.

You also set botd up for me. When I ask for another bot, a routine, a
script or a change in settings, make it with `botd`, then show me what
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

### Access

`[access]` belongs in a bot file. It controls requests through the [agent tool endpoint](./specs/agent-tools.md). It cannot prevent a process with write access from editing files directly.

<!-- generated from the schema: bot.access -->

| Key           | Type             | Default  | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| ------------- | ---------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `reports_to`  | string           | `""`     | The bot this one reports to. Empty means it reports to you. A loop, or a name with no bot file, makes the file unusable and names the bots involved. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                                         |
| `talk_to`     | array of strings | `[]`     | Bots it may message on its own: names, and the groups `manager`, `reports`, `team`, `peers` and `all`. A bot may always answer a public or private bot that messaged it. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                     |
| `delegate_to` | array of strings | `[]`     | Bots it may hand tasks to, named as in `talk_to`. The outcome comes back to it, and its own task waits for it. Empty by default: a bot hands a task to no bot until its file says so. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                        |
| `escalate`    | boolean          | `true`   | Whether it may take a question or blocker to the bot it reports to, and so message that bot about a task they share. A bot that reports to you escalates as a decision in your queue. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                        |
| `oversee`     | string           | `"none"` | Whose steps in `botd log` it may read: `none`, `reports` or `team`. A bot that oversees a bot may also message it about a task they share. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                                                   |
| `sessions`    | string           | `"none"` | What it may do with plain sessions through `botd`: `none`, `start` (open them with `botd new`, in a project it names, and read, message and stop the ones it opened) or `manage` (also list the newest plain sessions with `botd sessions`, and read, message and stop any plain session). A session it opens runs in no wider a permission mode than its own, and a bot has at most 3 open at once. A message into a session that runs wider than the bot, in permission mode or tools, waits for your yes. An agent's change to it waits for your yes, because it changes a bot's `[access]` table. |
| `create_bots` | string           | `"no"`   | `no`, `ask` (you see the whole file in the decision queue before it is written) or `yes`. A new bot reports to its maker or below and never has more access than its maker. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                                                                                  |
| `configure`   | array of strings | `[]`     | What it may change through `botd`: `self` (its own file and soul), `settings` (`config.toml` and the presets), bot names, and the groups `manager`, `reports`, `team`, `peers` and `all`. A change to any `[access]` table, `ask_before` list or permission mode always waits for your yes, and a bot never gives any bot more access than it has. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                           |
| `soul`        | string           | `"ask"`  | What happens when it changes a soul it may configure: `ask` (the diff waits for your yes), `tell` (written at once, and the diff is in `botd log`) or `locked` (only you can change it). The setting of the bot whose soul changes decides. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                  |
| `ask_before`  | array of strings | `[]`     | Steps that wait for your approval: `message_bot` (which also holds an escalation to a bot), `hand_off_task`, `start_worker`, `start_session`, `read_session`, `message_session`, `stop_session`, `create_bot` and `configure`. An agent's change to it waits for your yes, because it changes a bot's `[access]` table.                                                                                                                                                                                                                                                                               |

<!-- end of generated table -->

`talk_to` and `delegate_to` accept local names and groups. `manager` is the bot above this one. `reports` includes direct reports. `team` includes all descendants. `peers` includes bots with the same manager. `all` excludes the requesting bot.

```toml ~/.config/botd/bots/writer.toml
description = "Drafts articles."
instructions = "Prepare a draft for review."
[access]
reports_to = "chief"
talk_to = ["manager"]
ask_before = ["message_bot"]
```

botd writes valid operator edits immediately. An agent needs your approval to change access rules or make sensitive edits to commands, permissions or model settings. Only the operator can set secret values. The [decision queue](./commands.md#botd-decide) shows the proposed action. Access is checked again before approval takes effect.

## Preset files

`presets/<name>.toml` supplies a [preset](./glossary.md#terms) for new workers or asks. Existing threads keep their settings.

<!-- generated from the schema: preset -->

| Key               | Type             | Default                            | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ----------------- | ---------------- | ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `description`     | string           | `""`                               | Shown in the preset picker and to bots choosing a preset.                                                                                                                                                                                                                                                                                                                                                                      |
| `instructions`    | string           | required                           | Given to the agent ahead of the prompt. An agent's change to it waits for your yes, because it is what an agent is told when a session starts from the preset.                                                                                                                                                                                                                                                                 |
| `ask_before`      | array of strings | `[]`                               | Steps that wait for your approval in every thread a bot starts from the preset, on top of its bot's own `ask_before` and `[threads] ask_before`, and the steps the thread that started it holds. The list is read when the thread starts, so a change applies to threads started afterwards. An agent's change to it waits for your yes, because it changes which steps wait for your yes in a thread started from the preset. |
| `model`           | string           | `threads.default_model`            | `profile/model`. An agent's change to it waits for your yes, because it changes the model a session from the preset runs on, and `botd ask` uses the preset you name in `ask.preset`.                                                                                                                                                                                                                                          |
| `model_options`   | table            | `threads.default_model_options`    | Model options by id. An agent's change to it waits for your yes, because it changes the options of the model a session from the preset runs on.                                                                                                                                                                                                                                                                                |
| `permission_mode` | string           | `threads.permission_mode`          | As in `[threads]`. An agent's change to it waits for your yes, because it changes a permission mode.                                                                                                                                                                                                                                                                                                                           |
| `plan`            | boolean          | `false`                            | Start in plan mode, where the agent proposes a plan before it edits. Needs a harness with plan mode. An agent's change to it waits for your yes, because it changes whether a session from the preset plans before it edits.                                                                                                                                                                                                   |
| `run_in`          | string           | `threads.run_in`                   | `project` or `worktree`. An agent's change to it waits for your yes, because it changes where a session from the preset runs.                                                                                                                                                                                                                                                                                                  |
| `tools`           | array of strings | `["read", "edit", "shell", "web"]` | The kinds of tool the agent may use: `web` (search and fetch pages), `read` (read files), `edit` (change files) and `shell` (run commands). botd never emulates a limit: a thread whose harness cannot hold the agent to this list does not start. An agent's change to it waits for your yes, because it changes which tools an agent may use.                                                                                |

<!-- end of generated table -->

```toml ~/.config/botd/presets/reviewer.toml
description = "Reviews a draft."
instructions = "List unclear claims and missing sources."
permission_mode = "approval_required"
```

## Workflow files

`botd config check` has no schema for `workflows/*.toml`. It returns 2 for this file type.

## Settings by folder: `[[folders]]`

Each entry requires an absolute `path` or one starting with `~/`. After resolving links, `~/work` matches `~/work/shop` and excludes `~/workshop`. The closest folder wins regardless of declaration order.

Only project-scoped keys from `threads`, `worktrees` and `git` are valid here. A bad entry invalidates `config.toml`. See [account selection by folder](./harnesses.md#two-sign-ins-picked-by-folder).

```toml
[[folders]]
path = "~/work"
[folders.git]
branch_prefix = "team"
```

## Project file: .botd.toml

A project can supply scripts, worktree commands and [project defaults](./specs/wire/frames.md#defaults-by-project) at its root. Review commands before approving them. A project cannot set `threads.permission_mode`.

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

```toml ~/code/shop/.botd.toml
[git]
branch_prefix = "shop"
commit_style = "conventional_commits"
```

## Environment variables

`BOTD_<TABLE>_<KEY>` overrides a setting. Named profiles, providers and hosts use TOML only. An unknown key under a recognized table is an error. Array values accept comma-separated items or a TOML array.

```sh
BOTD_SCHEDULE_MISSED=skip botd config get schedule.missed
```

`BOTD_PROJECT_ROOT` and `BOTD_WORKTREE_PATH` identify directories for project commands. They are separate from setting overrides.

<!-- generated from the schema: xdg -->

| Variable          | Default          | What it moves                                                                                   |
| ----------------- | ---------------- | ----------------------------------------------------------------------------------------------- |
| `XDG_CONFIG_HOME` | `~/.config`      | `botd/` with `config.toml` and the preset folders.                                              |
| `XDG_DATA_HOME`   | `~/.local/share` | `botd/` with the database cluster and worktrees.                                                |
| `XDG_STATE_HOME`  | `~/.local/state` | `botd/` with logs.                                                                              |
| `XDG_CACHE_HOME`  | `~/.cache`       | `botd/` with harness caches.                                                                    |
| `XDG_RUNTIME_DIR` | none             | `botd/` with the socket and the runtime record. Unset, these go to `$XDG_STATE_HOME/botd/run/`. |

<!-- end of generated table -->
