# Roadmap

botd is a backing daemon for bots: a process that is always running on your machine, that keeps your bots and their work, and that anybody, a person or an agent, can attach to from any front end. It is defined by open protocols first and by this implementation second, so other people can run their own daemons and harnesses behind the same front ends, or write their own front ends for a botd daemon.

botd is for people who want their own system: bots on machines they control, running on inference they choose with their own keys. Its two main ways to run a model are its own agent loop, calling a provider's API directly, and any agent that speaks the open Agent Client Protocol. Claude Code and Codex, which do not speak ACP, are fallbacks for one person on their own machine. The end point we build toward is [a household's bots](./docs/household.md) on a home server, such as one that keeps the family budget and that the kids can ask, safe because the owner holds the machine, the inference, the rules and the log.

The architecture is a typed spec in [`.ael/`](.ael). This page says what gets built, and in what order. The spec says how.

## Status

botd is early and moving fast. This is the one place the docs say what works. Docs pages show a short note at the top when they describe something that is not built yet, and link here.

[Milestones](#milestones) describes the long-term project plan. For coding work, start with the [coding agent parity checklist](./plans/coding-parity.md).

## Coding agent parity

A developer should be able to use botd for the combined coding workflows of Codex, Claude Code, Grok Build, Grok Bot, OpenCode, pi, Gemini CLI, Aider and GitHub Copilot. The December 20, 2026 development audit found 16 available workflows, 33 partial implementations and 34 gaps. These counts describe the audited checkout. Release readiness requires a separate check.

The [task list and acceptance criteria](./plans/coding-parity.md) give the order of work across the existing milestones. Start at **F01** or resume from [Progress](./plans/coding-parity.md#progress). The [Dot assignment](./plans/coding-parity-dot.md) explains how to keep the work moving across sessions.

| Track | What a developer can do when it passes | Milestones |
| --- | --- | --- |
| 0 | Install a matched set of components and see which actions each profile supports. | 7, 9, 13 |
| 1A | Approve a plan and enforce filesystem, network and spending limits across workers. | 7, 8, 13 |
| 1B | Give two agents independent worktrees, review individual changes and undo only the agent's edits. | 5, 8 |
| 1C | Steer, fork, rewind and compact a conversation through client controls. | 7, 8, 13 |
| 2 | Fix a bug from a screenshot, delegate work, run checks and recover the session remotely. | 5, 7, 8, 13 |
| 3 | Bring existing sessions, skills, hooks, plugins and MCP servers into botd. | 7, 8, 12, 13 |
| 4 | Run scheduled and event-driven work, review pull requests and repair failed checks under a budget. | 5, 6, 7, 8 |
| 5 | Work across editors, desktop, web, phone and team accounts. | 7, 10, 11 |
| 6 | Run an isolated cloud job or take over a persistent agent computer. | 5, 10, 11 |
| 7 | Reproduce the comparison on released builds and inspect evidence for every supported workflow. | 7, 9, 13 |

**Q01** tests daily coding in a dirty repository. **Q02** compares outcomes and costs on the same assignments. **Q03** requires release evidence for every workflow and a fresh comparison before we claim complete parity. A feature supplied by a particular agent counts only for that route.

### What works today

| Feature | Notes | Docs |
| --- | --- | --- |
| The daemon and its user services | `botd service install` for `botd`, and for `botd-mem` through its own command, `botd status`, and `botd` starting the daemon when none runs. | [Install botd](./docs/install.md) |
| Sessions | `botui`, `botd new`, `botui attach --session` and `--thread`, and `botd sessions` with `--grep`. [`botd sessions --inspect`](./docs/commands.md#botd-sessions) separates recorded settings from advertised adapter features. Negotiated behavior remains open. [CLI approvals](./docs/commands.md#botd-decide) preserve case, and interactive `botd ask` shows proposed edits before the choices. | [Install botd](./docs/install.md#start) |
| Quick questions | `botd ask`, and resuming any session by id. `tools` in a preset is honored by the Claude Code harness only. | [`botd ask`](./docs/commands.md#botd-ask) |
| Bots | chief written on the first start, bot files, standing threads, souls, and a priming before every turn. | [Architecture](./docs/concepts.md#bots), [Souls](./docs/souls.md) |
| Tasks | `botd run`, `botd capture`, `botd decide`, `botd tasks` and `botd task`, worker threads, subtasks and decisions an agent raises. | [`botd run`](./docs/commands.md#botd-run) |
| Task order | `start_after` and `finish_after` links between a bot's tasks, set with `botd run --after`, `botd task --after` or the `order_task` tool, and a message to the bot when a task it waits on ends. | [Task order](./docs/concepts.md#task-order) |
| Bots working together | `[access]` rules, `max_hops`, `ask_before` approvals answered with `botd decide`, and the agent tools `list_bots`, `message_bot`, `hand_off_task`, `escalate` and `create_bot`. | [Access](./docs/configuration.md#access), [Bots working together](./docs/concepts.md#bots-working-together) |
| Plain sessions for bots | `sessions` in `[access]`: a bot opens plain sessions with `botd new` (at most three open at a time) and lists the newest hundred with `botd sessions`, in no wider a permission mode than its own. With `sessions = "start"` it reads, messages and stops the sessions it opened with `botd session show`, `send` and `stop`, and with `manage` any plain session. `start_session`, `read_session`, `message_session` and `stop_session` in `ask_before` hold each step. `ask_before` in a preset holds steps in the workers a bot starts from it with `preset` in `start_worker`. | [Access](./docs/configuration.md#access), [Presets](./docs/configuration.md#preset-files) |
| Notifications | The daemon tells the front end in use when something waits on you, else the system's notifications, a command such as ntfy, or a signed webhook, in `[notify]`. The TUI reports focus and shows what it is sent; any front end can report presence or register as a notifier over the wire. | [Configuration](./docs/configuration.md#notify), [Notifications](./docs/specs/wire/notifications.md) |
| Where the files are | `botd paths` prints every directory and file botd uses on this machine, as text or JSON. | [`botd paths`](./docs/commands.md#botd-paths) |
| Backup | `botd backup` and `botd restore`. | [`botd backup`](./docs/commands.md#botd-backup) |
| The botd skill in each harness | Claude Code, Bitloop, ACP agents and pi get the botd skill, each the way it takes it and never written into your project. | [Harnesses](./docs/harnesses.md#the-botd-skill) |
| Agents using `botd` | `botd config set` and `unset` on settings, bot files and presets, and `botd soul show` and `edit`, from a bot's agent, checked against its `[access]` (`configure`, `soul`) with approvals for access changes; the built-in botd skill; and `botd help --agent`. The skill is handed to Claude Code only so far. | [Set up your bots](./docs/setup.md), [Access](./docs/configuration.md#access) |
| Memory | botd-mem, the memory protocol, Priming, `botd memory` to see and fix what a bot remembers, and `botd memory check` to test a memory server. | [`botd memory`](./docs/commands.md#botd-memory) |
| Activity log | Every step in PostgreSQL, read with `botd log`, scoped per bot. | [`botd log`](./docs/commands.md#botd-log) |
| Harnesses | botd's own agent loop against the Mistral API or any OpenAI-compatible provider, such as Fireworks AI or Ollama, and Agent Client Protocol agents such as Mistral Vibe, first by default; Claude Code as a fallback. | [Harnesses](./docs/harnesses.md) |
| The TUI, now [botui](https://github.com/odonckers/botd-tui) | The main pane, the task pane, the picker, the command palette, `^x` pane keys and vim in the composer. | [Configuration](https://github.com/odonckers/botd-tui) |
| Project trust | `botd project trust` and `untrust`. | [`botd project`](./docs/commands.md#botd-project) |
| Configuration | TOML files, layering and live reload, and `botd config`. | [Configuration](./docs/configuration.md) |
| External tools | `[tools]` for diff, Git, Markdown, files and a terminal browser, opened with `^x d`, `g`, `m`, `f` and `b`; outside Rex they take the whole screen until they exit. | [Configuration](https://github.com/odonckers/botd-tui) |
| Rex | Tab names, status in the tab, resume after a restart, ctrl-t for a new tab, tools in a split and a capture key. | [Work with bots](https://github.com/odonckers/botd-tui) |
| Docker | `docker/compose.yaml` runs botd, its PostgreSQL and botd-mem on a NAS or any machine with Docker, reached over a bridge into the container. The image is published from the next release on. | [Run botd in Docker](./docs/docker.md) |
| Remote attach over a bridge | `botd --host <name>` through a host's bridge route, such as `ssh nas botd bridge`. | [`botd bridge`](./docs/commands.md#botd-bridge) |
| Remote attach over paired TCP with TLS | `[server] listen`, `botd pair` with a one-time code and a QR code, `botd host add`, `botd devices` and `revoke`. The client pins the daemon's certificate and holds a device token. Pulled forward from milestone 7. | [`botd pair`](./docs/commands.md#botd-pair), [Wire over TCP](./docs/specs/wire/tcp.md) |

### Planned

| Feature | Milestone | Docs |
| --- | --- | --- |
| The TUI as `botui` in its own repo, botd-tui, and `bot` folded into `botd` (botmemd as botd-mem and Bitloop as botd-loop are done) | After 0.2.0 | [The split](./plans/split.md) |
| File links and the task archive | 5 | [Files a task touched](./plans/files.md) |
| Routines, webhooks and scripts | 6 | |
| Client and memory server packages in Rust, TypeScript, Python and Go | 7, started early | [Client packages](./plans/sdks.md) |
| Bitloop, botd's agent loop as a library, with Swift bindings | 7, started early | [Bitloop](./plans/bitloop.md) |
| The Codex harness, with the botd skill handed to it, Git checkpoints and worktrees, presets and workflows | 8 | [Harnesses](./docs/harnesses.md) |
| Linked daemons and shared bots, and members such as a family, each with what they may ask | 10 | [Working across machines](./plans/machines.md), [Bots for a household](./docs/household.md) |
| Chats with a bot: each person alone, and group chats of several people and one bot | 10 | [Talking to a bot together](./plans/chats.md) |
| A Linux desktop for bots | 11 | |
| Skills and the marketplace | 12 | [Skills](./plans/skills.md), [Marketplace](./plans/marketplace.md) |
| The `pi` adapter already runs with full access. Verify its limits alongside the other adapters in F08. | 13 | [Harnesses](./docs/harnesses.md) |

### Specifications

Each specification is a draft and can change before botd's first release.

| Specification | Version |
| --- | --- |
| [Wire protocol](./docs/specs/wire/index.md) | 1, draft |
| [Agent tool endpoint](./docs/specs/agent-tools.md) | draft |
| [Priming](./docs/specs/priming.md) | 0.6-draft |
| [Memory protocol](./docs/specs/memory.md) | 0.1, draft |
| [Conversation files](./docs/specs/conversation.md) | 1, draft |

## The shape

- **The daemon.** `botd` runs in the background as a user service (launchd or systemd). It owns every bot, task, thread and session, and keeps working when no front end is attached.
- **Bots.** A bot is a named, long-lived agent with a memory of its own. You chat with it in its standing thread. You hand it tasks. Everyone starts with one, `chief`.
- **Tasks.** A task is a described chunk of work. The bot it is handed to is its coordinator, and starts as many threads as the task needs. Every thread a bot works in belongs to a task.
- **Memory.** A bot's memory lives in a memory server, outside botd. botd uses one by default, [botd-mem](https://github.com/odonckers/botd-mem), a small daemon that runs next to `botd`, and points bots at it. You can point them at any other server that speaks the same open protocols instead. Before each turn, botd asks for a priming through the [Priming standard](docs/specs/priming.md), which is specified here. After each turn, it records what happened.
- **Souls.** A bot can have a soul: a Markdown file beside its bot file that says who it is, how it sounds and what it will not do. botd puts it ahead of everything else in each turn. It is part of the bot's declaration, not its memory, so it stays the same whichever memory server you use. See [Souls](docs/souls.md).
- **Skills.** A bot can have skills: [Agent Skills](https://agentskills.io) folders, the open format Claude Code and Codex both read, that it loads only when a job calls for them. A bot file names its skills, and a bot has no others. See [Skills](docs/skills.md).
- **A marketplace.** Bots, whole teams of bots and skills come as packages from a marketplace, a Git repository where every package is vetted in a pull request. The official one is `odonckers/botd-marketplace`. See [Marketplace](docs/marketplace.md).
- **Sessions.** A plain session is one agent on one project, with no bot or task. It is for ordinary work.
- **The TUI.** It shows one bot or session at a time, with its conversation in the middle and its tasks on the right. A picker floats over the middle to switch. There is no sidebar.
- **The command line.** `botd new` starts a session. `botd run --bot <name> <prompt>` hands a bot a task. `botd capture <thought>` hands a bot a loose thought to file. All three return as soon as the daemon has the work.
- **Open protocols.** The wire protocol (daemon to front end) and the agent tool endpoint (daemon to agent) are published as specifications. Each one has an overview, concept pages, and one reference page per message, with numbered validation cases. The model for this is [Ghostty's terminal API reference](https://ghostty.org/docs/vt). The validation cases run as a conformance suite against any server.

## Three promises

- **Your own inference.** botd runs the agent loop itself and calls the provider you configure, with your key. Changing provider is a line of config, and nothing about a bot depends on one vendor's app or sign-in.
- **Any work, not only code.** Code is the first use, but a bot takes any project: a folder of notes, a trip, a household budget, a book. A project is a directory, and Git is used when the directory has it. Nothing in a task, its artifacts or the archive assumes code, so features that need Git (checkpoints, diffs, worktrees) are offered only where Git is present.
- **Out in the open.** You can always see where everything is and why it happened. Settings are TOML files you can read and edit, each key documented. Bots, presets and workflows are one file each. Each bot's notes are plain files in its home directory. `botd` and `botd-mem` are user services you can see with `botd status`, and botd starts no process it does not show in `bot` and record in `processes.toml`. `botd paths` prints every directory botd uses. Every prompt, reply, tool call, task, decision and setting change is in the activity log, readable with `botd log`. No hidden state, no background work you did not ask for, no telemetry.

## chief, from the first start

You need one thing before botd is useful: something to think with. That is an inference provider and your key for it, in a few lines of `config.toml`, or on your own machine, Claude Code installed and signed in. Everything else is set up by talking to a bot.

- **One bot to start.** The first time botd starts, it writes one bot file, `bots/chief.toml`, and `[bots] default` names it. `botd run` and `botd capture` go to chief until you name another bot.
- **An ordinary file.** chief is a bot file like any you would write, shown in full in the configuration docs. botd writes it only when there is no `bots/` directory, and never again, so your edits, a new name or a deletion stand. No code checks for the name.
- **It sets botd up with you.** Its `[access]` lets it configure itself, every bot and settings, create bots and reach every bot. Routines and scripts follow with the milestones that build them. It does all of it with `botd` and the built-in botd skill, like any bot. Ask it for a writer bot, a morning routine or another memory server, and it writes the files and shows you.
- **It cannot widen access.** chief can never give a bot more access than it has, and any change to `[access]`, `ask_before` or a permission mode waits for your yes in the decision queue.
- **Two other ways.** Claude Code, Codex or any agent with a shell can run `botd` from outside botd, starting from `botd help --agent`. It acts as you, and its changes are in `botd log`. And every setting is a TOML file you can edit by hand. See [Set up your bots](./docs/setup.md).

## How you work with it

botd lives in the terminal next to the tools you already use, and leaves your terminal's tabs and splits to the terminal. [Rex](https://www.superlogical.com/rex) is the first-class host, and every step below has a plain-terminal fallback.

- **A tab per bot.** `botd attach <bot>` opens the TUI on one bot and stays there. What a tab shows depends on the command that opened it, not on the directory you ran it in or on what another tab last looked at. Under Rex, the tab takes the bot's name and registers `botd attach <bot>` as its resume command, so your tabs come back after a restart.
- **Talk to the bot, it runs the work.** Type in the bot's tab and the bot files it as a task, starts threads, and asks you for decisions. The picker in that tab lists the bot's tasks and threads. Pick a thread to read it there, or open it in a new tab with `botd attach --thread <id>`.
- **Your tools on the right.** Diffs, Git and Markdown open in the tools you configured, such as ydiff, lazygit and leaf. Under Rex they open in a split on the right of the tab, in the directory of the thread on screen. Elsewhere botui hands the screen to the tool and takes it back when the tool exits. botd draws no diff viewer of its own. See [botui](https://github.com/odonckers/botd-tui).
- **Capture from anywhere.** `botd capture "<thought>"` sends a thought to a bot, by default chief, and returns at once. The bot adds it to the task it belongs to, or makes a new task. A Rex action in `init.lua` puts the same thing behind one key: a text prompt, then `botd capture`.

## Quick questions

Not every question is work for a bot. `botd ask` answers in the terminal and gets out of the way, and every question stays a session you can come back to.

- **One command, one answer.** `botd ask "how do I undo a rebase?"` prints the answer and exits. The question can come from standard input, and when the output is not a terminal only the finished answer is printed, so a launcher such as fuzzel, rofi or KRunner can ask and show the reply.
- **Keep going when you want.** `botd ask --continue` continues your last ask, `-r <id>` continues any session, and `-i` opens the session in the TUI. `[ask] mode` picks whether plain `botd ask` exits after the answer (`once`), waits for the next question (`continue`), or opens the TUI (`tui`).
- **Every ask is a session.** There is no separate kind of conversation. An ask is a plain session, kept, logged and resumed like any other, and `botd sessions` lists and searches them all, asks included. `botd attach --session <id>` opens any of them.
- **No bot involved.** An ask goes to no bot, so it costs no priming, leaves nothing in a bot's memory and files no task.
- **You choose what it can touch.** By default an ask runs in a scratch folder of its own under `$XDG_DATA_HOME/botd/asks/` and can only search the web. `--here` runs it in the project you are in and lets it read files. `[ask]` sets the model, instructions, tools and where asks run, or names a preset to use instead.
- **Tool limits in botd's terms.** Presets and `[ask]` list the kinds of tool an agent may use: `web`, `read`, `edit` and `shell`. Each harness adapter maps the list to its own controls, and a session whose harness cannot keep to the list does not start. botd never pretends to enforce a limit it cannot.

## Tasks

Tasks are the backbone of the protocol. Everything a bot does is recorded against a task, and a finished task stays searchable.

- **A task describes itself.** It has a title, a brief (what to do and how to tell it is done), the bot that coordinates it, an optional project, a phase, a journal of status reports, and an outcome. The brief is enough for any agent to pick the task up cold.
- **Tasks nest.** A task can have subtasks, to any depth, each with its own brief and outcome. A bot splits a task by creating subtasks. A worker thread belongs to the task it serves, and a parent finishes only once its subtasks have finished or been cancelled.
- **Work is attached to tasks.** An artifact is a typed record on a task: a file (a Markdown plan, report or note, linked where it lives on disk and followed when it moves; see [Files a task touched](plans/files.md)), a pull request or merge request on GitHub or GitLab, a branch, a commit, or a link. Bots attach them with an agent tool, and you can with `botd task attach`. A pull request's state is refreshed only when you configure a forge. Nothing is fetched otherwise.
- **Captures become tasks or notes.** A capture waits in the bot's inbox until the bot files it, as a note on an existing task, a subtask, or a new task. Each capture records where it went.
- **Finished tasks are archived, not lost.** A task that is done, failed or cancelled leaves the task pane after a delay you set, and moves to the archive. It stays read-only in the event log with its subtasks, journal, artifacts and threads. Nothing is deleted.
- **Bots research the archive.** The daemon keeps a full-text index of every task: brief, journal, outcome, artifacts and thread messages. A bot searches it with the `search_tasks` and `read_task` tools, so you can ask the coordinator what was decided about something months ago. You can search it with `botd tasks search <query>`, and front ends with a wire request.

## Memory

Memory comes first, because a bot is only worth handing work to if it remembers. It is also the part most likely to improve fast, so it sits behind open protocols and can be swapped whole.

- **botd-mem, the default.** `botd-mem` is a memory daemon, in its own repository, that botd installs with `botd service install` and that runs as its own user service, beside `botd`. `botd status` shows it. botd is configured to use it out of the box, so memory works with no setup.
- **Swap it with one setting.** `[memory] server` names the memory server. Set it to the address of any server that speaks the protocols below, and botd-mem can be turned off. Nothing in botd depends on botd-mem itself.
- **Open protocols, specified here.** botd speaks [Priming](docs/specs/priming.md) to ask for a priming before each turn of a bot's thread. Priming's specification lives in this repository, beside the bot files and the memory server, so everything behind a bot is in one place. Priming leaves some things open, so we publish the rest here as the [memory protocol](docs/specs/memory.md): the HTTP routes for `prime` and `remember`, and the calls to list, read, edit, pin and forget memories and to export and import them. `botd memory` and the TUI use those calls, so you can see and fix what a bot remembers, whichever server holds it.
- **Plain files.** botd-mem keeps each memory as a Markdown file with front matter, in one folder per bot under `$XDG_DATA_HOME/botd-mem/minds/`. You can read, edit, grep and back them up with `botd-mem backup`. Its search index lives in `$XDG_CACHE_HOME/botd-mem/` and is rebuilt from the files when it is missing.
- **Simple, stated retrieval.** botd-mem fills Priming's three layers with rules written down in its docs. Standing holds pinned memories and the bot's traits. Cued holds full-text matches for the event, weighted by how often a memory was cited and how recently, and memories about the people named. Recent holds the bot's last two weeks. Every weight is a setting.
- **One person.** botd-mem serves one person and their bots on one machine, so every reader of a channel is that person. Sharing memory between people is for servers built for it.
- **Room to grow.** Plain files are enough today. A later botd-mem, or another server, can consolidate episodes into lasting facts and let old memories fade, behind the same protocols, with no change to botd or to the bot files.

## The activity log

botd records everything it does, as it does it, in a PostgreSQL database you can query. You can see exactly what a bot did and when, and so can the bot.

- **Every step, with a time.** Each prompt sent, reply received, tool call, wait for the model, decision, message, memory call, script run, routine run, webhook and setting change is a row with a timestamp. Steps that take time, such as a tool call or a wait for a reply, have a start row and an end row, so `botd log` shows how long each took. Text is recorded when a message settles, not token by token.
- **Keyed to the bot.** Every row names the bot it belongs to, and the session, thread, task and turn when there is one. A bot reads only its own rows, and the rows of the bots it oversees. PostgreSQL enforces this with a database role per bot and row-level security, so a mistake in a query cannot show a bot another bot's history.
- **One database for everything.** The event store moves from SQLite to the same PostgreSQL database. Domain events, read models and the finer steps that are not events, such as a tool call's output or the time spent waiting, live side by side, so one query can join a task to every tool call made for it.
- **A database you can see.** By default botd runs its own PostgreSQL in `$XDG_DATA_HOME/botd/postgres/`, on a Unix socket only, as a process `botd status` shows. botd starts it before anything else and stops it last. You need PostgreSQL installed, and the Homebrew formula brings it. `[store] database` can name your own server instead. While the database is unreachable, botd accepts no new work and says why in `botd status` and in every front end.
- **Kept until you say.** Nothing is pruned by default. Large bodies, such as a long tool output, are stored as attachment files and linked from the row. Secrets, tokens and keys marked secret are never written. `botd log prune --before <date>` deletes old steps, and only you can run it. Domain events are kept, as they always have been.
- **`botd log` to find things.** Filter by bot, task, thread, session, kind and time, search the text, follow new rows as they arrive, open one row in full, or print JSON. `botd log sql` runs a read-only query for anything the filters miss.
- **Bots query it too.** A bot's agent runs the same `botd log` from its shell, and botd answers it as that bot, with that bot's rows only. A bot can check what it actually ran last week instead of trusting its memory. Memory stays the bot's curated notes, and the log is the full record behind them.

## Bots can do what `botd` does

Everything you can do with `botd`, a bot can do too, as far as its access allows. You can talk to one bot and have it set up the others.

- **One surface.** `botd` is a thin client of the wire protocol. When a bot's agent runs it, the daemon knows from the socket which thread is calling, and checks each request against that bot's `[access]` table instead of refusing it.
- **Built-in know-how.** Every bot and session starts with a short botd skill: what botd is, which bot it is, and that `botd log` and the rest of `botd` are there for it. The skill points to `botd help --agent`, a full command reference generated from the CLI itself, so it never goes stale. botd hands the skill to each agent in the way its harness supports, and never writes it into your project.
- **Changing settings.** A bot allowed to with `configure` in its `[access]` table can create and edit bots, routines, scripts and settings through `botd`. botd checks each change against the config schema, writes the same TOML files you edit, and logs the change with its diff.
- **You stay in charge of access.** A bot can never give any bot, itself included, more access than it has. A change to any `[access]` table or `ask_before` list always waits for your yes in the decision queue, whatever the bot's file says.

## Routines, webhooks and scripts

Tokens are for thinking. Work that is the same every time should run as a script, and wake a model only when there is something to think about.

- **Scripts are capabilities.** A script is an executable file, in any language, with a short header that gives its name, what it does and its arguments. botd finds scripts in `$XDG_CONFIG_HOME/botd/scripts/` and in the `scripts` of a project's `.botd.toml`, which run only once you approve them. Every bot can call them as tools, you can run them with `botd script run`, and routines can run them. A script runs with no model, so it costs no tokens.
- **Bots write scripts.** When a bot notices it does the same steps again, it proposes a script with the `propose_script` tool. A proposed script waits in the decision queue, showing its full text, until you approve it, since it will run as you. The coordinator also looks for repeated work across tasks.
- **Routines.** A routine is a trigger and an action, one TOML file each in `$XDG_CONFIG_HOME/botd/routines/`. Triggers are a schedule, a webhook, or a botd event such as a task finishing. The action is a script, a prompt to a bot, or both: the script runs first, and the bot wakes only when the script says so. A routine that checks something every hour then spends tokens only on the hours when something changed.
- **Webhooks.** botd can listen for webhooks from GitHub, GitLab or anything else that posts JSON, each at its own path with its own secret. It is off until you turn it on, and each hook names the routine it starts. A webhook that only feeds a script never wakes a model.
- **Every run is recorded.** Each routine run and script call is an event with its output and exit status, attached to a task when it serves one. `botd routines` lists them with their last runs.

## Bots working together

You can arrange bots the way a team is arranged: a coordinator at the top, bots that report to it, and bots that report to them. Each bot's file says exactly whom it may reach and what it may do, and nothing is allowed that the file does not say.

- **A tree, written in the bot files.** `reports_to` in a bot's `[access]` table names the bot above it. A bot with no `reports_to` reports to you. The tree is read from the files, so there is no separate org chart to keep in step, and a loop is a config error that names the bots in it.
- **Four ways to reach another bot.** A bot can send a message to another bot's standing thread (`message_bot`), hand it a task (`hand_off_task`), take a question or a blocker up to the bot it reports to (`escalate`), and, if allowed, write a new bot (`create_bot`). Each one names which keys allow it: `talk_to`, `delegate_to`, `escalate` and `create_bots`. A bot may always answer a message it received.
- **Groups instead of long lists.** Those lists take bot names or groups: `manager`, `reports` (the bots directly below), `team` (every bot below), `peers` (bots with the same manager) and `all`. Groups are worked out from the files each time, so adding a bot under a manager puts it in that manager's `reports` at once.
- **Closed by default.** With no `[access]` table a bot reaches no other bot, starts worker threads for its own tasks as it does today, and opens no sessions. A bot that hands off work gets the outcome back in its inbox, and its own task waits for it.
- **Sessions and threads.** `sessions` says whether a bot may open plain sessions on your projects (`start`), and also message and stop sessions it did not open (`manage`). `oversee` lets a manager read and steer the tasks and threads of the bots below it.
- **New bots never outrank their maker.** A bot allowed to create bots writes an ordinary file in `bots/`, which you can read and edit. The new bot reports to its maker or below, and can reach nothing and do nothing its maker cannot. `create_bots = "ask"` shows you the whole file in the decision queue before it is written.
- **No runaway chains.** Each message, hand-off and escalation carries a count of how many bot-to-bot steps led to it since you or a routine last acted. A step past `[bots] max_hops` is refused and shown to you. A task cannot be handed back to a bot that already holds a task it came from.
- **All of it is in the log.** Every message, hand-off, escalation, new bot and refusal is an event, shown in both bots' tasks and in `botd log`. You can read any conversation between bots, and you can message any bot whatever its file says.

## Approval gates, and asks that find you

Some steps should wait for you. botd lets you say which, and then gets the question to wherever you are.

- **Gates in the files.** `ask_before` lists the steps that wait for your yes: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `read_session`, `message_session`, `stop_session`, `create_bot`, `run_script` and `send` (anything that leaves the machine through a script or a tool). It goes in a bot file's `[access]` table, in a preset, or in `[threads]` for plain sessions. A gated step is an approval in the decision queue, and the agent keeps working on other things until you answer.
- **The daemon decides who to tell.** Notifications move from the TUI into the daemon, so they work when no front end is open. When something waits on you, botd tells the front ends you are using now. A front end reports whether it is in use: focused and touched in the last few minutes, open in a background tab, or idle. The TUI learns focus from the terminal's focus events, and Rex reports the tab.
- **Fallbacks when you are away.** If no front end is in use, botd uses the notifiers you list under `[notify]`, in order: the operating system's own notifications (the freedesktop notification service on Linux, Notification Center on macOS), [ntfy](https://ntfy.sh) or any other service you reach through a script, or a webhook. Each notifier says which events it takes, and none sends anything off the machine until you add it.
- **Any front end can take over.** A front end can register as a notifier over the wire protocol, for example a phone app or a menu bar app, and botd sends it the same asks the TUI gets, with a way to answer. Notification is part of the open protocol, so another daemon or front end can do the same.
- **Answering is never automatic.** A notification can offer the answers, but only a person on a paired device or the local socket can give one. A notifier script sees the question, never a token that can answer it.

## Skills and the marketplace

A bot is files: a bot file, a soul, the skills it uses and the scripts it calls. Files can be shared, so you should be able to install a bot someone else wrote, or a team of forty, as easily as you write one.

- **Skills on bots.** A skill is an Agent Skills folder in `$XDG_CONFIG_HOME/botd/skills/`. `skills = [...]` in a bot file or a preset names the ones it has. botd hands each thread its skills the way its harness supports, as it does the botd skill, and never writes them into your project or the harness's own folders, so one bot's skills never reach another.
- **Skills cost little until used.** The agent sees each skill's name and description every turn and reads the rest only when the skill fits the job.
- **Bots write skills.** A bot that keeps explaining the same procedure proposes a skill with `propose_skill`. `skills` in its `[access]` table says whether that waits for your yes (the default), is written at once with a notice, or is not allowed. A skill that carries scripts always waits, because the scripts run as you.
- **Packages.** A package is a bot, a team (several bots and their reporting tree, under one top bot) or a set of skills, with its souls, scripts, routines and presets. Each file is in the same format as your own, so an installed bot is an ordinary file you can read and edit.
- **A marketplace is a Git repository.** `odonckers/botd-marketplace` is the official one, and `[marketplaces]` adds others, such as a team's private one. A fetch with Git is the only network use, and only when you search, install or update. No accounts, no counts, no telemetry.
- **Vetted in a pull request.** Every package and every change lands by pull request. CI runs `botd packages check`, which enforces the rules: valid files, text only, no models or accounts, nothing looser than your defaults, bots that reach only their own package, no memory and no secrets. It posts the access summary a user will be shown, and a maintainer and the package's owners review it.
- **Nothing installs without your yes.** `botd install` checks the package again on your machine, then puts one decision in your queue with every bot, the tree, the access each asks for, and every script in full. On yes it writes the files and records the marketplace, commit and file hashes in `installed.toml`. `--under <bot>` hangs a team under one of your bots, and `--as <prefix>` renames everything when names clash.
- **Updates show their diff.** `botd packages update` shows what changed since the installed commit and keeps any file you edited. `botd uninstall` removes only files you did not change, and never a bot's memory or log.
- **Sharing your own.** `botd packages export` turns bots you already have into a package, without their models or memories, ready for a pull request.

## Many daemons, shared bots

botd is not only one daemon on one laptop. You run one on your own machine for your own bots, perhaps another on a home server that is always on, and a team runs one for bots everybody shares. Bots and people on different daemons talk to each other where both sides allow it, and everyone follows a shared bot's thread from the front end they like.

- **An address for everyone.** Every person and every bot has one address of the form `name@daemon`, such as `chief@owen-mac`, `chief@nas` or `support@acme`. A daemon proves who it is with its own key, made on first start, so a name can never be taken over by another machine. The address is what every message, event, log row, decision and artifact names, on every daemon and in every front end.
- **Every message says where it came from.** A message carries its author (the person or bot that wrote it), how it came in (typed in a front end, and on which device; sent by a bot's tool call; run by a routine, a script or a webhook), and whom it acts for: the chain of people and bots that led to it, starting with a person or a routine. You can always tell a message Owen typed from one his chief wrote for him, and both from one a routine sent at 6 AM. The activity log stores these as fields, not prose, so `botd log --from owen@acme` works.
- **Daemons link like devices pair.** You link two daemons once, with a one-time code, and each pins the other's key. After that their bots can reach each other as their files allow: `talk_to = ["support@acme"]` in a bot file on your machine, and a rule on acme that lets `owen@acme`'s bots in. Each side checks its own rules, logs the exchange, and counts the hop toward `max_hops`, so a chain cannot loop between daemons either. A link carries only messages, hand-offs and their replies. It never carries memory, the activity log, or a harness sign-in.
- **People are members of a daemon.** A shared daemon has members, each a person with an address and their own paired devices. A bot file says which members may message it, read its threads, hand it tasks and answer its decisions. Your own daemon has one member, you, as it does today.
- **One thread, many front ends.** A shared bot's thread is a stream on its daemon. Every member's front end subscribes to it over the wire protocol and sees the same messages, with the same authors, as they arrive: you in the TUI, a friend in a GUI they wrote, a phone app. Each person also has a direct chat with a bot, and several people can share a group chat with one; see [Talking to a bot together](./plans/chats.md). A front end can follow several daemons at once, so the picker shows your own bots and the shared ones side by side.
- **A home server is just another daemon.** Today's setup, botd on a Mac and another on a NAS reached over Tailscale, is two daemons with one member, linked to each other. Your front ends attach to either one with remote attach, and your Mac's chief can hand work to a bot on the NAS that never sleeps. Tailscale gives the route and its encryption; botd still pins keys and checks device tokens, so it does not depend on Tailscale being set up right.
- **The work runs on the daemon that owns the bot.** A bot's turns, memory and activity log stay on its own daemon. Messaging a shared bot never runs your account on someone else's machine, and never runs theirs on yours.
- **Provider accounts keep their terms.** A Claude or ChatGPT plan login serves only the person who signed in, so a daemon with one member can use one. A daemon that more than one person messages runs its bots on an API key or a cloud account the team holds, and botd refuses to start a shared bot on a plan login.
- **Memory follows the reader.** botd-mem serves one person, so a shared daemon points its bots at a memory server built for many readers. The memory protocol already names who is reading, so a shared bot recalls only what each reader may see.
- **Open like the rest.** Addresses, message origins, daemon links and membership are part of the published protocols, so another daemon can join a botd team, and any front end can follow any daemon it is allowed into.

## A desktop for bots

Some work has no command line: a web app with no API, a form, a desktop program. A bot can do that work on a Linux desktop of its own, which runs in a container in the background and never touches your screen, mouse or keyboard. You can watch it and take over at any time.

- **A container, on every system.** botd starts the desktop with the container runtime you already have: Podman or Docker on Linux, Apple's `container`, Podman, Docker or OrbStack on macOS, and Docker or Podman under WSL 2 on Windows. `[desktop] runtime` names one, or `auto` takes the first it finds. botd ships no virtual machine of its own. On a Mac each desktop is then a small Linux VM, and on Linux it is an ordinary container.
- **One image, built in the open.** The image, `ghcr.io/odonckers/botd-desktop`, is built in CI from a Containerfile in this repository: Debian, a virtual X display (Xvfb), a light window manager, Firefox and a few common apps. `[desktop] image` can name your own image built on it, with the apps your work needs.
- **X11 inside, for now.** Screenshots and input through X11 work for every app and need nothing from the app. A small Rust program in the image, `botd-desktopd`, takes screenshots and sends clicks and keys through the X server, and answers botd over a socket. Wayland can come later behind the same program.
- **One desktop per bot.** A bot's desktop keeps its home folder in a volume, so its browser sign-ins and settings outlast a restart, the way its memory does. A task can ask for a throwaway desktop instead, removed when the task ends. A desktop starts when a bot first uses it and stops after `[desktop] idle_stop` with no use.
- **A tool kind like the others.** `desktop` joins `web`, `read`, `edit` and `shell` in the `tools` of a preset or bot file, and is off unless listed. Agents get the desktop as tools on the agent tool endpoint: screenshot, zoom, click, drag, scroll, type, key and wait, the same actions as Claude's computer use tool, so Claude models use them as they were trained to. Codex and every other harness get the same tools. Screenshots are scaled to 1280 by 800 by default, which keeps each one cheap.
- **Scripts before screenshots.** `botd desktop exec <bot> <command>` runs a command inside a bot's desktop, and a script can do the same, so a flow that is the same every time runs as a script with no model. A bot that clicks through the same steps twice proposes a script for them, as it does for any repeated work.
- **Watch it, take it over.** Each desktop serves VNC on the loopback address only, with a password botd makes for it. `botd desktop view <bot>` opens it in the viewer named in `[tools] vnc`, by default your system's own: Screen Sharing on macOS, or Remmina or TigerVNC on Linux. When you move the mouse or type in it, the bot's desktop tools wait until you hand the desktop back. A bot that needs you, to sign in or to solve a captcha, asks with a decision and waits.
- **Walled off from your machine.** A desktop sees none of your files. It shares one folder with botd, `exchange/` in the desktop's directory under `$XDG_DATA_HOME/botd/desktops/`, and a file a bot leaves there can be attached to its task. Its network is open by default, since most of the work is on the web, and `[desktop] network = "none"` closes it. botd never types a secret into a desktop; you sign in yourself.
- **Out in the open.** `botd status` lists each running desktop with its container, and `botd desktop list`, `stop` and `reset` manage them. Every desktop action is a step in the activity log, and `[desktop] record` keeps the screenshot of each step as an attachment, so you can see what a bot saw and did. `desktop` can go in `ask_before` like any other gated step.
- **Your own screen, later.** Driving your real apps on your own screen is a separate, opt-in mode for later. It needs a different permission model, since a bot there acts as you on everything you have open.

## Harnesses

A bot thinks through a harness: the agent loop that runs its model and its tools. botd has two main ways to run one, and falls back to agents that bring their own sign-in. A thread that names no model takes the first profile on the botd harness, then an ACP agent, then a fallback. See [Harnesses](docs/harnesses.md) and the [Glossary](docs/glossary.md).

- **The botd harness, direct to an API.** botd runs [botd-loop](https://github.com/odonckers/botd-loop), its own agent loop, modeled on pi's small loop and toolset and written in Rust. With `harness = "botd"`, botd keeps the conversation, calls the model through a provider with your API key, and runs its own `read`, `edit`, `shell` and `web` tools. Tool limits hold because a tool the thread may not use is never offered. The driver supports resume, steering, conversation rollback, fork and compaction. Track 1C covers the controls that clients still need. The Mistral API comes first, then any OpenAI-compatible server, which covers Fireworks AI, OpenRouter, Ollama and other local models.
- **Any ACP agent.** The `acp` harness drives any agent that speaks the open [Agent Client Protocol](https://agentclientprotocol.com): Mistral Vibe first, and Gemini CLI, Goose, OpenCode and others with a few lines of config.
- **Fallbacks: Claude Code and Codex.** botd drives Claude Code through its own protocol for one person on their own machine. The dedicated Codex adapter is planned in F07. A separately configured Codex bridge uses the ACP route. Plan logins stay in their CLI. `pi` is a fallback too, through its RPC mode.
- **Mistral both ways.** The `mistral` profile drives `vibe-acp`. A profile with `harness = "botd"` and `provider = "mistral"` calls the Mistral API with the key file in `[providers.mistral]`.

## Milestones

Each milestone has a tracking issue. Each one ends with something you can run.

### Done: the foundation

Domain types and reducers, configuration, the event store (in SQLite until milestone 3 moves it to PostgreSQL), the harness interface and the engine, proven against a scripted fake harness. These are PRs 1 to 3.

### 1. A first build you can try

You can install botd, run the daemon, start a Claude Code session with `botd new`, and work in it from the TUI.

- The wire protocol crate, with frames, hello, requests, subscriptions and its generated JSON Schema.
- The server: the local socket, `botd`, `botd service install`, and fan-out to clients.
- The client runtime: connect, mirror, reconnect.
- The Claude Code adapter.
- The TUI: the main pane, the task pane, the picker, the options bar and key help.
- `botd new` and `botd decide`.

### 2. Memory

botd-mem runs beside botd, and any front end can see what a bot remembers.

- The memory protocol specification: the HTTP routes for `prime` and `remember`, and the calls to list, read, edit, pin, forget, export and import.
- `botd-mem`: plain-file storage, the rebuildable search index, the three layers, `botd-mem service install`, and `botd status` showing it.
- The `botd-memory` client, with `[memory] server` set to botd-mem by default and any other server as the documented alternative.
- `botd memory` to list, read, edit, pin and forget.
- An attention item when the memory server cannot be reached.

### Done: 3. Bots and tasks

You start with chief, set up more bots by talking to it, and hand them work from the command line. The bot files the work as tasks, starts threads for them, and asks you for decisions.

- The event store in PostgreSQL: the same events, read models, receipts and pending effects in one Postgres transaction per command, the managed database process, `[store] database`, a one-time import of an existing `botd.db`, and `botd backup`.
- Bot files, the bot's stream and its standing thread, with a priming before and a record after each of its turns.
- The task record: brief, subtasks, journal, outcome, and its wire messages.
- The activity log: the PostgreSQL schema with a role and row-level security per bot, and recording prompts, replies, tool calls and waits.
- `botd log` with filters, search, follow, JSON and read-only SQL, answered as the calling bot when an agent runs it.
- Agents using `botd`: requests checked against `[access]`, the `configure` and `soul` keys, `botd soul`, the built-in botd skill, and `botd help --agent`.
- chief: the bot file botd writes on first start, `[bots] default = "chief"`, and `botui` opening it.
- `botd run`, `botd capture`, and the inbox that holds captures until the bot files them.
- `botd ask` and `botd sessions`: quick questions as plain sessions, the `[ask]` settings, the `asks` project, resuming any session by id, and `tools` in presets, mapped by each harness adapter.
- The agent tool endpoint: start a thread, message a thread, raise a decision, create a subtask, report a task, file a capture.
- The decision queue in the TUI and on the command line.
- A TUI that feels finished: the terminal's own colors, bordered panes with `[tui] border` (rounded, plain, thick, double or none), a `^x` prefix that moves focus between panes by direction from anywhere, and a composer that edits as vim does, with visual mode, operators, text objects, paste, undo and shift-enter for new lines. The task pane shows a card per task with a spinner, what it is doing and its thread tree, opens a task's details, chat or threads, and `[tui] panes` picks boxed, relaxed or compact spacing.
- Bot access in bot files: `reports_to`, `talk_to`, `delegate_to`, `escalate`, `sessions`, `oversee`, `create_bots`, and the `message_bot`, `hand_off_task`, `escalate` and `create_bot` tools, with `max_hops`.
- Approval gates with `ask_before`, in bot files, presets and `[threads]`.
- Addresses and origins from the start: every event, step, message, decision and artifact names its author by address, how it came in, and whom it acts for, so shared bots later need no change to the store.

### Done: 4. Living in the terminal

You keep a tab per bot, and your own tools open beside it.

- `botd attach` for a bot, a session or a thread, with what a tab shows fixed by the command that opened it.
- Under Rex: tab names, resume commands, open a thread in a new tab, and tools in a split on the right.
- The `[tools]` settings for diff, Git, Markdown, files and a terminal browser, with a plain-terminal fallback that hands over the screen.
- A Rex `init.lua` action for `botd capture`, shipped in the docs.
- The suggested tools page on the docs site.
- `botd status`, `botd paths` and `botd log`, so you can see what the daemon runs, where its files are, and what it did.
- Notifications from the daemon: front ends report whether they are in use, the TUI from terminal focus events and Rex from the tab, and `[notify]` falls back to the system's notifications, ntfy or a webhook. Front ends can register as notifiers over the wire protocol.
- Reading, messaging and stopping the plain sessions a bot did not open, for a bot whose `sessions` is `manage`.

### 5. Artifacts and the archive

Work stays attached to its task, tasks run in the order they name, and finished tasks stay searchable.

- Task order, built first: `start_after` and `finish_after` links between a bot's tasks, the gates they hold on workers, hand-offs and reports, the message to the bot when a task is free, the `order_task` tool and wire command, and `botd run --after` and `botd task --after`. See [Task order](docs/concepts.md#task-order).
- Artifacts: files, pull and merge requests, branches, commits and links, attached by bots and by `botd task attach`.
- File links that follow a file when it moves: path, the operating system's file ID, a botd tag in extended attributes and a content fingerprint, folder watching for open tasks, and `botd files`. botd keeps no copies. See [Files a task touched](plans/files.md).
- Optional forge settings that refresh the state of GitHub and GitLab pull requests.
- Archiving finished tasks after a delay, and `botd tasks archive`.
- The task search index, the `search_tasks` and `read_task` tools, `botd tasks search`, and the wire request.

### 6. Routines, webhooks and scripts

Repeated work runs as scripts, and bots wake only when needed.

- Script discovery, the script header, the `run_script` and `propose_script` tools, and `botd script`.
- Routines with schedule, webhook and event triggers, and the script-first gate.
- The webhook listener, off by default, with a secret per hook.
- `botd routines`, and run history on tasks.

### 7. Open protocol specifications

Anyone can write a front end or a server from the docs alone.

- The wire protocol and agent tool specifications, with overview, concepts, reference pages and validation cases.
- The conformance suite, runnable against any server.
- Remote attach: `botd bridge` over SSH, and paired TCP with TLS. Both built early.
- Client and memory server packages in Rust, TypeScript, Python and Go, with the TUI and botd-mem built on the Rust ones. Started early: [Client packages](./plans/sdks.md).
- A daemon's own key and name, and the address format in the protocol specifications.

### 8. Breadth

The [coding agent checklist](./plans/coding-parity.md) breaks this milestone into independently verifiable changes. Work on policy, Git recovery and conversation controls can proceed in parallel once their prerequisites pass.

- The Codex adapter.
- Git checkpoints, worktrees, diffs and revert.
- Profiles (presets for threads) and workflows.

### 9. First release

- User documentation in `docs/` for the Rust daemon and the protocol specifications.
- A Homebrew formula in `odonckers/tap`.
- Tag 0.1.0, with Owen's go-ahead.

### 10. Many daemons and shared bots

Your bots reach bots on your other daemons and on a team's, and everyone follows a shared bot from their own front end.

- Linking two daemons, with a one-time code and pinned keys, and `botd links` to list and remove links.
- Cross-daemon `message_bot`, `hand_off_task` and `escalate`, checked on both sides, with hops counted across daemons.
- Members of a daemon, their devices, and the bot-file rules for who may message, read, hand tasks to and answer a bot.
- Chats with a bot: a direct chat for each member, group chats of several people and one bot with a `reply` setting, a reach per person held by botd's own loop, and memory kept for the people in a chat. A household needs no daemon links, so these come first. See [Talking to a bot together](plans/chats.md).
- Shared threads: many members' front ends subscribed to one bot's thread, and a picker that spans daemons.
- A refusal to run a shared bot on a plan login, and the docs for running a team daemon on an API key.
- The daemon link and membership specifications, with validation cases.

### 11. A desktop for bots

A bot can do work that needs a screen, on a Linux desktop in a container, while you keep working.

- The `botd-desktop` image and its Containerfile, with `botd-desktopd` for screenshots and input, built and published by CI.
- Runtime discovery and `[desktop]` settings: runtime, image, size, network, idle stop and record.
- Desktops per bot with a home volume, throwaway desktops per task, and `botd status` showing both.
- The `desktop` tool kind and its tools on the agent tool endpoint, mapped by each harness adapter.
- `botd desktop list`, `view`, `exec`, `stop` and `reset`, with VNC on loopback and take-over that pauses the bot.
- The `exchange/` folder, desktop steps in the activity log, and `desktop` in `ask_before`.

### 12. Skills and the marketplace

You attach skills to bots, and install a bot, a team or a skill from a marketplace in one step.

- The `skills/` folder, `skills` in bot files, presets, `[threads]` and `[ask]`, and `botd skills`.
- Handing skills to each thread through the Claude and Codex adapters, with a per-thread skills folder.
- `propose_skill`, `[access] skills`, and approval and hashes for skills that carry scripts.
- The package and marketplace format in the published specifications, and `botd packages new`, `export` and `check`.
- `[marketplaces]`, `botd packages fetch`, `botd packages search`, `botd install` with `--show`, `--under` and `--as`, `installed.toml`, `botd packages update`, `botd uninstall` and `botd packages list`.
- The `odonckers/botd-marketplace` repository, made through `odonckers/infra`, with CI that runs `botd packages check` and posts the access summary, required reviews, and a first example package.

### 13. Mistral, ACP agents, pi and model APIs

You can run any bot or session on Mistral, through Mistral Vibe or straight against the Mistral API, and on a local model through Ollama.

- The `acp` harness: one adapter for Agent Client Protocol agents, with capabilities read from each agent's `initialize` reply, and a mapping table for agents botd knows.
- Mistral Vibe through `vibe-acp`: permission modes, models, `thinking`, resume, fork, `tools` and telemetry off, and the `mistral` profile known by name.
- The `pi` harness through `pi --mode rpc`, with sessions in a folder botd gives each profile and `full_access` only.
- Bitloop, modeled on pi: the agent loop, the conversation as a JSONL file in botd's data folder, steer, rollback, fork and compact, and approvals through the decision queue. Built.
- botd's own tools for Bitloop, by kind, with commands in the process ledger, and `search` scripts for `web`.
- The `mistral` and `openai` APIs, token counts per turn, and `[providers.mistral]` known by name. Built. The adapter reads each API's model list, but the harness interface has no call to show it in the picker yet.
- The spec changes: the `harness_acp`, `harness_pi` and `harness_botd` (now `harness_bitloop`) components, `no_unsolicited_egress` widened to the model APIs of configured providers, and the account-terms constraint reworded so plan logins stay in their CLI and API keys may be used directly.
