---
title: Install
description: Install botd with Homebrew or Cargo, or build it from source, start the daemon, and open your first session from the bot TUI or the command line.
---

Install botd with Homebrew or Cargo, or build it from source.

## Install with Homebrew

From the first release on, botd is in the `odonckers/tap` tap, for macOS and Linux on Intel and Arm. You also need [Claude Code](https://code.claude.com), installed and signed in. [Using your Claude plan](./claude-plan.md) says how botd uses your sign-in.

```sh
brew install odonckers/tap/botd
```

The formula installs `botd`, `bot` and `botmemd`. `brew upgrade botd` moves to a new release. When you run botd as a user service, run `botd service install` again after an upgrade, so the services start the new version.

## Install with Cargo

From the first release on, botd is on [crates.io](https://crates.io/crates/botd). With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall), Cargo downloads the release's binaries:

```sh
cargo binstall botd
```

Or build it with Rust 1.99 or later:

```sh
cargo install --locked botd
```

Both install `botd`, `bot` and `botmemd` into `~/.cargo/bin`.

Until the first release, build botd from source.

## Build from source

### Requirements

- macOS or Linux.
- [rustup](https://rustup.rs), with Rust 1.99.1.
- [Claude Code](https://code.claude.com), installed and signed in.

### Install from Git

```sh
cargo +1.99.1 install --locked --git https://github.com/odonckers/botd botd
```

The `botd` package installs three commands: `botd`, the daemon, `bot`, the client, and `botmemd`, the [memory server](./memory/botmemd.md) bots remember with.

When another installed package already has a `bot` command, `cargo install` stops and names it. Remove that package with `cargo uninstall`, or add `--force` to replace its command.

### Install from a clone

The toolchain is pinned in `rust-toolchain.toml` and installs on first use.

```sh
git clone https://github.com/odonckers/botd
cd botd
cargo install --locked --path crates/botd
```

## Start a session

```sh
bot
```

`bot` with no command opens the TUI. Pick **New session** in the picker, write a message and press enter. Press `?` for every key.

> **Coming in milestone 3.** The first start also writes your first bot, `chief`, and plain `bot` opens it instead of a session. See [Set up botd](./setup.md).

To start a session from a script:

```sh
bot new "explain this repository"
```

`bot` starts `botd` in the background when none is running. To run the daemon as a user service instead:

```sh
botd service install
```

This installs botmemd's service too, unless `memory.server` names another memory server. `botd status` shows whether each service is installed and running, and where its socket and data are.

With Claude Code installed and signed in, no config file is needed. To change a default, see [Configuration](./configuration.md).
