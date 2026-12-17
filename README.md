<p align="center">
  <img src="./docs/logo.svg" width="96" height="96" alt="botd, a robot whose face is a terminal prompt" />
</p>

<h1 align="center">botd</h1>

<p align="center">A backing daemon for bots that anyone can attach to.</p>

---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. It runs in the background on your machine and drives the coding agents you already have, starting with Claude Code. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. Attach from any terminal, on that machine or another, with the [ratatui](https://ratatui.rs) client, or build your own front end on its open protocols.

> **Status: early.** The daemon runs Claude Code sessions, which you start and work in from the TUI or with `bot new`. Bots and tasks come next. See the [roadmap](./ROADMAP.md).

## Goals

- **Always running.** One daemon owns your bots, tasks and sessions, and keeps working when nothing is attached.
- **Bots that remember.** Memory comes from a memory server you run, [Mordant](https://github.com/TextorHQ/mordant) first, through the open Priming standard.
- **Open protocols.** The protocols between the daemon, its front ends and its agents are published specifications. Anyone can write another front end, or another daemon.
- **Terminal first.** A focused TUI with vim motions, mouse and tap everywhere. No browser, no Electron, no Node.
- **Your subscriptions.** botd drives the agents you are already signed in to, starting with Claude Code and Codex.
- **Nothing phones home.** No telemetry.
- **Standard locations.** Config, data and state live in XDG directories under `botd`.

## Build

Install [rustup](https://rustup.rs). The toolchain is pinned in `rust-toolchain.toml` and installs on first use.

```sh
cargo build --workspace
```

The `botd` package installs both commands: `botd`, the daemon, and `bot`, the client.

```sh
cargo install --locked --path crates/botd
bot
```

`bot` with no command opens the TUI. Pick **New session** in the picker, write a message and press enter. Press `?` for every key. To start a session from a script, run `bot new "explain this repository"`.

`bot` starts `botd` in the background when none is running. To run it as a user service instead, run `botd service install`. With [Claude Code](https://code.claude.com) installed and signed in, no config file is needed.

## License

MIT. See [LICENSE](./LICENSE).
