---
title: Commands
description: Find the botd command for a session, task, decision or device. Check its arguments, understand the output and look up an exit code.
---

This page covers the combined `botd` command. If your installation has a separate `bot` client, use the [bundled command reference](https://github.com/odonckers/botd/blob/v0.2.0/docs/commands.md).

```sh
botd --help
botd help config set
```

## Options and input

- `-h` or `--help` shows the options at any level. `-V` or `--version` identifies the installed program.
- `-c table.key=value` overrides a [setting](./configuration.md) for this invocation. Repeat it for more keys.
- `--host NAME` selects a [configured host](./configuration.md#hostsname). Project paths refer to the daemon’s machine.
- `ask`, `new`, `run`, `capture` and `session send` read text from standard input for a lone `-`. They also read a pipe when you omit the text. Supplying words ignores piped input.
- Uppercase arguments below stand for your values. Brackets mark optional arguments. Use the ID from the corresponding list command. A task, session, decision or memory prefix must be unique. Some operations require full IDs.

## Manual pages

Where installed, [manual pages](https://github.com/odonckers/botd/tree/main/man/man1) use hyphens between command names, as in `man botd-config-set`.

| Exit | Meaning |
| --- | --- |
| 0 | The command succeeded. Background work may still be running. |
| 1 | The operation failed. Check standard error. |
| 2 | Invalid arguments or missing command. |
| 3 | Invalid configuration, environment setting or soul content. |
| 4 | Another process holds the profile lock or the server socket is in use. |

## `botd help`

`botd help COMMAND` accepts a subcommand path. `botd help --agent` prints the whole command tree with access guidance for agents.

## `botd ask`

`botd ask QUESTION` starts a [session](./concepts.md#sessions) without a bot or task. With redirected output, the answer goes to standard output. See [ask settings](./configuration.md#ask) for defaults.

| Option | Effect |
| --- | --- |
| `--here` | Use the current project and request file reading. |
| `--continue` | Continue the latest ask. |
| `-r ID`, `--resume ID` | Continue a specific session. Omit `--continue`. |
| `--mode once` | Print one reply and exit. The client declines approval requests. |
| `--mode continue` | Read follow-up questions in a terminal. An empty line ends the conversation. |

## `botd new`

`botd new [PROMPT]` opens a project session and prints its ID. The ID confirms creation. Check the reply to see whether the turn succeeded.

`--project DIR` overrides the surrounding Git repository or current directory. `--title TEXT` replaces the title derived from the prompt. Operators can select `--model PROFILE/MODEL`. In `work/vendor/model` the profile is `work`. Changing the profile or model clears inherited model options.

## `botd sessions`

`botd sessions` lists the newest sessions first. `--asks`, `--project DIR` and `--grep TEXT` filter the list. Text search ignores case. `--archived` includes archived sessions. `--json` returns structured output.

`botd sessions --inspect ID` accepts archived sessions and excludes list filters. Its JSON distinguishes recorded settings (`recorded`), advertised features (`adapter`), pending approvals (`client.answer_approval`) and what the client cannot verify (`effective.unavailable`). Inspection does not contact a model.

## `botd session`

For a bot’s agent only. The [session tools](./specs/agent-tools.md#reaching-a-session) require full session IDs. The bot’s [access settings](./configuration.md#access) determine which sessions it can reach.

| Subcommand | Result |
| --- | --- |
| `show ID` | Recent messages, oldest first. `--limit N` accepts 1 to 50. `--json` prints the tool reply. |
| `send ID TEXT` | Queue a message under the bot’s name. A session with wider permissions needs approval. |
| `stop ID` | Interrupt work and clear pending turns and decisions. The session remains available. |

## `botd bots`

`botd bots` lists bots and their activity on the operator socket. `--json` includes stable IDs. A paired connection sees the [public directory](./specs/wire/contacts.md). A host without directory support returns an error.

## `botd run`

`botd run PROMPT` assigns a [task](./concepts.md#tasks-and-threads). By default it prints the task ID and returns while work continues.

| Option | Effect |
| --- | --- |
| `--bot NAME` | Override `bots.default`. |
| `--project NAME_OR_PATH` | Select a project by title or folder. The default is the current project. |
| `--title TEXT` | Replace the first prompt line as the title. |
| `--after TASK` | Wait for another task of this bot before starting. Repeat for several tasks. |
| `--finish-after TASK` | Allow work now and wait before finishing. Repeat for several tasks. |
| `--wait` | Follow progress to the outcome. Failure or cancellation returns 1. |

## `botd capture`

`botd capture THOUGHT` stores an idea for a bot to file as a note, subtask or task. `--bot NAME` chooses the bot. `--project NAME_OR_PATH` supplies an optional project. If delivery is uncertain, retry the same input with the same `--command-id UUID` to avoid a duplicate.

## `botd tasks`

`botd tasks` shows open tasks as a tree. `--all` includes finished tasks. `--bot NAME` filters by owner. `--json` prints structured output.

## `botd task`

`botd task ID` shows the brief, history, outcome and related work. Use `--json` for a read or choose one change.

- `--after TASK` or `--finish-after TASK` sets [task order](./concepts.md#task-order).
- `--not-after TASK` removes that dependency.
- `--cancel` cancels the task and its subtasks, stops workers and withdraws open decisions.

## `botd decide`

`botd decide` lists pending items. `botd decide ID ANSWER` accepts an option ID, label or text. For several questions, repeat `-a QUESTION=ANSWER` or `--answer QUESTION=ANSWER`. Keep the same `--command-id UUID` when retrying an answer.

Check the item type before responding. An agent question sends your answer back as text. An action approval can authorize the displayed operation. A notice about an unreachable memory server clears when access returns. An agent cannot answer decisions for you.

## `botd memory`

These commands use the [configured memory server](./configuration.md#memory). `--person` selects personal memory for reading and editing. The bot argument is still required. `login` and `check` have their own identities.

| Subcommand | Result |
| --- | --- |
| `list BOT` | Newest first. Filter with `--pinned` or repeat `--kind` for `episode`, `fact`, `intent` or `trait`. `--limit N` accepts 1 to 500 and defaults to 50. |
| `search BOT WORDS` | Matches in relevance order. |
| `show BOT ID` | One memory. |
| `edit BOT ID` | Open the text in `$EDITOR` and save changes. |
| `pin BOT ID`, `unpin BOT ID` | Include the item in standing memory or remove its pin. |
| `forget BOT ID` | Remove the memory. |
| `export BOT DIR` | Write Markdown files to a directory. |
| `import BOT DIR` | Read Markdown files. Matching IDs replace existing memories. |
| `login BOT` | Read a server token from standard input and store it locally. |

### `botd memory check`

`botd memory check [SERVER]` tests the [memory protocol](./specs/memory.md) and [Priming](./specs/priming.md) directly. Supply a socket path or loopback HTTP URL to override the configured server.

**This check writes test memories.** Use an isolated server. The check acts as `botd-check` and reports items it cannot remove. Results are `pass`, `FAIL` or `skip`. A failure returns 1. `--json` prints the report on one line.

## `botd log`

`botd log` shows the newest 100 activity rows in chronological order. Paired devices cannot query or prune the log. An agent sees only rows within its scope.

| Options | Result |
| --- | --- |
| `--bot NAME_OR_ID`, `--session ID`, `--thread ID` | Filter by owner or conversation. A thread requires its full ID. |
| `--task TASK` | Select rows with a recorded task ID. Unattributed steps cannot match. |
| `--kind PATTERN`, `--grep TEXT` | Match a kind with `*` wildcards or search text without regard to case. Repeated kinds match any listed pattern. |
| `--since WHEN`, `--until WHEN` | Bound the time range with a duration like `2h`, a date or an RFC 3339 timestamp. |
| `--spans`, `--open` | Show durations or just unfinished spans. |
| `--order asc`, `--order desc` | Start at the oldest or newest row respectively. |
| `--limit N`, `--after CURSOR` | Request 1 to 1000 rows or continue with the cursor from standard error. Keep the same order. |
| `--json` | Print one JSON object per line. |
| `-f`, `--follow` | Follow new steps. Omit time bounds, cursor, order and span options. |

### Activity kinds

Use `--kind` to filter the log. For example, `botd log --kind 'decision.*'` shows the history of decision requests.

| Kind | Records |
| --- | --- |
| `prompt.sent`, `reply.received` | A prompt reached the harness or a reply finished. |
| `model.wait`, `tool.call`, `turn` | Time spent waiting for a model, calling a tool or running a turn. |
| `decision.raised` | A request opened for your response. |
| `decision.answered`, `decision.withdrawn`, `decision.expired` | You answered, the harness withdrew the request or the turn ended without an answer. |
| `session.started`, `session.stopped` | botd opened or closed a harness session. |
| `memory.prime`, `memory.remember`, `memory.curate` | A call to retrieve context, store a turn or manage memories. |
| `bot.soul_refused` | The turn ran without the soul file. The summary gives the reason. |
| `bot.remember_dropped` | The memory server rejected the turn and botd stopped retrying. |
| `bot.access_refused` | A bot’s access settings blocked an action. |
| `config.changed` | A configuration or soul edit. The body includes the diff. |
| `command.refused` | The server rejected a command. |
| `notify.sent`, `notify.failed` | A notification reached a client or notifier, or delivery failed. |
| `log.pruned`, `log.dropped` | Older steps were pruned or steps were lost while the database was unavailable. |

Rows named `event.<type>` are domain events. They appear alongside steps in the log.

### Who wrote a step

`--from ADDRESS` filters by author, for example `chief@home-mac`. In an [origin](./specs/wire/frames.md#origins), `author` identifies the writer, `via` identifies the route and `on_behalf_of` lists whom the writer represents.

### `botd log show`

`botd log show ID` displays a step or span with its body. Supply the full ID or the **last** eight or more hexadecimal digits. `--json` returns the row as JSON.

### `botd log sql`

`botd log sql STATEMENT` runs one read-only query against `activity`, `spans`, `steps` or `events`. The output is tab-separated. `--json` returns `columns`, `rows` and `truncated`. `--limit N` accepts 1 to 1000 and defaults to 1000.

### `botd log prune`

`botd log prune --before WHEN` deletes older steps and unreferenced body files. Events remain. Only the operator can prune.

## `botd paths`

`botd paths` lists local directories, files and sockets without a running daemon. `--json` returns `directories` and `paths`. An external database entry contains a URL. Review the output before sharing it.

## `botd config`

These commands use local files. A remote host is refused. With a running daemon, edits go through its access checks and log. Offline edits go directly to disk.

| Subcommand | Result |
| --- | --- |
| `path [KIND]` | All five directories or one of `config`, `data`, `state`, `cache` and `runtime`. |
| `get KEY` | Effective value and source layer. |
| `set KEY VALUE` | Validate and write one key. A table value replaces the whole table. |
| `unset KEY` | Remove a key so other layers determine its value. |
| `check [FILE]` | Check the effective configuration or just the named file. Check bot and preset files individually. |
| `schema` | JSON Schema for `--file config` (default), `project`, `bot` or `preset`. `--format markdown` prints all tables. |

`set` and `unset` target `config.toml` unless you supply `--bot NAME` or `--preset NAME`. A pending edit prints a decision ID for [`botd decide`](#botd-decide).

```sh
botd -c schedule.missed=skip config get schedule.missed
```

```text
schedule.missed = "skip"  # -c schedule.missed
```

## `botd soul`

`botd soul show BOT` reads the local file. `botd soul edit BOT` replaces it. See [Souls](./souls.md) for file selection, input and edit permissions.

## `botd project`

`botd project trust [PATH]` allows Claude Code to load project settings, including hooks that can run commands. Review the project first. `botd project untrust [PATH]` withdraws trust. The project must already exist on the daemon. Omitting the path selects the current project.

## `botd backup`

`botd backup [PATH]` copies the local database and attachments to a new directory. The destination must not exist. Back up memory separately. See [backup coverage](./backup.md).

## `botd restore`

`botd restore PATH` loads a backup into an empty local database. The daemon must be stopped.

## `botd serve`

`botd serve` runs the daemon in the foreground on this machine. The local socket works without a TCP listener. Peer options below are for isolated experiments.

## `botd service`

`botd service install` registers a user service with systemd on Linux or launchd on macOS. With the default memory setting, it also runs `botd-mem service install`. That executable must be on `PATH`. `botd service restart` restarts installed services.

## `botd status`

`botd status` reports local service state, socket and data locations, memory connectivity and sessions by profile.

## `botd pair`

`botd pair` needs a configured [TCP listener](./configuration.md#server). It prints a single-use pairing code, QR code and URI. `--json` omits the QR code. Keep the output private.

- `--address HOST:PORT` sets the address the device will dial. `--label TEXT` names the device.
- `--role operator` grants administrative access. `--role observer` grants read access. The server defaults to operator access unless configured otherwise.
- `--role guest` requires `--person UUID`, `--bot UUID` and `--expires-at MS` together. Use a verified person ID and an expiry in Unix milliseconds. Repeat `--bot` for up to 64 [contacts](./server.md#sharing-a-contact-directory).

## `botd host`

`botd host add NAME 'URI'` saves a paired route on this machine. Keep the single quotes around the pairing URI so the shell passes `&` as part of the address.

`--device NAME` sets the device name. A changed certificate requires a fresh pairing. `botd host add NAME --ssh HOST` saves a bridge route instead.

## `botd devices`

`botd devices` lists paired devices and roles. `--json` returns structured output. `botd devices revoke DEVICE` closes the device’s connections and removes its pairing.

Every [proposal](./server.md#requesting-one-task-proposal) command below requires `--command UUID`. The owner uses the local socket. The guest uses the paired host. Answer release is a [separate decision](./server.md#reviewing-a-text-answer).

| Subcommand | Who and what |
| --- | --- |
| `grant-proposal --device NAME --person UUID --bot UUID` | Owner reserves a slot with a fresh command ID. |
| `propose --bot UUID` | Guest submits up to 4096 UTF-8 bytes on standard input. Retries must preserve the exact bytes. Submission starts no work. |
| `read-proposal` | Owner reads the untrusted proposal as JSON. |
| `run-proposal --model NAME` | Owner reviews one text run on a trusted terminal. Use the local worker’s exact model name. |
| `release-proposal` | Owner reviews the answer for disclosure. |
| `proposal-answer --bot UUID` | Guest reads the released answer. |
| `revoke-proposal` | Owner closes the slot and reads retained history. |

### Set up a phone or laptop over Tailscale

For a paired connection, `--address` must identify a reachable listener on the server. For SSH, the bridge uses the remote account’s authority. Choose the route according to the access the device needs.

## `botd bridge`

`botd bridge` connects standard input and output to the local daemon. An SSH bridge needs noninteractive authentication. Anyone able to run the bridge as the server account has local operator access.

## Experimental peer commands

Use isolated local profiles and a trusted terminal. Review records an operator decision. It grants no execution rights. Use `--help` on each subcommand for the required identity arguments.

| Command | Scope |
| --- | --- |
| `botd peer-admin init DIRECTORY --name NAME --role ROLE` | Create a `sender` or `receiver` identity in an empty private directory with mode `0700`. |
| `botd peer-admin enroll` | Enroll a verified sender on an offline receiver without grants. |
| `botd peer-admin grants` | Replace all grants from the reviewed `grants.json` while offline. |
| `botd peer-admin revoke` | Revoke the exact enrollment and its grants while offline. |
| `botd peer-revoke` | Revoke on a running local receiver. Keep it isolated if the result is uncertain. |
| `botd peer-send DIRECTORY COMMAND` | Deliver a reviewed handoff or recover the receipt using the same command UUID. |
| `botd peer-dispatch PARENT COMMAND` | Dispatch from an active task. Keep both UUIDs for reconciliation. `--restage TASK` requests review, `--present TASK` presents work and `--receive TASK` reads a released result. Never retry an uncertain result read. |
| `botd peer-review TASK` | Record a decision using the full task UUID. `--status` checks it without prompting. An error leaves the outcome unknown. Do not resend the decision. |

Offline enrollment and changes take the receiver directory and both identities. Supply `--receiver-name`, `--receiver-issuer`, `--receiver-key`, `--sender-name`, `--sender-issuer` and `--sender-key`. Use verified names, issuer UUIDs and public key fingerprints. Enrollment also requires `--sender-cert FILE`. Grant changes and revocation require `--enrollment UUID` and `--revision REVISION`.

For `botd serve`, `--peer-sender DIRECTORY` enables local dispatch. `--peer-receiver DIRECTORY` opens a loopback receiver. Historical reads use `--peer-history DIRECTORY` with `--peer-issuer UUID` and `--peer-key SHA256`. History and receiver modes are mutually exclusive.
