# botd

Follow [odonckers/conventions](https://github.com/odonckers/conventions) for the rules every odonckers repository shares. This file adds only this project's own.

botd is a backing daemon for bots that anyone, a person or an agent, can attach to: a Blood daemon (`workspace.blood`, toolchain `0.0.22`) that runs bots, tasks and sessions with PostgreSQL persistence, open protocols (Wire v1, MCP, ACP), and pluggable front ends. See `ROADMAP.md` for the plan.

The framing behind it: agents should be a part of the operating system, not shut inside one app, and people should be able to run their own system on inference they choose. The end goal to design for is a household's bots on a home server, such as one that keeps the family budget and that the kids can ask, safe because the owner holds the machine, the inference, the rules and the log (`docs/household.md`). The two promoted paths are the botd harness direct to a provider's API, and ACP agents. Claude Code and Codex, which do not speak ACP, are fallbacks for one person on their own machine. botd runs them as a service anyone can reach through open protocols and endpoints, and their memory belongs to the person or organization that owns the data. `docs/why.md` makes the case; keep the docs and the design true to it.

## Shape

- **Server.** `botd`, a long-lived daemon that owns bots, tasks, threads and sessions, harness adapters, the event store, git, checkpoints, scheduled tasks and workflows. Several clients can attach at once, locally or over the network.
- **Bots, tasks and sessions.** A bot is a named agent with memory. A task is a described chunk of work; the bot it is handed to coordinates it and starts as many threads as it needs. A session is one agent on one project, with no bot or task.
- **Memory.** Bots remember through a separate memory server (`memd`), reached strictly via `memlib` using Priming and the memory protocol. Both are specified in `docs/specs/`, and souls in `docs/souls.md`, so a bot's declaration, its soul and its memory are all defined cleanly across the boundary.
- **Protocols.** The wire protocol and the agent tool endpoint are open specifications. A change a front end or another server could observe is written into the specification first.
- **Command line.** `botd` is one binary: `botd serve` runs the daemon, and every other subcommand is a client of it, built on `botlib`. A bare `botd` prints help.
- **TUI.** Pulse lives in [odonckers/pulse](https://github.com/odonckers/pulse) and Oxi in [odonckers/oxi](https://github.com/odonckers/oxi), both built on `botlib`. This repository holds no front end.
- **Storage and config.** XDG directories under the name `botd`. The store format is botd's own. Every config key is documented in the config spec.

## Rules

- **Workspace.** Pure Blood `0.0.22` workspace at the repository root (`workspace.blood`) with member packages `acp`, `auth`, `cli`, `daemon`, `daemon/qualification`, `engine`, `memory`, `replay`, `store`, and `supervisor`. Canonical Wire v1 schemas live in `protocol/` and golden fixtures live in `tests/golden/`. Run `bash tests/verify.sh` to verify dependencies, typechecking, VM tests, native builds, and live Wire v1 checks against a disposable PostgreSQL 17 cluster. No Node, no Electron, no web or mobile front ends in this repository. Other front ends belong outside it, built on the published protocols.
- Only the docs site in `site/` uses Node. Blume renders `docs/` for botd.sh with `site/blume.config.ts` and `site/theme.css`. Node never ships with botd.
- No telemetry. Nothing leaves the machine unless the user configures it.
- Harness adapters share one interface designed for every harness: `opencode` (ACP), `codex`, `claude`, and `botd`'s native direct-inference loop. Coordinator features live in `botd` behind the loopback HTTP MCP agent tool endpoint so every harness reaches them uniformly.
- Commit messages and pull request titles follow Conventional Commits. See `CONTRIBUTING.md`.

## Reference

- The repository table in `README.md` (Repositories) is the agreed split of botd across repositories, by layer. Put code in the repository whose job it fits, build only on the published packages and protocols of the layers below, and never read another repository's files. Track phases and handoffs on [Roadmap & Handoff #264](https://github.com/odonckers/botd/issues/264). Only botd schedules work and commits decisions.
- Documentation lives in `docs/`, as Markdown that reads the same on GitHub and on the site. Each page starts with a `title` in its front matter, and pages link to each other by file, as `./install.md`.
- Diagrams in `docs/` are Mermaid fences, never images of a flow.
- Verification uses `tests/verify.sh` (see `.claude/skills/verify/SKILL.md`).
