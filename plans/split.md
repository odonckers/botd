---
title: botd-tui, botd-mem, botd-loop and one botd command
description: "The plan to move the TUI, the memory server and botd's own agent loop into their own repos, each built only on a published botd package, to fold the bot command into botd, and to give each repo its own docs site at <project>.botd.sh."
---

> **Historical plan.** The [current component map](../docs/architecture.md#repositories) lists the repositories, commands and distribution status. The earlier names and proposed steps below describe the original plan.

botd ships its own agent loop, Bitloop, as crates in its workspace, and three binaries: `botd`, which runs the daemon, `bot`, the command line and the TUI in one, and `botmemd`, the memory server. That puts a front end and a memory server inside the daemon's repo and gives the daemon's tools two names. This plan splits them along the lines that matter:

- **botd** is the daemon and its whole command line. `botd serve` runs the daemon. Every other subcommand is a thin client over `botd-client`, as `bot` is today.
- **botui** is the terminal client, in its own repo, `odonckers/botd-tui`, and its command is `botui`. Every botd repo and crate starts with `botd-`; the command gets the short name you type. It is built only on `botd-client`, the Rust client package, with no other way into botd. That makes it a front end you use and the worked example of how to write one.
- **botd-mem** is the memory server botd uses by default, today's botmemd, renamed. It moves to its own repo, `odonckers/botd-mem`, built only on `botd-memory-server`, the memory protocol package. It runs on its own, for botd or for any program that speaks the memory protocol, and it is the worked example of a memory server.
- **botd-loop** is botd's own agent loop, today's Bitloop, under the name of its repo, `odonckers/botd-loop`. The Bitloop name goes away. botd runs every bot on it as a package from crates.io, through a thin adapter, and a phone app uses the same package with no daemon.

The `bot` command goes away. The memory protocol, Priming, the `botd-memory-server` package and `botd memory check` stay in botd, because they define what any memory server must do.

## Why

- **The daemon ships no front end.** botd's repo holds the daemon, its protocols, its packages and its command line. Every front end, the one we write included, lives outside it and gets no more than any other front end gets.
- **The SDK proves itself.** If botui needs something `botd-client` lacks, the gap is in the package and gets fixed there, in the open, for every front end. Today the TUI shares a workspace with the server and could lean on it without anyone seeing.
- **Memory that stands alone.** A memory server is a separate program behind an open protocol. Shipping the default one from its own repo shows that, lets it run without botd, and keeps botd from reaching into its files.
- **botd eats its own loop.** botd uses botd-loop exactly as any other program would, from the published crate. A change the loop needs is a change anyone gets.
- **A real example.** Someone writing a front end gets pointed at botui, and someone writing a memory server at botd-mem: a full program, on the published crate, that keeps up with the protocol.
- **One name for the daemon's tools.** Scripts, routines and bots call `botd <command>`. There is no second binary to explain.

A command line stays because scripts, routines, launchers and bots all need one, and it belongs with the daemon it drives. Folding it into `botd` follows Ollama, where `ollama serve` runs the server and every other command is a client of it. The other common shape, `tailscale` beside `tailscaled`, keeps the two names this plan removes.

## The shape after

```mermaid
flowchart LR
  subgraph botd_repo["odonckers/botd"]
    daemon["botd serve"]
    cli["botd ask, run, log, ..."]
    client["botd-client"]
    mempkg["botd-memory-server"]
  end
  subgraph loop_repo["odonckers/botd-loop"]
    agentloop["botd-loop"]
    swift["BotdLoop (Swift)"]
  end
  daemon --> agentloop
  swift --> agentloop
  subgraph mem_repo["odonckers/botd-mem"]
    mem["botd-mem"]
  end
  subgraph botui_repo["odonckers/botd-tui"]
    botui["botui"]
  end
  raycast["botd-raycast"] --> sdk["botd-sdk (TypeScript)"]
  botui --> client
  cli --> client
  client -- "wire protocol" --> daemon
  sdk -- "wire protocol" --> daemon
  daemon -- "memory protocol" --> mem
  mem --> mempkg
```

botui depends on the `botd-client` crate from crates.io, at a version that names the protocol it speaks. It never depends on `botd-server`, `botd-engine` or any crate the client does not re-export. botd-mem depends the same way on `botd-memory-server` alone.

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
| `botmemd` (runs the memory server) | `botd-mem serve`. `botd-mem` alone prints help. |
| `botmemd service install`, `uninstall` | `botd-mem service install`, `uninstall` |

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
| `[botmemd]` | botd-mem, as `$XDG_CONFIG_HOME/botd-mem/config.toml`, without the table header. |
| `[memory]` | Stays in botd. It says which memory server botd uses, and defaults to botd-mem's socket. |
| `[notify]` and everything else | Stays in botd. The daemon reads it. |

botd's loader already rejects unknown keys. For one release it names the five tables when it meets them and says where they went, so an old file fails with a fix in the message instead of a bare "unknown key". botui documents its keys the same way botd does: a reference page generated in part from its schema.

## botui

`odonckers/botd-tui` starts from `crates/botd-tui` with its history, cut out of botd with `git filter-repo`, so blame and log still work. It then gains:

- A `botui` binary with `attach`, `ask` and `--host`, and nothing else. Anything that does not need a screen stays a `botd` subcommand.
- Its own config loader for the four tables above.
- Autostart through the package: when no local daemon answers, botui passes `botd serve` as the autostart command, as the client packages allow. With no `botd` on `PATH` it says so and points at `[hosts]`.
- CI that builds botd at the commit in `protocol/SOURCE` and runs the TUI tests against it, as botd-sdk and botd-raycast do.
- A README section, "How botui uses botd-client", that walks through connecting, views and commands with links into the code. botd's [Write a front end](../docs/protocols/front-end.md) links to it.

## botd-mem

`odonckers/botd-mem` starts from `crates/botmemd` with its history, cut out the same way. It then gains:

- A `botd-mem` binary with `serve`, `service install`, `service uninstall`, `backup` and `restore`. The service code it shares with botd today is copied, not shared, since it is small and each program owns its own unit.
- Its own config and paths under the name `botd-mem`: `$XDG_CONFIG_HOME/botd-mem/`, `$XDG_DATA_HOME/botd-mem/`, `$XDG_STATE_HOME/botd-mem/` and the socket in `$XDG_RUNTIME_DIR/botd-mem/`. On its first start it moves botmemd's folders from under `botd` when the new ones do not exist yet, and logs each move. A second start finds nothing to move.
- No dependency on `botd-config`. It reads only its own file.
- CI that runs `botd memory check` against it, from botd at the commit in `protocol/SOURCE`, so the default server always passes the conformance test every memory server faces.
- A README section, "How botd-mem uses botd-memory-server". botd's [Write a memory server](../docs/protocols/memory-server.md) links to it.

botd still installs and starts it by default, so memory works with no setup:

- `[memory]` defaults to botd-mem's socket. botd learns nothing else about it.
- When `[memory]` names that default socket, nothing answers and there is no user service, botd starts `botd-mem serve` from `PATH`, as it starts botmemd from beside itself today.
- `botd service install` also runs `botd-mem service install` when botd-mem is on `PATH`, and `botd service restart` restarts both. botd calls botd-mem's command; it does not write botd-mem's unit itself.
- `botd status` reports the memory server by asking it over the memory protocol, the same way for botd-mem or any other server.
- `botd backup` no longer copies memory files, because botd no longer knows where a memory server keeps them. It prints which memory server is in use and, for botd-mem, the `botd-mem backup` command.

## botd-loop

Bitloop is already split from botd: the `bitloop` and `bitloop-tools` crates know nothing about botd, and `botd-harness-bitloop` adapts them to botd's harness interface. This step moves the two library crates out and renames everything that says Bitloop.

| Today | After |
| --- | --- |
| `bitloop` crate, in botd | `botd-loop` crate, in `odonckers/botd-loop` |
| `bitloop-tools` crate, in botd | `botd-loop-tools`, in `odonckers/botd-loop` |
| `botd-harness-bitloop` adapter, in botd | `botd-harness-botd`, in botd |
| `harness = "bitloop"` | `harness = "botd"`. A config with `"bitloop"` fails to load with a message that names the new value. |
| `bitloop/` and the `Bitloop` Swift package, in botd-sdk | `botd-loop-ffi` and the `BotdLoop` Swift package, at the root of `odonckers/botd-loop` |
| `docs/specs/conversation.md`, in botd | The conversation format moves with the loop that writes it, to botd-loop's docs. botd's page on harnesses links to it. |
| `plans/bitloop.md` | Moves to botd-loop. |

The `botd-harness` crate, the interface every adapter implements, keeps its name and stays in botd.

botd depends on `botd-loop` and `botd-loop-tools` by version from crates.io. Work that spans both repos uses a `[patch.crates-io]` entry pointing at a local checkout, which is never committed. botd-loop's CI runs the loop's own tests and, on a pinned botd commit, botd's adapter tests against the branch, so a loop change that breaks botd shows before it is released.

What stays where it is:

- **botd-sdk keeps the Swift botd client** that talks to daemons over the wire protocol. It is a client package like the TypeScript, Python and Go ones. Only the loop's Swift package moves.
- **Paired TCP and TLS stay in botd**, as part of the daemon and `botd-client`.
- **The provider settings stay in botd's config.** botd reads `[providers.<provider>]` and hands the loop a provider value. The package reads no config file.

## Docs sites

> **Superseded.** The manual and shared styling stay in botd. The separate documentation package and site rollout below, including their later checklist entries, are retired. See [the current repository map](../docs/architecture.md#repositories).

Every repo in the family gets its own docs site, built and deployed on its own, in the same look as botd.sh, and every site links to the others:

| Repo | Site |
| --- | --- |
| botd | botd.sh |
| botd-tui | tui.botd.sh |
| botd-mem | mem.botd.sh |
| botd-loop | loop.botd.sh |
| botd-sdk | sdk.botd.sh |
| botd-raycast | raycast.botd.sh |

Each repo keeps its pages in `docs/` as Markdown that reads the same on GitHub, and a `site/` folder that builds them with Blume, as botd does today. A repo deploys only its own site, from its own workflow, when its own `docs/` changes. A broken build in one repo never takes down another site.

The shared look lives in one place: a new repo, `odonckers/botd-docs`, that publishes an npm package, `@botd/docs`. It holds what `site/` in botd holds today and every site needs: `theme.css`, the ANSI themes, the fonts, the logo, the Mermaid component, and the Blume settings they share. It also holds the list of sites, which every site draws as links in its header, so the sites link to each other from one list. A site's own `blume.config.ts` names only its title, its description, its repo and its sidebar, and takes the rest from the package. A change to the look is one release of `@botd/docs` and a version bump in each repo, which Dependabot or Renovate can open.

Until the npm `@botd` scope exists, the sites take the package straight from Git at a tag (`github:odonckers/botd-docs#v0.1.0`). Nothing else changes when it moves to npm.

Each install script is served by its own site: `botd.sh/install.sh` installs botd and botd-mem, and `tui.botd.sh/install.sh` installs botui.

botd.sh keeps one short page for each other project that says what it is and links to its site. Pages that move, such as `docs/botmemd.md` and the TUI keys, leave redirects in botd's Blume config to their new home, so old links still work.

Each new site needs, through infra: a Pages entry in `services/github/repos/pages.tf` with its `cname`, and a `CNAME` record to `odonckers.github.io` in `services/cloudflare/dns/site_botd.tf`, DNS-only, as for botd.sh. botd.sh is already verified with GitHub, which covers its subdomains. Each one lands with its site's first deploy, not before, so no name ever points at an empty site.

## What it touches

| Area | Change |
| --- | --- |
| botd crate | Drop the `bot` binary and move its subcommands under `botd`. Add `serve`. Drop `botd-tui` from the workspace and the `botd` crate's dependencies. |
| `botd-config` | Remove `[tui]`, `[keys]`, `[tools]`, `[notifications]` and `[botmemd]`, and botmemd's paths, with the moved-table message. The `[memory]` default names botd-mem's socket. Regenerate `docs/configuration.md`. |
| botd crate, memory | Drop the `botmemd` binary and the `botmemd` crate. Autostart, `service install`, `status` and `backup` change as described under botd-mem. `botd memory check` stays. |
| `botd-memory-server` | Publish it to crates.io (it is not published yet) at a version that names the memory protocol it serves. |
| `botd-client` | The autostart default runs `botd serve`, since `botd` alone no longer serves. Publish whatever the TUI used from inside the workspace and the client does not expose yet, found by building botui against the published crate. Any wire change is written into the spec first. |
| The agent skill | `crates/botd-engine/src/skill.rs` and `botd help --agent` name `botd`. Every bot's skill text changes on its next session. |
| Server and harnesses | Comments and messages that name `bot`, such as the `XDG_*` note in `serve.rs`. |
| User services | systemd `ExecStart` and the launchd `ProgramArguments` run `botd serve`. `botd service install` rewrites them, so the upgrade note says to run it once. |
| Docker | The image ships `botd` and `botd-mem`, the latter taken from botd-mem's release at a pinned version, and the entrypoint runs `botd-mem serve` and `botd serve`. Compose still brings the memory server with botd. Bridge routes in the docs become `ssh nas botd bridge`. |
| Install script | `install.sh` installs `botd` and, from botd-mem's latest release, `botd-mem`, and removes a `bot` or `botmemd` it finds in the same folder. botd-tui gets its own `install.sh` in its repo. The Windows `install.ps1` and winget work follow the same split. |
| Homebrew | `Formula/botd.rb` installs `botd` and `depends_on "odonckers/tap/botd-mem"`, so `brew install odonckers/tap/botd` still brings memory. A new `Formula/botd-mem.rb` installs `botd-mem`. A new `Formula/botd-tui.rb` installs `botui` and does not require botd, so a laptop can attach to a NAS without a local daemon. Install docs show `brew install odonckers/tap/botd odonckers/tap/botd-tui`. |
| crates.io, loop | `botd-loop` and `botd-loop-tools` publish from botd-loop, and `bitloop` and `bitloop-tools` get one last release whose README points there. botd publishes `botd-harness-botd` in place of `botd-harness-bitloop`. The Swift package releases from botd-loop with an XCFramework attached. |
| crates.io | The `botd-tui` crate keeps its name and moves to the new repo, now with the `botui` binary, so `cargo install botd-tui` installs `botui`. botd stops publishing it. botd-mem publishes as `botd-mem` (the name is free). `botmemd` gets one last release whose README points to botd-mem. |
| Release flow | botd-tui and botd-mem each get the same release workflow as botd: `chore: version X.Y.Z` on main, archives for four targets, the tap formula, the crate. The infra side is [odonckers/infra#47](https://github.com/odonckers/infra/pull/47). |
| Rex | botui's new-tab key runs `rex run -- botui attach ...`, and resume records `botui` argv. The capture key in a Rex `init.lua` calls `botd capture`. Tabs resumed from an old record fail once and are reopened by hand. |
| botd-sdk | The README and Go docs name `ssh nas botd bridge`. CI and tests drop `BOT_BIN` for `BOTD_BIN`. The rule "no shelling out to `bot`" names `botd`. |
| botd-raycast | CI and tests drop `BOT_BIN`. The extension already speaks the wire protocol and calls no binary. |
| `.ael/` | The `tui` and `botmemd` components leave the spec, `bitloop` and `bitloop_tools` leave it as outside crates, `harness_bitloop` becomes `harness_botd`, `memory_server_package` stays, and the `cli` component describes the `botd` subcommands and `serve`. The crate map in `docs/architecture.md` is redrawn. This needs the maintainer's approval. |
| Docs | `docs/commands.md` becomes the `botd` reference. TUI keys, panes and Rex move to botd-tui's docs, and `docs/botmemd.md` moves to botd-mem's. botd.sh keeps one page on each that links there. `docs/specs/memory.md` and `docs/specs/priming.md` stay and name botd-mem as the default server. Every `bot ...`, `botmemd` and Bitloop in `docs/`, the README, ROADMAP and the site changes to `botd ...` or `botui ...`. |
| Docs sites | `odonckers/botd-docs` and `@botd/docs`. botd's `site/` drops what moves into the package. botd-sdk and botd-raycast each gain `docs/` and `site/`. Infra adds a Pages entry and a DNS record per site, and a release publisher with `npm` for botd-docs. |
| Man pages | Once botd PR 112 lands, the `bot` subcommands move under `botd::cli::botd` and `bot` leaves `botd::cli::commands()`; re-bless with `BOTD_BLESS=1 cargo test -p botd --test man`, and pages become `botd-run.1` and so on. botd-tui and botd-mem copy `tests/man.rs` and the `clap_mangen` dev-dependency, and keep the shipping lines: the tarball packs `man/`, the formula installs `man1`, install.sh copies `man/man1`, and the Dockerfile copies them. install.sh removes old `bot*.1` and `botmemd*.1` pages beside the ones it installs. |
| odonckers/dev | botd-tui, botd-mem and botd-loop are listed so its work is written up on odonckers.dev. |

## Order of work

Each step ends in a state that builds, passes CI and can ship.

1. **Infra.** Create `odonckers/botd-tui` and `odonckers/botd-mem` and make each a release publisher ([infra#47](https://github.com/odonckers/infra/pull/47), merged). `odonckers/botd-loop` follows the same way ([infra#48](https://github.com/odonckers/infra/pull/48)), a publisher with `cargo` and no Homebrew, since it is a library.
2. **botui on the published client.** Copy `crates/botd-tui` with its history into the new repo, add the binary, its config and CI, and build against `botd-client` from crates.io. Every gap this finds becomes a `botd-client` change in botd first. botd still ships its own TUI at this point, so nothing breaks.
3. **botd-mem on the published package.** The same for botmemd: copy it with its history, rename it, give it its own config and paths with the one-time move, and pass `botd memory check` in CI. botd still ships botmemd, so nothing breaks.
4. **botd-loop on its own.** Copy `crates/bitloop` and `crates/bitloop-tools` with their history, and botd-sdk's `bitloop/` with its history and the `Bitloop` part of its `Package.swift`, into the new repo, under the new names. Publish `botd-loop` and `botd-loop-tools` 0.3.0, in step with botd's next version. botd still builds its own copies until step 5, so nothing breaks.
5. **One botd command.** In botd: `botd serve`, the `bot` subcommands under `botd`, the TUI and botmemd crates and their tables removed, botd-mem as the default memory server, the loop taken from crates.io with the renames above and `harness = "botd"`, services, Docker, install script, agent skill, `.ael/` and docs. This is the breaking change.
6. **Release together.** botd 0.3.0, botd-tui 0.1.0 and botd-mem 0.1.0, with the tap formulas and the crates. botd-loop 0.3.0 is already out from step 4. botd-mem goes first, since the botd formula depends on it. The changelog's upgrade note says: run `botd service install` again, move `[tui]`, `[keys]`, `[tools]` and `[notifications]` to botui's config and `[botmemd]` to botd-mem's, change `bot` to `botd` or `botui` in scripts, bridge routes and Rex, and change `harness = "bitloop"` to `harness = "botd"`.
7. **Follow-ups.** botd-sdk drops `bitloop/` and the `Bitloop` product from its `Package.swift`, keeping its Swift botd client, and botd-sdk and botd-raycast drop `BOT_BIN` and name `botd bridge`. The Windows installer and winget follow.

The docs sites run beside these steps and need not wait for 0.2.0, since none of them changes how botd runs:

- **Shared look.** Create `odonckers/botd-docs` through infra, move botd's theme into `@botd/docs`, and switch botd.sh to it. botd.sh must look the same before and after, checked with screenshots of the same pages.
- **One site per repo.** raycast.botd.sh and sdk.botd.sh from their repos' docs, each with its infra PR for Pages and DNS. tui.botd.sh, mem.botd.sh and loop.botd.sh come with steps 2 to 4, once those repos hold code.

Steps 2 to 7 wait until 0.2.0 has shipped and is in daily use.

## Gates

- Step 5 is a breaking change and changes `.ael/`. It merges only with Owen's yes.
- Step 4 publishes new crates, and step 6 tags and releases three repos. Each needs Owen's go-ahead, as every release does.
- Owen approves each release run in the `release` environment, as today.

## Decisions taken by default

Each can be undone before step 5 merges.

- **`botd` alone prints help.** It no longer runs the daemon, so a stray `botd` in a terminal never starts a second server. To undo: keep the bare command running `serve`.
- **No `bot` shim.** To undo: ship a `bot` that prints the new command and exits, for one release.
- **The `botd-tui` formula does not depend on botd.** To undo: add `depends_on "odonckers/tap/botd"`.
- **botui's docs live in its repo**, with one page on botd.sh. To undo: have the site build pull botui's `docs/` at a pinned tag.
- **The interactive part of `bot ask` moves to `botui ask`.** `botd ask` stays one-shot and prints the thread to resume. To undo: have `botd ask` run `botui` when it is on `PATH`.
- **The binary is `botd-mem`, like the repo.** It is a daemon you rarely type, so the full name costs little and says what it is. To undo: name the binary `botmem` and keep the repo and crate `botd-mem`.
- **botd-mem keeps its files under its own name** and moves botmemd's once. To undo: keep reading botmemd's folders under `botd`.
- **The shared look is a package in its own repo, `odonckers/botd-docs`.** One place to change the look, and botd's repo holds only botd's docs. To undo: keep the theme in botd's `site/` and have the other sites take it from botd by Git tag.
- **Each site is a subdomain of botd.sh on GitHub Pages**, like botd.sh. To undo: put the sites under paths of botd.sh, built together, which brings back one deploy for all.
- **`botd backup` leaves memory to the memory server.** To undo: have `botd backup` run `botd-mem backup` into the same folder when botd-mem is the server in use.
- **Agents change botd-mem's settings by editing its file**, since `botd config` no longer covers `[botmemd]`, and the yes those changes needed goes with it. To undo: give botd-mem a `configure` call in the memory protocol, checked by botd's `[access]`.
- **The conversation format spec moves with the loop.** The loop writes the files, so its repo defines them. To undo: keep `docs/specs/conversation.md` in botd as a spec of what botd stores.
- **The Swift package is `BotdLoop`.** To undo: pick another product name before its first release; no Swift release has gone out yet.
