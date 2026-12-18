<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/brand/lockup-dark.svg" />
    <img src="./docs/brand/lockup-light.svg" height="64" alt="botd" />
  </picture>
</h1>

<p align="center">A backing daemon for bots that anyone can attach to.</p>

---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. It runs in the background on your machine and drives the coding agents you already have, starting with Claude Code. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. Attach from any terminal, on that machine or another, with the [ratatui](https://ratatui.rs) client, or build your own front end on its open protocols.

Why a daemon? We think AI agents should be a part of the operating system, not shut inside one app. botd runs them as a service that any person, program or other agent can reach through open protocols and endpoints. That includes their memory, which lives in plain files you can read and move, and which belongs to the person or the organization whose data it is. [Why botd is a daemon](./docs/why.md) makes the case.

> **Status: early.** The daemon runs Claude Code sessions, which you start and work in from the TUI or with `bot new`. Bots and tasks come next. See the [roadmap](./ROADMAP.md).

## Goals

- **Always running.** One daemon owns your bots, tasks and sessions, and keeps working when nothing is attached.
- **Agents as a service of the system.** Any person, program or agent can reach your bots, not only the app that started them.
- **Memory you own.** Memory comes from botmemd, a small memory server that ships with botd, as plain files you can read, move and back up. Any server that speaks the open [Priming](docs/specs/priming.md) standard can replace it.
- **Open protocols.** The protocols between the daemon, its front ends and its agents are published specifications. Anyone can write another front end, or another daemon.
- **Terminal first.** A focused TUI with vim motions, mouse and tap everywhere. No browser, no Electron, no Node.
- **Your subscriptions.** botd drives the agents you are already signed in to, starting with Claude Code and Codex.
- **Nothing phones home.** No telemetry.
- **Standard locations.** Config, data and state live in XDG directories under `botd`.

## Install

On macOS or Linux, install the latest release into `~/.local/bin`, or `$XDG_BIN_HOME` when it is set:

```sh
curl -fsSL https://botd.sh/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://botd.sh/install.ps1 | iex
```

Or with [winget](https://learn.microsoft.com/windows/package-manager/), once the package is published:

```powershell
winget install odonckers.botd
```

Or with [Homebrew](https://brew.sh):

```sh
brew install odonckers/tap/botd
```

Or with Cargo, from [crates.io](https://crates.io/crates/botd):

```sh
cargo binstall botd          # downloads the release's binaries
cargo install --locked botd  # builds them
```

Or build it from source. See [Install](./docs/install.md) for each way.

## Build

Install [rustup](https://rustup.rs). The toolchain is pinned in `rust-toolchain.toml` and installs on first use.

```sh
cargo build --workspace
```

The `botd` package installs three commands: `botd`, the daemon, `bot`, the client, and `botmemd`, the [memory server](./docs/botmemd.md) bots remember with.

```sh
cargo install --locked --path crates/botd
bot
```

`bot` with no command opens the TUI. Pick **New session** in the picker, write a message and press enter. Press `?` for every key. To start a session from a script, run `bot new "explain this repository"`.

`bot` starts `botd` in the background when none is running. To run it as a user service instead, run `botd service install`, which installs botmemd's service too. With [Claude Code](https://code.claude.com) installed and signed in, no config file is needed.

## Works well with

botd does not redraw what your terminal already does well. `bot` opens your own diff viewer, Git client and Markdown reader beside the conversation. We suggest [ydiff](https://github.com/ymattw/ydiff) for diffs, [lazygit](https://github.com/jesseduffield/lazygit) for Git and [leaf](https://github.com/RivoLink/leaf) for Markdown. See [Working with bots](./docs/working-with-bots.md#your-own-tools) for the full list.

## License

MIT. See [LICENSE](./LICENSE).
