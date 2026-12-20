<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/brand/lockup-dark.svg" />
    <img src="./docs/brand/lockup-light.svg" height="64" alt="botd" />
  </picture>
</h1>

<p align="center">Your own bots, on your own inference, on machines you control.</p>

---

botd is a backing daemon for bots that anyone, a person or an agent, can attach to. It is for people who want their own system: bots that run on hardware you own, call the inference provider you choose with your own API key, and keep their memory in files you can read. Point it at Mistral, Fireworks AI, a model server on your own network, or any OpenAI-compatible API, and botd runs the agent loop itself.

botd keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work. Attach from any terminal, on that machine or another, with [botui](https://github.com/odonckers/botd-tui), the [ratatui](https://ratatui.rs) client, or build your own front end on its open protocols.

Where we are going: a household runs one botd on a NAS, with a set of family bots. One keeps the budget and pays attention to the bills, and the kids can ask it how much is left for the month. You can trust it with that because you hold every piece: the machine, the inference account, the rules for who may ask what, and a log of everything each bot did. [Bots for a household](./docs/household.md) walks through that setup and says which parts work today.

Why a daemon? We think AI agents should be a part of the operating system, not shut inside one app. botd runs them as a service that any person, program or other agent can reach through open protocols and endpoints. That includes their memory, which belongs to the person or the organization whose data it is. [Why a daemon](./docs/why.md) makes the case.

> **Status: early.** Bots, tasks, sessions, memory and botd's own agent loop work today, on Mistral or any OpenAI-compatible provider. Several people sharing one daemon comes later. See [Status](./ROADMAP.md#status).

## Goals

- **Your own inference.** botd's own agent loop calls the provider you choose, with your key, and runs the tools itself, asking you first. No vendor app sits between you and the model.
- **A system you control.** Run it on your laptop, a home server or a NAS. Every setting is a file you can read, and every step a bot takes is in a log you can query.
- **Safe to share.** Each bot's file says exactly whom it may reach and what it may do, and changes to that wait for your yes. That is what lets a family or a team share bots.
- **Memory you own.** Memory comes from [botd-mem](https://github.com/odonckers/botd-mem), a small memory server botd uses by default, as plain files you can read, move and back up. Any server that speaks the open [Priming](docs/specs/priming.md) standard can replace it.
- **Open protocols.** The protocols between the daemon, its front ends and its agents are published specifications. Anyone can write another front end, or another daemon.
- **Two main paths.** botd runs a model directly through a provider's API, on its own loop, or through any agent that speaks the open [Agent Client Protocol](https://agentclientprotocol.com), such as Mistral Vibe, Gemini CLI or Goose.
- **Fallbacks.** Claude Code and Codex do not speak ACP, so botd drives them through their own protocols, on their vendor's sign-in. We suggest them only for one person on their own machine.
- **Terminal first.** A focused TUI, [botui](https://github.com/odonckers/botd-tui), with vim motions, mouse and tap everywhere. No browser, no Electron, no Node.
- **Nothing phones home.** No telemetry.
- **Standard locations.** Config, data and state live in XDG directories under `botd`.

## Repositories

botd is split across repositories by layer. Each one builds only on the published packages and open protocols of the layers below it, never on another repository's code or files. This table is the agreed architecture: new code goes in the repository whose job it fits, and a change to the table needs the maintainer's approval. [The split](./plans/split.md) plans the moves still to come.

| Repository | Layer | Job | Builds on | Status |
| --- | --- | --- | --- | --- |
| [botd](https://github.com/odonckers/botd) | Daemon | The `botd` daemon and its command line, the open protocols and their specs, harness adapters, and the Rust packages for clients (`botd-client`) and memory servers (`botd-memory-server`). | botd-loop, and any memory server by protocol | Here |
| [botd-loop](https://github.com/odonckers/botd-loop) | Agent loop | botd's own agent loop as a library, in Rust and Swift: model providers, tools and conversation files. It knows nothing about botd, so an app can use it with no daemon. | Nothing of botd's | Here |
| [botd-mem](https://github.com/odonckers/botd-mem) | Memory server | `botd-mem`, the memory server botd uses by default, and the example of a memory server. | `botd-memory-server` | Here |
| [botd-tui](https://github.com/odonckers/botd-tui) | Front end | `botui`, the terminal client, and the example of a front end. | `botd-client` | Here |
| [botd-raycast](https://github.com/odonckers/botd-raycast) | Front end | The Raycast extension. | The wire protocol, moving to the TypeScript client | Here |
| [botd-sdk](https://github.com/odonckers/botd-sdk) | Client packages | Client packages in TypeScript, Python, Go and Swift, which keep the behavior and names of `botd-client`. | The wire protocol | Here |
| botd-docs | Docs | The shared look of every docs site, as the `@botd/docs` package. Each repository has its own site at `<project>.botd.sh`. | Blume | Planned |
| [homebrew-tap](https://github.com/odonckers/homebrew-tap) | Distribution | Homebrew formulas, written by each repository's release. | Releases | Here |

```mermaid
flowchart TB
  subgraph fe["Front ends"]
    tui["botd-tui"]
    raycast["botd-raycast"]
  end
  sdk["botd-sdk"]
  subgraph core["botd"]
    client["botd-client"]
    daemon["botd daemon"]
    mempkg["botd-memory-server"]
  end
  agentloop["botd-loop"]
  mem["botd-mem"]
  tui --> client
  raycast --> sdk
  client -- "wire protocol" --> daemon
  sdk -- "wire protocol" --> daemon
  daemon --> agentloop
  daemon -- "memory protocol" --> mem
  mem --> mempkg
```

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

The `botd` package installs one command, `botd`: the daemon, which `botd serve` runs, and the command line. Bots remember with [botd-mem](https://github.com/odonckers/botd-mem), which installs apart: `cargo install --locked --git https://github.com/odonckers/botd-mem botd-mem`.

```sh
cargo install --locked --path crates/botd
botd ask "what can you do?"
```

The terminal client is a program of its own, [botui](https://github.com/odonckers/botd-tui). Install it, run `botui`, pick **New session** in the picker, write a message and press enter. Press `?` for every key. To start a session from a script, run `botd new "explain this repository"`.

Every `botd` command that needs a daemon starts one in the background, as `botd serve`, when none is running. To run it as a user service instead, run `botd service install`, which runs `botd-mem service install` too.

To run on your own inference, save your API key in a file only you can read and name it in `~/.config/botd/config.toml`:

```toml
[providers.fireworks]
api = "openai"
base_url = "https://api.fireworks.ai/inference/v1"
key_file = "~/.config/botd/keys/fireworks"
model = "accounts/fireworks/models/<model>"

[profiles.fireworks]
harness = "botd"
provider = "fireworks"
```

Any provider works the same way. [Harnesses](./docs/harnesses.md#providers) lists them. On your own machine, [Claude Code](https://code.claude.com) installed and signed in also works with no config file.

## Works well with

botd does not redraw what your terminal already does well. `botui` opens your own diff viewer, Git client and Markdown reader beside the conversation. We suggest [ydiff](https://github.com/ymattw/ydiff) for diffs, [lazygit](https://github.com/jesseduffield/lazygit) for Git and [leaf](https://github.com/RivoLink/leaf) for Markdown. See [Work with bots](./docs/working-with-bots.md#your-own-tools) for the full list.

## License

MIT. See [LICENSE](./LICENSE).
