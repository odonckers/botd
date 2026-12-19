---
title: Install botd
description: Install botd with one command, Homebrew or Cargo, or build it from source, start the daemon, and open your first session from the bot TUI or the command line.
---

Install botd with one command, Homebrew or Cargo, or build it from source.

## Install with the script

On macOS or Linux, on Intel or Arm. You also need [Claude Code](https://code.claude.com), installed and signed in.

```sh
curl -fsSL https://botd.sh/install.sh | sh
```

The script downloads the latest release for your machine, checks it against the release's SHA-256, and copies `botd`, `bot` and `botmemd` into `$XDG_BIN_HOME`, or `~/.local/bin` when that is unset. It never uses `sudo`. When that folder is not on your `PATH`, it prints the line to add.

Two environment variables change what it does. Pass them to `sh`, not `curl`:

| Variable | Effect |
| --- | --- |
| `BOTD_VERSION` | Installs that release, such as `0.1.0`, instead of the latest. |
| `BOTD_INSTALL_DIR` | Installs into that folder. Wins over `XDG_BIN_HOME`. |

```sh
curl -fsSL https://botd.sh/install.sh | BOTD_VERSION=0.1.0 sh
```

Run it again to upgrade. To uninstall, delete the three commands. Read the script before you run it: it is [`site/public/install.sh`](https://github.com/odonckers/botd/blob/main/site/public/install.sh). The Linux builds need glibc; on Alpine and other musl systems, build from source.

## Run it in Docker

On a NAS, or any machine where you would rather run containers than install software, run botd with Docker Compose. [Run botd in Docker](./docker.md) walks through it.

## Install with Homebrew

botd is in the `odonckers/tap` Homebrew tap, for macOS and Linux on Intel and Arm. You also need [Claude Code](https://code.claude.com), installed and signed in. [Harnesses](./harnesses.md#claude) says how botd uses your sign-in.

```sh
brew install odonckers/tap/botd
```

The formula installs `botd`, `bot` and `botmemd`. `brew upgrade botd` moves to a new release. When you run botd as a user service, run `botd service install` again after an upgrade, so the services start the new version.

## Install with Cargo

botd is on [crates.io](https://crates.io/crates/botd). With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall), Cargo downloads the release's binaries:

```sh
cargo binstall botd
```

Or build it with Rust 1.99 or later:

```sh
cargo install --locked botd
```

Both install `botd`, `bot` and `botmemd` into `~/.cargo/bin`.

## Build from source

### Requirements

- macOS or Linux.
- [rustup](https://rustup.rs), with Rust 1.99.1.
- [Claude Code](https://code.claude.com), installed and signed in.

### Install from Git

```sh
cargo +1.99.1 install --locked --git https://github.com/odonckers/botd botd
```

The `botd` package installs three commands: `botd`, the daemon, `bot`, the client, and `botmemd`, the [memory server](./botmemd.md) bots remember with.

When another installed package already has a `bot` command, `cargo install` stops and names it. Remove that package with `cargo uninstall`, or add `--force` to replace its command.

### Install from a clone

The toolchain is pinned in `rust-toolchain.toml` and installs on first use.

```sh
git clone https://github.com/odonckers/botd
cd botd
cargo install --locked --path crates/botd
```

## Start

```sh
bot
```

`bot` with no command opens the TUI on chief, the bot botd writes the first time it starts. [Hand a bot its first task](./first-task.md) walks you through a first run. To start a plain session from a script instead:

```sh
bot new "explain this repository"
```

Before botd runs an agent with a project's own settings, hooks and MCP servers, you trust the project. See [`bot project`](./commands.md#bot-project).

## Run the daemon

`bot` starts `botd` in the background when none is running. To run the daemon as a user service instead:

```sh
botd service install
```

This installs botmemd's service too, unless `memory.server` names another memory server. `botd status` shows whether each service is installed and running, and where its socket and data are, and shows the [database](./backup.md#see-the-database): managed or yours, its version, where it is and how big. While botd runs, it also shows how many sessions each profile runs out of its `max_sessions`.

With Claude Code installed and signed in, no config file is needed. To change a default, see [Configuration](./configuration.md).
