---
title: Install botd
description: Install botd on macOS or Linux. Choose the bundled release or a source build, check PostgreSQL and find the right commands for your server.
---

Use [Homebrew](#install-with-homebrew) or the [install script](#install-with-the-script) for the bundled release. For guides that use `botd serve` or `botd bridge`, [build from source](#build-from-source).

Already running botd? [Prepare an upgrade](./upgrading.md) first. Different installs share your account's data.

## What you need

Use a regular account on macOS or Linux. Release downloads support 64-bit Intel and Arm. Linux downloads require glibc.

botd starts its own database. Homebrew includes PostgreSQL. For other native installs, install PostgreSQL 16 or later with its matching client tools. Check `postgres --version` and `pg_dump --version`. If either command is missing, add the installation's `bin` directory to your `PATH`. See [store settings](./configuration.md#store) for other locations.

## Install with Homebrew

```sh
brew install odonckers/tap/botd
```

The [release formula](https://github.com/odonckers/homebrew-tap/blob/b8a968bd74fb5c40266a2646706463e50a317085/Formula/botd.rb) includes the client and memory server. [Check the installation](#start).

## Install with the script

Read the [installer](https://github.com/odonckers/botd/blob/main/site/public/install.sh) first. It checks the download against the release checksum. Use a fresh directory to avoid replacing existing commands.

```sh
git clone --depth 1 https://github.com/odonckers/botd && cd botd
```

Check that you are in the new checkout. Then run the installer.

```sh
prefix="$HOME/.local/botd-release"
mkdir -p "$HOME/.local" &&
  mkdir "$prefix" &&
  BOTD_VERSION=0.2.0 BOTD_INSTALL_DIR="$prefix/bin" sh site/public/install.sh &&
  export PATH="$prefix/bin:$PATH"
```

If the directory exists, choose another prefix. After success, [check the installation](#start).

## Run it in Docker

On a NAS, use the [matching image and Compose files](./docker.md). The image includes PostgreSQL.

## Install with Cargo

To compile the [published bundle](https://crates.io/crates/botd/0.2.0), use a compatible Rust toolchain and a fresh prefix.

```sh
prefix="$HOME/.local/botd-release"
cargo install --locked --version '=0.2.0' --root "$prefix" botd &&
  export PATH="$prefix/bin:$PATH"
```

Then [check the installation](#start).

## Build from source

### Requirements

Install Git, [rustup](https://rustup.rs), C and C++ build tools, make, CMake and pkg-config. Check [PostgreSQL](#what-you-need) too. The checkout selects the Rust toolchain.

### Install from Git

```sh
git clone https://github.com/odonckers/botd && cd botd
```

### Install from a clone

From the checkout root, install into an unused directory. Keep this shell open for the next step.

```sh
prefix="$HOME/.local/botd-source"
cargo install --locked --root "$prefix" --path crates/botd &&
  export PATH="$prefix/bin:$PATH"
```

## Install the memory server

Skip this step for the [bundled release](./upgrading.md#what-changed). For source, install [memd](https://github.com/odonckers/memd) from the botd checkout in the same shell. Check that `prefix` still names your source install.

```sh
cargo install --locked --root "${prefix:?Set the source install directory}" --git https://github.com/odonckers/memd botd-mem &&
  botd-mem --help
```

To run without memory, skip this command and set `server = "off"` under [`[memory]`](./configuration.md#memory) before startup.

## Start

```sh
command -v botd
botd --help
botd status
```

Check the path and command list. Version numbers can match across builds. A stopped service is normal on first install. If you set `PATH` above, add the same full bin directory to each shell you use.

- **Bundled release**. Help lists `service` and `status` without `serve`. Check `bot --help` and follow the [release start guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start).
- **Source**. Help lists `serve` and `bridge`. [Connect a model](./setup.md#connect-a-model) for replies. You can check startup without sending a prompt.

## Run the daemon

For source, follow [Run a server](./server.md) to check startup and register a login service. Then [choose a client](./clients.md).
