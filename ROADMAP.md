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
- **The command line.** `bot new` starts a session. `bot run --bot <name> <prompt>` hands a bot a task. `bot capture <thought>` hands a bot a loose thought to file. All three return as soon as the daemon has the work.
- **Open protocols.** The wire protocol (daemon to front end) and the agent tool endpoint (daemon to agent) are published as specifications. Each one has an overview, concept pages, and one reference page per message, with numbered validation cases. The model for this is [Ghostty's terminal API reference](https://ghostty.org/docs/vt). The validation cases run as a conformance suite against any server.

## Two promises

- **Any work, not only code.** Code is the first use, but a bot takes any project: a folder of notes, a trip, a household budget, a book. A project is a directory, and Git is used when the directory has it. Nothing in a task, its artifacts or the archive assumes code, so features that need Git (checkpoints, diffs, worktrees) are offered only where Git is present.
- **Out in the open.** You can always see where everything is and why it happened. Settings are TOML files you can read and edit, each key documented. Bots, profiles and workflows are one file each. Each bot's notes are plain files in its home directory. The daemon is one user service you can see with `botd status`, and it starts no process it does not show in `bot` and record in `processes.toml`. `bot paths` prints every directory botd uses. Every task, decision and turn is in the event log, readable with `bot log`. No hidden state, no background work you did not ask for, no telemetry.

## How you work with it

botd lives in the terminal next to the tools you already use, and leaves your terminal's tabs and splits to the terminal. [Rex](https://www.superlogical.com/rex) is the first-class host, and every step below has a plain-terminal fallback.

- **A tab per bot.** `bot attach <bot>` opens the TUI on one bot and stays there. What a tab shows depends on the command that opened it, not on the directory you ran it in or on what another tab last looked at. Under Rex, the tab takes the bot's name and registers `bot attach <bot>` as its resume command, so your tabs come back after a restart.
- **Talk to the bot, it runs the work.** Type in the bot's tab and the bot files it as a task, starts threads, and asks you for decisions. The picker in that tab lists the bot's tasks and threads. Pick a thread to read it there, or open it in a new tab with `bot attach --thread <id>`.
- **Your tools on the right.** Diffs, Git and Markdown open in the tools you configured, such as ydiff, lazygit and leaf. Under Rex they open in a split on the right of the tab, in the directory of the thread on screen. Elsewhere `bot` hands the screen to the tool and takes it back when the tool exits. botd draws no diff viewer of its own. See [Tools that work well with botd](./docs/tools.md).
- **Capture from anywhere.** `bot capture "<thought>"` sends a thought to a bot, by default the coordinator, and returns at once. The bot adds it to the task it belongs to, or makes a new task. A Rex action in `init.lua` puts the same thing behind one key: a text prompt, then `bot capture`.

## Tasks

Tasks are the backbone of the protocol. Everything a bot does is recorded against a task, and a finished task stays searchable.

- **A task describes itself.** It has a title, a brief (what to do and how to tell it is done), the bot that coordinates it, an optional project, a phase, a journal of status reports, and an outcome. The brief is enough for any agent to pick the task up cold.
- **Tasks nest.** A task can have subtasks, to any depth, each with its own brief and outcome. A bot splits a task by creating subtasks. A worker thread belongs to the task it serves, and a parent finishes only once its subtasks have finished or been cancelled.
- **Work is attached to tasks.** An artifact is a typed record on a task: a file (a Markdown plan, report or note), a pull request or merge request on GitHub or GitLab, a branch, a commit, or a link. Bots attach them with an agent tool, and you can with `bot task attach`. A pull request's state is refreshed only when you configure a forge. Nothing is fetched otherwise.
- **Captures become tasks or notes.** A capture waits in the bot's inbox until the bot files it, as a note on an existing task, a subtask, or a new task. Each capture records where it went.
- **Finished tasks are archived, not lost.** A task that is done, failed or cancelled leaves the task pane after a delay you set, and moves to the archive. It stays read-only in the event log with its subtasks, journal, artifacts and threads. Nothing is deleted.
- **Bots research the archive.** The daemon keeps a full-text index of every task: brief, journal, outcome, artifacts and thread messages. A bot searches it with the `search_tasks` and `read_task` tools, so you can ask the coordinator what was decided about something months ago. You can search it with `bot tasks search <query>`, and front ends with a wire request.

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

You can configure a bot, chat with it, and hand it work from the command line. The bot files the work as tasks, starts threads for them, and asks you for decisions.

- Bot files, the bot's stream and its standing thread.
- The task record: brief, subtasks, journal, outcome, and its wire messages.
- `bot run`, `bot capture`, and the inbox that holds captures until the bot files them.
- The agent tool endpoint: start a thread, message a thread, raise a decision, create a subtask, report a task, file a capture.
- The decision queue in the TUI and on the command line.

### 3. Living in the terminal

You keep a tab per bot, and your own tools open beside it.

- `bot attach` for a bot, a session or a thread, with what a tab shows fixed by the command that opened it.
- Under Rex: tab names, resume commands, open a thread in a new tab, and tools in a split on the right.
- The `[tools]` settings for diff, Git, Markdown and files, with a plain-terminal fallback that hands over the screen.
- A Rex `init.lua` action for `bot capture`, shipped in the docs.
- The suggested tools page on the docs site.
- `botd status`, `bot paths` and `bot log`, so you can see what the daemon runs, where its files are, and what it did.

### 4. Artifacts and the archive

Work stays attached to its task, and finished tasks stay searchable.

- Artifacts: files, pull and merge requests, branches, commits and links, attached by bots and by `bot task attach`.
- Optional forge settings that refresh the state of GitHub and GitLab pull requests.
- Archiving finished tasks after a delay, and `bot tasks archive`.
- The task search index, the `search_tasks` and `read_task` tools, `bot tasks search`, and the wire request.

### 5. Memory

Your bots remember across tasks.

- The `botd-memory` Priming client.
- One Mordant agent and grant per bot.
- Prime before each turn of a bot's thread, and record after it.
- An attention item when the memory server cannot be reached.

### 6. Open protocol specifications

Anyone can write a front end or a server from the docs alone.

- The wire protocol and agent tool specifications, with overview, concepts, reference pages and validation cases.
- The conformance suite, runnable against any server.
- Remote attach: `bot bridge` over SSH, and paired TCP with TLS.

### 7. Breadth

- The Codex adapter.
- Git checkpoints, worktrees, diffs and revert.
- Scheduled tasks, profiles (presets for threads) and workflows.

### 8. First release

- User documentation in `docs/` for the Rust daemon and the protocol specifications.
- A Homebrew formula in `odonckers/tap`.
- Tag 0.1.0, with Owen's go-ahead.
