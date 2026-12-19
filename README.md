<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/brand/lockup-dark.svg" />
    <img src="./docs/brand/lockup-light.svg" height="64" alt="botd" />
  </picture>
</h1>

<p align="center">Your own bots, on your own inference, on machines you control.</p>

---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. It is for people who want their own system: bots that run on hardware you own, call the inference provider you choose with your own API key, and keep their memory in files you can read. Point it at Mistral, Fireworks AI, a model server on your own network, or any OpenAI-compatible API, and botd runs the agent loop itself.

botd keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. Attach from any terminal, on that machine or another, with the [ratatui](https://ratatui.rs) client, or build your own front end on its open protocols.

Where we are going: a household runs one botd on a NAS, with a set of family bots. One keeps the budget and pays attention to the bills, and the kids can ask it how much is left for the month. You can trust it with that because you hold every piece: the machine, the inference account, the rules for who may ask what, and a log of everything each bot did. [Bots for a household](./docs/household.md) walks through that setup and says which parts work today.

Why a daemon? We think AI agents should be a part of the operating system, not shut inside one app. botd runs them as a service that any person, program or other agent can reach through open protocols and endpoints. That includes their memory, which belongs to the person or the organization whose data it is. [Why a daemon](./docs/why.md) makes the case.

> **Status: early.** Bots, tasks, sessions, memory and botd's own agent loop work today, on Mistral or any OpenAI-compatible provider. Several people sharing one daemon comes later. See [Status](./ROADMAP.md#status).

## Goals

- **Your own inference.** botd's own agent loop calls the provider you choose, with your key, and runs the tools itself, asking you first. No vendor app sits between you and the model.
- **A system you control.** Run it on your laptop, a home server or a NAS. Every setting is a file you can read, and every step a bot takes is in a log you can query.
- **Safe to share.** Each bot's file says exactly whom it may reach and what it may do, and changes to that wait for your yes. That is what lets a family or a team share bots.
- **Memory you own.** Memory comes from botmemd, a small memory server that ships with botd, as plain files you can read, move and back up. Any server that speaks the open [Priming](docs/specs/priming.md) standard can replace it.
- **Open protocols.** The protocols between the daemon, its front ends and its agents are published specifications. Anyone can write another front end, or another daemon.
- **Wrapped agents too.** botd can also drive Claude Code, Codex, pi and Agent Client Protocol agents such as Mistral Vibe. They run on their vendor's sign-in, so we suggest them only for one person on their own machine.
- **Terminal first.** A focused TUI with vim motions, mouse and tap everywhere. No browser, no Electron, no Node.
- **Nothing phones home.** No telemetry.
- **Standard locations.** Config, data and state live in XDG directories under `botd`.

## Install

On macOS or Linux, install the latest release into `~/.local/bin`, or `$XDG_BIN_HOME` when it is set:

```sh
curl -fsSL https://botd.sh/install.sh | sh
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

Or build it from source. See [Install botd](./docs/install.md) for each way.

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

`bot` starts `botd` in the background when none is running. To run it as a user service instead, run `botd service install`, which installs botmemd's service too.

To run on your own inference, save your API key in a file only you can read and name it in `~/.config/botd/config.toml`:

```toml
[providers.fireworks]
api = "openai"
base_url = "https://api.fireworks.ai/inference/v1"
key_file = "~/.config/botd/keys/fireworks"
model = "accounts/fireworks/models/<model>"

[profiles.fireworks]
harness = "bitloop"
provider = "fireworks"
```

Any provider works the same way. [Harnesses](./docs/harnesses.md#providers) lists them. On your own machine, [Claude Code](https://code.claude.com) installed and signed in also works with no config file.

## Works well with

botd does not redraw what your terminal already does well. `bot` opens your own diff viewer, Git client and Markdown reader beside the conversation. We suggest [ydiff](https://github.com/ymattw/ydiff) for diffs, [lazygit](https://github.com/jesseduffield/lazygit) for Git and [leaf](https://github.com/RivoLink/leaf) for Markdown. See [Work with bots](./docs/working-with-bots.md#your-own-tools) for the full list.

## License

MIT. See [LICENSE](./LICENSE).
