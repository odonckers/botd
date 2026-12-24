# botd

Follow [odonckers/conventions](https://github.com/odonckers/conventions) for the rules every odonckers repository shares. This file adds only this project's own.

botd is a backing daemon for bots that anyone, a person or an agent, can attach to: a Rust daemon that runs bots, tasks and sessions on its own agent loop with the inference provider each owner chooses, on any Agent Client Protocol agent, or, as fallbacks, on Claude Code and Codex, with a separate ratatui client. It is defined by open protocols that other daemons and front ends can implement. See `ROADMAP.md` for the plan.

The framing behind it: agents should be a part of the operating system, not shut inside one app, and people should be able to run their own system on inference they choose. The end goal to design for is a household's bots on a home server, such as one that keeps the family budget and that the kids can ask, safe because the owner holds the machine, the inference, the rules and the log (`docs/household.md`). The two promoted paths are the botd harness direct to a provider's API, and ACP agents. Claude Code and Codex, which do not speak ACP, are fallbacks for one person on their own machine. botd runs them as a service anyone can reach through open protocols and endpoints, and their memory belongs to the person or organization that owns the data. `docs/why.md` makes the case; keep the docs and the design true to it.

## Shape

- **Server.** `botd`, a long-lived daemon that owns bots, tasks, threads and sessions, harness adapters, the event store, git, checkpoints, scheduled tasks and workflows. Several clients can attach at once, locally or over the network.
- **Bots, tasks and sessions.** A bot is a named agent with memory. A task is a described chunk of work; the bot it is handed to coordinates it and starts as many threads as it needs. A session is one agent on one project, with no bot or task.
- **Memory.** Bots remember through a memory server, botd-mem by default, reached with Priming and the memory protocol. Both are specified in `docs/specs/`, and souls in `docs/souls.md`, so a bot's declaration, its soul and its memory are all defined here.
- **Protocols.** The wire protocol and the agent tool endpoint are open specifications. A change a front end or another server could observe is written into the specification first.
- **Command line.** `botd` is one binary: `botd serve` runs the daemon, and every other subcommand is a client of it, built on `botd-client`. A bare `botd` prints help.
- **TUI.** `botui`, the ratatui client, lives in [odonckers/pulse](https://github.com/odonckers/pulse) and uses `botd-client` for Wire and `botd-config` for hosts. This repository holds no front end.
- **Storage and config.** XDG directories under the name `botd`. The store format is botd's own. Every config key is documented in the config spec.

## Rules

- Keep Rust working as the release and fallback path. Evaluate Blood ports in [milestone order](https://github.com/odonckers/botd/issues/192) with the [pinned checks](./CONTRIBUTING.md#blood-checks). No Node, no Electron, no web or mobile front ends in this repository. Other front ends belong outside it, built on the published protocols.
- Only the docs site in `site/` uses Node. Blume renders `docs/` for botd.sh with `site/blume.config.ts` and `site/theme.css`. Node never ships with botd.
- No telemetry. Nothing leaves the machine unless the user configures it.
- Harness adapters share one interface designed for every harness. The botd harness comes first, then ACP agents; the fallbacks (pi, Claude Code, Codex) come after them, in docs and in the default order. ACP agents are full peers of the botd harness. Keep botd-loop a plain loop with no extras: features go in botd, where every harness reaches them through the agent tool endpoint (MCP). botd keeps its own loop for in-app use (the iOS app), approvals on every tool call, and a complete event log.
- Commit messages and pull request titles follow Conventional Commits. See `CONTRIBUTING.md`.

## Reference

- The repository table in `README.md` (Repositories) is the agreed split of botd across repositories, by layer. Put code in the repository whose job it fits, build only on the published packages and protocols of the layers below, and never read another repository's files. A change to the table needs the maintainer's approval. Keep the table identical in `docs/architecture.md`. Follow [the approved map](https://github.com/odonckers/botd/issues/193) for Blood ports. Only botd schedules work and commits decisions.
- The architecture spec in `.ael/` defines components, their boundaries and their behavior. `ael check` enforces it, and `ael contract <file>` shows what a file may do. A change to the spec needs the maintainer's approval.
- Documentation lives in `docs/`, as Markdown that reads the same on GitHub and on the site. Each page starts with a `title` in its front matter, and pages link to each other by file, as `./install.md`. The configuration reference, `docs/configuration.md`, is generated in part from the schema; rewrite its tables with `BOTD_BLESS=1 cargo test -p botd-config --test docs`. The manual pages in `man/man1/` are generated from the commands' clap definitions in `crates/botd/src/cli.rs`; rewrite them with `BOTD_BLESS=1 cargo test -p botd --test man` after changing a command, an option or its doc comment.
- Diagrams in `docs/` are Mermaid fences, never images of a flow. The crate map in `docs/architecture.md` is drawn from `.ael/`; redraw it with `.github/scripts/ael-diagram.sh` after a spec change, and CI fails when it is stale.
