---
title: Install botd
description: Choose a published botd release or a source build, check your CLI version, start the daemon and open a conversation from a terminal.
---

**Check which Rust CLI you have.** The [v0.2.0 release](https://github.com/odonckers/botd/releases/tag/v0.2.0) includes the separate `bot` command. Current source uses `botd` for commands and `botui` for the terminal. Both builds can report 0.2.0. Run `botd --help` and look for the `serve` subcommand to identify the newer CLI.

| Goal | Start here |
| --- | --- |
| Use the published release | [Script](#install-with-the-script), [Homebrew](#install-with-homebrew), [Cargo](#install-with-cargo) or [Docker](./docker.md), then the [v0.2.0 guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start) |
| Follow the current source examples | [Build from source](#build-from-source), then [install the memory server](#install-the-memory-server) and [choose a client](./clients.md) |
| Move an existing setup | [Review the changes](./upgrading.md) and [back up](./backup.md) first |

## What you need

- **macOS or Linux**, on Intel or Arm.
- **PostgreSQL 16 or newer.** botd keeps its history in a PostgreSQL database it runs itself, in its own data folder, so it needs the programs and not a running server. Homebrew installs them with botd. Elsewhere install them yourself: `sudo apt install postgresql` on Debian and Ubuntu, `sudo dnf install postgresql-server` on Fedora. botd looks in the usual places and in Homebrew's `postgresql@*/bin`. To use another folder, or your own server, see [`[store]`](./configuration.md#store).
- **A model to think with.** Either an API key for an inference provider, such as Mistral, Fireworks or any OpenAI-compatible server, or a local server such as Ollama, which needs no key. Or a harness you already use, such as [Claude Code](https://code.claude.com), installed and signed in. [Harnesses](./harnesses.md) compares them, and [Set up your bots](./setup.md) connects the first one.

## Install with the script

Read the [install script](https://github.com/odonckers/botd/blob/main/site/public/install.sh) first. From a checkout containing this version of the script, install the published Rust bundle in its own directory and check the commands without starting a service.

```sh
prefix="$HOME/.local/botd-0.2.0"
BOTD_VERSION=0.2.0 BOTD_INSTALL_DIR="$prefix/bin" sh site/public/install.sh
"$prefix/bin/botd" --version
"$prefix/bin/bot" --help
```

To use it in this shell, run `export PATH="$prefix/bin:$PATH"` and follow the [v0.2.0 guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start). To switch back, open a new shell with your previous PATH. Keep each version in a separate directory and [back up your data](./backup.md) before changing services.

The script checks the release SHA-256 and requires glibc on Linux. Without overrides it downloads the latest release, installs commands in `$XDG_BIN_HOME` or `~/.local/bin` and puts any manuals in the neighboring `share/man/man1`. Set `BOTD_MAN_DIR` to override the parent of `man1`.

- A bundle must include the daemon, the `bot` client and the [bundled memory server](./upgrading.md#what-changed). The installer stops if an existing client or memory server differs from the bundled copy. Choose a fresh directory if a name is taken.
- A single-binary archive must list `serve` in `botd --help`. It leaves existing companions in place. For that layout, [install memory separately](#install-the-memory-server).
- The script can replace a regular `botd` and matching manual pages. It checks the commands before replacing the daemon. Each file is installed separately, so an interruption can leave some new files in place.

## Run it in Docker

On a NAS, or any machine where you would rather run containers than install software, run botd with Docker Compose. [Run botd in Docker](./docker.md) walks through it.

## Install with Homebrew

botd is in the `odonckers/tap` Homebrew tap, for macOS and Linux on Intel and Arm.

```sh
brew install odonckers/tap/botd
```

The [v0.2.0 formula](https://github.com/odonckers/homebrew-tap/blob/b8a968bd74fb5c40266a2646706463e50a317085/Formula/botd.rb) installs the daemon, the `bot` CLI and terminal UI, the bundled memory server and PostgreSQL 17. Check the installed commands without sending a prompt.

```sh
botd --version
botd status
bot --help
```

The service can be stopped on first install. Use [the release guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start) to set up the bundled programs.

## Install with Cargo

To build the published [v0.2.0 crate](https://crates.io/crates/botd/0.2.0) with its bundled client and memory server, run the following with a compatible Rust toolchain.

```sh
cargo install --locked --version 0.2.0 botd
```

Cargo installs executables into `~/.cargo/bin` by default. [cargo-binstall](https://github.com/cargo-bins/cargo-binstall) can instead download the release binaries. For the separate clients and the commands below, build current source.

## Install the memory server

Bots remember through a memory server. The default is [memd](https://github.com/odonckers/memd), which has its own repository and installs apart from botd. For current source, install it separately. The [Blood memory preview](./ecosystem.md#memory) is for disposable tests. Skip this step on v0.2.0, which [bundles its own server](./upgrading.md#what-changed).

```sh
cargo install --locked --git https://github.com/odonckers/memd botd-mem
```

Without botd-mem on your `PATH`, botd works without memory and `botd status` says the memory server does not answer. To use another server, or none, see [`[memory]`](./configuration.md#memory).

## Build from source

### Requirements

- What [every install needs](#what-you-need).
- [rustup](https://rustup.rs), with Rust 1.99.1.

### Install from Git

```sh
cargo +1.99.1 install --locked --git https://github.com/odonckers/botd botd
```

The `botd` package installs one command, `botd`: the daemon, which `botd serve` runs, and its command line.

When another installed package already has a `botd` command, `cargo install` stops and names it. Remove that package with `cargo uninstall`, or add `--force` to replace its command.

### Install from a clone

The toolchain is pinned in `rust-toolchain.toml` and installs on first use.

```sh
git clone https://github.com/odonckers/botd
cd botd
cargo install --locked --path crates/botd
```

## Start

For current source, [install botui](./clients.md#botui) and [connect a model](./setup.md#connect-a-model), then run the terminal client.

```sh
botui
```

`botui` opens the TUI on chief, the bot botd writes the first time it starts. [Hand a bot its first task](./first-task.md) walks you through a first run. To start a plain session from a script instead:

```sh
botd new "explain this repository"
```

Before botd runs an agent with a project's own settings, hooks and MCP servers, you trust the project. See [`botd project`](./commands.md#botd-project).

## Run the daemon

For daily use, run botd as a user service, so it starts when you log in and keeps working when no terminal is open:

```sh
botd service install
```

This runs `botd-mem service install` too, unless `memory.server` names another memory server, and stops with an error when botd-mem is not on your `PATH`. `botd status` shows whether each service is installed and running, and where its socket and data are, and shows the [database](./backup.md#see-the-database): managed or yours, its version, where it is and how big. While botd runs, it also shows how many sessions each profile runs out of its `max_sessions`.

Without a service, any `botd` command that needs the daemon starts `botd serve` in the background when none is running, and `botd-mem serve` with it when your bots remember with botd-mem and it is not running either. Both stop when the machine does.

With Claude Code installed and signed in, no config file is needed. To think with an inference provider instead, see [Set up your bots](./setup.md). To change a default, see [Configuration](./configuration.md).
