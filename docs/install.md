---
title: Install
description: Install botd with one command, Homebrew, winget or Cargo, or build it from source, start the daemon, and open your first session from the bot TUI or the command line.
---

Install botd with one command, Homebrew, on Windows with PowerShell or winget, or with Cargo, or build it from source.

## Install with the script

On macOS or Linux, on Intel or Arm. On Windows, see [Install on Windows](#install-on-windows). You also need [Claude Code](https://code.claude.com), installed and signed in.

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

## Install with Homebrew

botd is in the `odonckers/tap` Homebrew tap, for macOS and Linux on Intel and Arm. You also need [Claude Code](https://code.claude.com), installed and signed in. [Using your Claude plan](./claude-plan.md) says how botd uses your sign-in.

```sh
brew install odonckers/tap/botd
```

The formula installs `botd`, `bot` and `botmemd`. `brew upgrade botd` moves to a new release. When you run botd as a user service, run `botd service install` again after an upgrade, so the services start the new version.

## Install on Windows

botd runs on Windows, on Intel and Arm. You also need [Claude Code](https://code.claude.com), installed and signed in, and PostgreSQL 16 or newer, which botd uses to run its own database. Run this in PowerShell:

```powershell
irm https://botd.sh/install.ps1 | iex
```

The script downloads the latest release for your machine, checks it against the release's SHA-256, and copies `botd.exe`, `bot.exe` and `botmemd.exe` into `%LOCALAPPDATA%\Programs\botd\bin`. It adds that folder to your user `PATH`, so open a new terminal after it runs. It never asks for admin rights. When PostgreSQL 16 or newer is missing, it prints the command to install it and does not run it.

Once botd is in the winget catalog, you can install it with winget instead, which also installs PostgreSQL 17 as a dependency:

```powershell
winget install odonckers.botd
```

winget puts the three commands on your `PATH` for you. `winget upgrade odonckers.botd` moves to a new release. Run the script again to upgrade a script install.

Two environment variables change what the script does. Set them in the same window, before the command:

| Variable | Effect |
| --- | --- |
| `BOTD_VERSION` | Installs that release, such as `0.1.0`, instead of the latest. |
| `BOTD_INSTALL_DIR` | Installs into that folder instead. |

```powershell
$env:BOTD_VERSION = '0.1.0'; irm https://botd.sh/install.ps1 | iex
```

To install PostgreSQL yourself, run `winget install PostgreSQL.PostgreSQL.17`. If it lives in a folder botd does not look in, set `postgres_bin` in [Configuration](./configuration.md). To uninstall, delete the three commands and remove the folder from your `PATH`, or run `winget uninstall odonckers.botd`. Read the script before you run it: it is [`site/public/install.ps1`](https://github.com/odonckers/botd/blob/main/site/public/install.ps1).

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

- macOS, Linux, or Windows 10 version 1809 or later.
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

## Trust a project

A session runs Claude Code with only your own Claude Code settings until you trust the project, so a cloned repository cannot run code as you before you have read it. Until then botd passes `--setting-sources user`, and Claude Code skips everything the project supplies:

- `.claude/settings.json` and `.claude/settings.local.json`, with their hooks, `env` and helpers;
- the MCP servers in `.mcp.json`;
- `CLAUDE.md`, `CLAUDE.local.md` and `.claude/rules`;
- the project's skills, commands and subagents.

Your own settings in `~/.claude` still load. Every project starts untrusted, including projects you used before this release, so trust the ones you rely on.

After you read the project's settings, trust it from its folder:

```sh
bot project trust
```

`bot project trust PATH` trusts the project at `PATH` instead. The project must already exist on the server, so start a session in it first. A change applies from each session's next turn: a session that loaded the project's settings does not take another turn once you take trust back. To take trust back, run `bot project untrust`.

botd does not yet ask you in the decision queue when an untrusted project has its own settings. Trust a project with `bot project trust`.

## Run the daemon

`bot` starts `botd` in the background when none is running. To run the daemon as a user service instead, a systemd user unit on Linux, a launchd agent on macOS or a Task Scheduler task that starts at logon on Windows:

```sh
botd service install
```

This installs botmemd's service too, unless `memory.server` names another memory server. `botd status` shows whether each service is installed and running, and where its socket and data are.

With Claude Code installed and signed in, no config file is needed. To change a default, see [Configuration](./configuration.md).
