---
title: botui and one botd command
description: "The plan to move the TUI into its own repo, botd-tui, built only on botd-client, and to fold the bot command into botd."
---

> **Planned.** This page describes a change that starts after the 0.2.0 release. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today.

botd ships two binaries that talk to the daemon: `botd`, which runs it, and `bot`, the command line and the TUI in one. That puts a front end inside the daemon's repo and gives one tool two names. This plan splits them along the line that matters:

- **botd** is the daemon and its whole command line. `botd serve` runs the daemon. Every other subcommand is a thin client over `botd-client`, as `bot` is today.
- **botui** is the terminal client, in its own repo, `odonckers/botd-tui`, and its command is `botui`. Every botd repo and crate starts with `botd-`; the command gets the short name you type. It is built only on `botd-client`, the Rust client package, with no other way into botd. That makes it a front end you use and the worked example of how to write one.

The `bot` command goes away.

## Why

- **The daemon ships no front end.** botd's repo holds the daemon, its protocols, its packages and its command line. Every front end, the one we write included, lives outside it and gets no more than any other front end gets.
- **The SDK proves itself.** If botui needs something `botd-client` lacks, the gap is in the package and gets fixed there, in the open, for every front end. Today the TUI shares a workspace with the server and could lean on it without anyone seeing.
- **A real example.** Someone writing a front end gets pointed at botui: a full program, on the published crate, that keeps up with the protocol.
- **One name for the daemon's tools.** Scripts, routines and bots call `botd <command>`. There is no second binary to explain.

A command line stays because scripts, routines, launchers and bots all need one, and it belongs with the daemon it drives. Folding it into `botd` follows Ollama, where `ollama serve` runs the server and every other command is a client of it. The other common shape, `tailscale` beside `tailscaled`, keeps the two names this plan removes.

## The shape after

```mermaid
flowchart LR
  subgraph botd_repo["odonckers/botd"]
    daemon["botd serve"]
    cli["botd ask, run, log, ..."]
    client["botd-client"]
    botmemd["botmemd"]
  end
  subgraph botui_repo["odonckers/botd-tui"]
    botui["botui"]
  end
  raycast["botd-raycast"] --> sdk["botd-sdk (TypeScript)"]
  botui --> client
  cli --> client
  client -- "wire protocol" --> daemon
  sdk -- "wire protocol" --> daemon
  daemon --> botmemd
```

botui depends on the `botd-client` crate from crates.io, at a version that names the protocol it speaks. It never depends on `botd-server`, `botd-engine` or any crate the client does not re-export.

## Commands

| Today | After |
| --- | --- |
| `botd` (runs the daemon) | `botd serve`. `botd` alone prints help. |
| `botd service`, `botd status` | Unchanged. |
| `bot` (opens the TUI on the default bot) | `botui` |
| `bot attach <bot>`, `--session`, `--thread` | `botui attach <bot>`, `--session`, `--thread` |
| `bot ask` that goes on in the TUI | `botui ask`. `botd ask` answers, prints the thread and exits. |
| `bot ask`, `new`, `sessions`, `session`, `bots`, `run`, `capture`, `tasks`, `task`, `decide`, `memory`, `log`, `backup`, `restore`, `paths`, `project`, `soul`, `config`, `bridge`, `help` | The same subcommand under `botd`, as `botd ask`, `botd run`, and so on. |
| `bot --host <name>` | `botd --host <name>` and `botui --host <name>` |
| `bot help --agent` | `botd help --agent` |

No two subcommands clash: `botd` today has only `service` and `status`, and `bot` has neither.

There is no `bot` shim. botd is before 1.0 and has one daily user, so a clean break with a clear changelog entry costs less than a wrapper that has to be removed later.

## Configuration

The TUI's tables leave botd's `config.toml` and go to botui's own file, `$XDG_CONFIG_HOME/botui/config.toml`:

