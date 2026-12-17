# Roadmap

botd is a backing daemon for bots: a process that is always running on your machine, that keeps your bots and their work, and that anybody, a person or an agent, can attach to from any front end. It is defined by open protocols first and by this implementation second, so other people can run their own daemons and harnesses behind the same front ends, or write their own front ends for a botd daemon.

The architecture is a typed spec in [`.ael/`](.ael). This page says what gets built, and in what order. The spec says how.

## The shape

- **The daemon.** `botd` runs in the background as a user service (launchd or systemd). It owns every bot, task, thread and session, and keeps working when no front end is attached.
- **Bots.** A bot is a named, long-lived agent with a memory of its own. You chat with it in its standing thread. You hand it tasks.
- **Tasks.** A task is a described chunk of work. The bot it is handed to is its coordinator, and starts as many threads as the task needs. Every thread a bot works in belongs to a task.
- **Memory.** A bot's memory lives in a memory server that you run, [Mordant](https://github.com/TextorHQ/mordant) first. Before each turn, botd asks for a priming through the open [Priming standard](https://github.com/TextorHQ/mordant/blob/main/docs/priming.md). After each turn, it records what happened.
- **Sessions.** A plain session is one agent on one project, with no bot or task. It is for ordinary work.
- **The TUI.** It shows one bot or session at a time, with its conversation in the middle and its tasks on the right. A picker floats over the middle to switch. There is no sidebar.
- **The command line.** `bot new` starts a session. `bot run --bot <name> <prompt>` hands a bot a task. Both return as soon as the daemon has the work.
- **Open protocols.** The wire protocol (daemon to front end) and the agent tool endpoint (daemon to agent) are published as specifications. Each one has an overview, concept pages, and one reference page per message, with numbered validation cases. The model for this is [Ghostty's terminal API reference](https://ghostty.org/docs/vt). The validation cases run as a conformance suite against any server.

## Milestones

Each milestone has a tracking issue. Each one ends with something you can run.

### Done: the foundation

Domain types and reducers, configuration, the SQLite event store, the provider interface and the engine, proven against a scripted fake provider. These are PRs 1 to 3.

### 1. A first build you can try

You can install botd, run the daemon, start a Claude Code session with `bot new`, and work in it from the TUI.

- The wire protocol crate, with frames, hello, requests, subscriptions and its generated JSON Schema.
- The server: the local socket, `botd`, `botd service install`, and fan-out to clients.
- The client runtime: connect, mirror, reconnect.
- The Claude Code adapter.
- The TUI: the main pane, the task pane, the picker, the options bar and key help.
- `bot new` and `bot decide`.

### 2. Bots and tasks

You can configure a bot, chat with it, and hand it a task from the command line. The bot starts threads for the task and asks you for decisions.

- Bot files, the bot's stream and its standing thread.
- Tasks, the inbox, and `bot run`.
- The agent tool endpoint: start a thread, message a thread, raise a decision, report a task.
- The decision queue in the TUI and on the command line.

### 3. Memory

Your bots remember across tasks.

- The `botd-memory` Priming client.
- One Mordant agent and grant per bot.
- Prime before each turn of a bot's thread, and record after it.
- An attention item when the memory server cannot be reached.

### 4. Open protocol specifications

Anyone can write a front end or a server from the docs alone.

- The wire protocol and agent tool specifications, with overview, concepts, reference pages and validation cases.
- The conformance suite, runnable against any server.
- Remote attach: `bot bridge` over SSH, and paired TCP with TLS.

### 5. Breadth

- The Codex adapter.
- Git checkpoints, worktrees, diffs and revert.
- Scheduled tasks, profiles (presets for threads) and workflows.

### 6. First release

- User documentation in `docs/` for the Rust daemon and the protocol specifications.
- A Homebrew formula in `odonckers/tap`.
- Tag 0.1.0, with Owen's go-ahead.
