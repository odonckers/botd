---
title: Install botd
description: Install botd with one command, Homebrew or Cargo, or build it from source, start the daemon, and open your first session from botui or the command line.
---

Install botd with one command, Homebrew or Cargo, or build it from source. Coming from botd 0.2? Follow [Upgrade to 0.3.0](./upgrading.md) after you install.

## What you need

- **macOS or Linux**, on Intel or Arm.
- **PostgreSQL 16 or newer.** botd keeps its history in a PostgreSQL database it runs itself, in its own data folder, so it needs the programs and not a running server. Homebrew installs them with botd. Elsewhere install them yourself: `sudo apt install postgresql` on Debian and Ubuntu, `sudo dnf install postgresql-server` on Fedora. botd looks in the usual places and in Homebrew's `postgresql@*/bin`. To use another folder, or your own server, see [`[store]`](./configuration.md#store).
- **A model to think with.** Either an API key for an inference provider, such as Mistral, Fireworks or any OpenAI-compatible server, or a local server such as Ollama, which needs no key. Or a harness you already use, such as [Claude Code](https://code.claude.com), installed and signed in. [Harnesses](./harnesses.md) compares them, and [Set up your bots](./setup.md) connects the first one.

## Install with the script

```sh
curl -fsSL https://botd.sh/install.sh | sh
```

The script downloads the latest release for your machine, checks it against the release's SHA-256, and copies `botd` into `$XDG_BIN_HOME`, or `~/.local/bin` when that is unset. It never uses `sudo`. When that folder is not on your `PATH`, it prints the line to add.

Three environment variables change what it does. Pass them to `sh`, not `curl`:

| Variable | Effect |
| --- | --- |
| `BOTD_VERSION` | Installs that release, such as `0.1.0`, instead of the latest. |
| `BOTD_INSTALL_DIR` | Installs into that folder. Wins over `XDG_BIN_HOME`. |
| `BOTD_MAN_DIR` | Puts the manual pages in that folder's `man1`, instead of the `share/man` folder beside the command. |

```sh
curl -fsSL https://botd.sh/install.sh | BOTD_VERSION=0.1.0 sh
```

It installs the [manual pages](./commands.md#manual-pages) too, in the `share/man` folder beside the command, where `man` finds them. It removes the `bot` command and the `bot.1` and `bot-*.1` pages an earlier release installed, since `bot` is now `botd`.

Run it again to upgrade. To uninstall, delete `botd` and its pages, `botd*.1` in `share/man/man1`. Read the script before you run it: it is [`site/public/install.sh`](https://github.com/odonckers/botd/blob/main/site/public/install.sh). The Linux builds need glibc; on Alpine and other musl systems, build from source.

## Run it in Docker

On a NAS, or any machine where you would rather run containers than install software, run botd with Docker Compose. [Run botd in Docker](./docker.md) walks through it.

## Install with Homebrew

botd is in the `odonckers/tap` Homebrew tap, for macOS and Linux on Intel and Arm.

```sh
brew install odonckers/tap/botd
```

The formula installs `botd` with its [manual pages](./commands.md#manual-pages), [botd-mem](https://github.com/odonckers/botd-mem) as a dependency, and PostgreSQL 17 for botd's database. `brew upgrade botd` moves to a new release. When you run botd as a user service, run `botd service restart` after an upgrade, so the services start the new version.

## Install with Cargo

botd is on [crates.io](https://crates.io/crates/botd). With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall), Cargo downloads the release's binaries:

```sh
cargo binstall botd
```

Or build it with Rust 1.99 or later:

```sh
cargo install --locked botd
```

Both install `botd` into `~/.cargo/bin`. Cargo installs no manual pages; the other ways do, and `botd <command> --help` prints the same text.

## Install the memory server

Bots remember through a memory server. The default is [botd-mem](https://github.com/odonckers/botd-mem), which has its own repository and installs apart from botd. Homebrew installs it with botd. With the install script or Cargo, install it yourself until it has releases:

```sh
cargo install --locked --git https://github.com/odonckers/botd-mem botd-mem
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

```sh
botui
```

`botui` opens the TUI on chief, the bot botd writes the first time it starts. It is a program of its own: [install botui](https://github.com/odonckers/botd-tui) beside botd. [Hand a bot its first task](./first-task.md) walks you through a first run. To start a plain session from a script instead:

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