| Table | Goes to |
| --- | --- |
| `[tui]` | botui |
| `[keys]` | botui |
| `[tools]` | botui |
| `[notifications]` (the TUI's own) | botui |
| `[hosts]` | Stays in botd. Every client reads it, botui through `botd-client`. |
| `[notify]` and everything else | Stays in botd. The daemon reads it. |

botd's loader already rejects unknown keys. For one release it names the four tables when it meets them and says where they went, so an old file fails with a fix in the message instead of a bare "unknown key". botui documents its keys the same way botd does: a reference page generated in part from its schema.

## botui

`odonckers/botd-tui` starts from `crates/botd-tui` with its history, cut out of botd with `git filter-repo`, so blame and log still work. It then gains:

- A `botui` binary with `attach`, `ask` and `--host`, and nothing else. Anything that does not need a screen stays a `botd` subcommand.
- Its own config loader for the four tables above.
- Autostart through the package: when no local daemon answers, botui passes `botd serve` as the autostart command, as the client packages allow. With no `botd` on `PATH` it says so and points at `[hosts]`.
- CI that builds botd at the commit in `protocol/SOURCE` and runs the TUI tests against it, as botd-sdk and botd-raycast do.
- A README section, "How botui uses botd-client", that walks through connecting, views and commands with links into the code. botd's [Write a front end](../docs/protocols/front-end.md) links to it.

## What it touches

| Area | Change |
| --- | --- |
| botd crate | Drop the `bot` binary and move its subcommands under `botd`. Add `serve`. Drop `botd-tui` from the workspace and the `botd` crate's dependencies. |
| `botd-config` | Remove `[tui]`, `[keys]`, `[tools]` and `[notifications]`, with the moved-table message. Regenerate `docs/configuration.md`. |
| `botd-client` | The autostart default runs `botd serve`, since `botd` alone no longer serves. Publish whatever the TUI used from inside the workspace and the client does not expose yet, found by building botui against the published crate. Any wire change is written into the spec first. |
| The agent skill | `crates/botd-engine/src/skill.rs` and `botd help --agent` name `botd`. Every bot's skill text changes on its next session. |
| Server and harnesses | Comments and messages that name `bot`, such as the `XDG_*` note in `serve.rs`. |
| User services | systemd `ExecStart` and the launchd `ProgramArguments` run `botd serve`. `botd service install` rewrites them, so the upgrade note says to run it once. |
| Docker | The image ships `botd` and `botmemd` only, and the entrypoint runs `botd serve`. Bridge routes in the docs become `ssh nas botd bridge`. |
| Install script | `install.sh` installs `botd` and `botmemd`, and removes a `bot` it finds in the same folder. botd-tui gets its own `install.sh` in its repo. The Windows `install.ps1` and winget work follow the same split. |
| Homebrew | `Formula/botd.rb` installs `botd` and `botmemd`. A new `Formula/botd-tui.rb` installs `botui` and does not require botd, so a laptop can attach to a NAS without a local daemon. Install docs show `brew install odonckers/tap/botd odonckers/tap/botd-tui`. |
| crates.io | The `botd-tui` crate keeps its name and moves to the new repo, now with the `botui` binary, so `cargo install botd-tui` installs `botui`. botd stops publishing it. |
| Release flow | botd-tui gets the same release workflow as botd: `chore: version X.Y.Z` on main, archives for four targets, the tap formula, the crate. The infra side is [odonckers/infra#47](https://github.com/odonckers/infra/pull/47). |
| Rex | botui's new-tab key runs `rex run -- botui attach ...`, and resume records `botui` argv. The capture key in a Rex `init.lua` calls `botd capture`. Tabs resumed from an old record fail once and are reopened by hand. |
| botd-sdk | The README and Go docs name `ssh nas botd bridge`. CI and tests drop `BOT_BIN` for `BOTD_BIN`. The rule "no shelling out to `bot`" names `botd`. |
| botd-raycast | CI and tests drop `BOT_BIN`. The extension already speaks the wire protocol and calls no binary. |
| `.ael/` | The `tui` component leaves the spec, and the `cli` component describes the `botd` subcommands and `serve`. The crate map in `docs/architecture.md` is redrawn. This needs the maintainer's approval. |
| Docs | `docs/commands.md` becomes the `botd` reference. TUI keys, panes and Rex move to botui's docs, and botd.sh keeps one page on botui that links there. Every `bot ...` in `docs/`, the README, ROADMAP and the site changes to `botd ...` or `botui ...`. |
| odonckers/dev | botd-tui is listed so its work is written up on odonckers.dev. |

## Order of work

Each step ends in a state that builds, passes CI and can ship.

1. **Infra.** Create `odonckers/botd-tui` and make it a release publisher ([infra#47](https://github.com/odonckers/infra/pull/47)). Can land now.
2. **botui on the published client.** Copy `crates/botd-tui` with its history into the new repo, add the binary, its config and CI, and build against `botd-client` from crates.io. Every gap this finds becomes a `botd-client` change in botd first. botd still ships its own TUI at this point, so nothing breaks.
3. **One botd command.** In botd: `botd serve`, the `bot` subcommands under `botd`, the TUI crate and tables removed, services, Docker, install script, agent skill, `.ael/` and docs. This is the breaking change.
4. **Release together.** botd 0.3.0 and botui 0.1.0, with the tap formulas for both and the crates. The changelog's upgrade note says: run `botd service install` again, move `[tui]`, `[keys]`, `[tools]` and `[notifications]` to botui's config, and change `bot` to `botd` or `botui` in scripts, bridge routes and Rex.
5. **Follow-ups.** botd-sdk and botd-raycast drop `BOT_BIN` and name `botd bridge`. The Windows installer and winget follow.

Steps 2 to 5 wait until 0.2.0 has shipped and is in daily use.

## Gates

- Step 3 is a breaking change and changes `.ael/`. It merges only with Owen's yes.
- Step 4 is a tag and a release on both repos and needs Owen's go-ahead, as every release does.
- Owen approves each release run in the `release` environment, as today.

## Decisions taken by default

Each can be undone before step 3 merges.

- **`botd` alone prints help.** It no longer runs the daemon, so a stray `botd` in a terminal never starts a second server. To undo: keep the bare command running `serve`.
- **No `bot` shim.** To undo: ship a `bot` that prints the new command and exits, for one release.
- **The `botd-tui` formula does not depend on botd.** To undo: add `depends_on "odonckers/tap/botd"`.
- **botui's docs live in its repo**, with one page on botd.sh. To undo: have the site build pull botui's `docs/` at a pinned tag.
- **The interactive part of `bot ask` moves to `botui ask`.** `botd ask` stays one-shot and prints the thread to resume. To undo: have `botd ask` run `botui` when it is on `PATH`.
