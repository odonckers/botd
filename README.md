<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/brand/lockup-dark.svg" />
    <img src="./docs/brand/lockup-light.svg" height="64" alt="botd" />
  </picture>
</h1>

<p align="center">Your own bots, on your own inference, on machines you control.</p>

---

**botd runs your agents in the background.** Start a task in a terminal, close it and come back from another client. The daemon keeps working while it is running, records the result and waits for you when a tool needs approval.

## Goals

Run it on macOS or Linux with a [model provider or an ACP agent](https://botd.sh/harnesses/). You control the machine, the credentials and the memory files. [See how a turn runs](https://botd.sh/turn-lifecycle/).

## Install

**Published v0.2.0** bundles the daemon `botd`, client `bot` and [memory server](https://botd.sh/upgrading/#what-changed). With Homebrew on macOS or Linux, check the installation before configuring a model.

```sh
brew install odonckers/tap/botd
botd --version
botd status
bot --help
```

A stopped service is normal on first install. Run `bot` for the terminal UI. See the [v0.2.0 startup guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start).

## Build

**Building from main?** [Build from source](https://botd.sh/install/#build-from-source) with PostgreSQL 16 or newer. Check for `serve` in `botd --help`, then start `botd serve` and open the separate `botui` client in another terminal. Both builds can report 0.2.0.

[Choose your version](https://botd.sh/install/) · [Use a client](https://botd.sh/clients/) · [Run a server](https://botd.sh/server/) · [Build an integration](https://botd.sh/protocols/) · [Manual](https://botd.sh/)

## Repositories

This [component map](https://botd.sh/architecture/#repositories) defines where each layer belongs. Each layer builds only on published packages and open protocols of the layers below it. Never read another repository's files directly. Changes to this table need maintainer approval. See [the architecture guide](./docs/architecture.md) for package names and installation links.

| Layer | Component | Repository | Responsibility | Builds on | Status |
| --- | --- | --- | --- | --- | --- |
| Daemon and CLI | botd | [botd](https://github.com/odonckers/botd) | Runs bots, enforces permissions and records events. Owns the protocols, harness adapters, `botd-client` and `botd-memory-server`. | bitloop (`botd-loop`, `botd-loop-tools`) and any memory server by protocol | v0.2.0 bundled, split on main |
| Agent loop | bitloop | [bitloop](https://github.com/odonckers/bitloop) | Runs model conversations and tool calls in Rust and Swift. | Independent of botd | v0.3.0 |
| Memory library | memlib | [memlib](https://github.com/odonckers/memlib) | Embed Markdown storage, indexing and priming in a trusted Rust process. | Memory protocol types | Source |
| Memory server | memd | [memd](https://github.com/odonckers/memd) | Serves Markdown memories as the default server, `botd-mem`. | memlib and `botd-memory-server` | Source |
| Front end | botui | [botui](https://github.com/odonckers/botui) | Opens chats, follows tasks and handles decisions in a terminal. | Pinned `botd-client` and `botd-config` for hosts | Standalone source |
| Front end | raybot | [raybot](https://github.com/odonckers/raybot) | Lists sessions, sends messages and handles decisions in Raycast. | Local wire protocol, moving to the TypeScript client | Source |
| Front end | Botline | [botline](https://github.com/odonckers/botline) | Home for the macOS and iOS apps and shared SwiftUI components. | Swift client in draft | Draft only, no release |
| Client libraries | botlib | [botlib](https://github.com/odonckers/botlib) | Connects TypeScript, Python, Go and Swift programs to the daemon. | Wire protocol | Source |
| Documentation | Manual | [botd/docs](https://github.com/odonckers/botd/tree/main/docs) | Publishes the shared manual for all components at botd.sh. | Blume in botd/site | Live |
| Distribution | Homebrew tap | [homebrew-tap](https://github.com/odonckers/homebrew-tap) | Installs the bundled daemon and clients. | Published releases | `botd` formula for v0.2.0 |

## Works well with

Open diffs, Git and Markdown alongside botui with tools such as ydiff, lazygit and leaf. See [your own tools](https://botd.sh/working-with-bots/#your-own-tools).

## Contributing

Read [CONTRIBUTING.md](./CONTRIBUTING.md) for build and test commands, [architecture](https://botd.sh/architecture/) for boundaries and the [roadmap](./ROADMAP.md#status) for current work.

## Security

Keep pairing invitations, provider keys and private logs out of issues and pull requests. Check [device roles and revocation](https://botd.sh/commands/#botd-devices) before sharing access.

## License

[MIT](./LICENSE).
