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

**Published Rust v0.2.0** bundles the daemon `botd`, client `bot` and [memory server](https://botd.sh/upgrading/#what-changed). With Homebrew on macOS or Linux, check the installation before configuring a model.

```sh
brew install odonckers/tap/botd
botd --version
botd status
bot --help
```

A stopped service is normal on first install. Run `bot` for the terminal UI. See the [v0.2.0 startup guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start).

## Build

**Building from main?** [Build from source](https://botd.sh/install/#build-from-source) with PostgreSQL 16 or newer. Check for `serve` in `botd --help`, then start `botd serve` and open the [standalone Rust client `botui`](./docs/clients.md#botui) in another terminal. Both builds can report 0.2.0.

[Choose your version](https://botd.sh/install/) · [Use a client](https://botd.sh/clients/) · [Run a server](https://botd.sh/server/) · [Build an integration](https://botd.sh/protocols/) · [Manual](https://botd.sh/)

## Repositories

This [component map](https://botd.sh/architecture/#repositories) defines where each layer belongs. Each layer builds only on published packages and open protocols of the layers below it. Never read another repository's files directly. Changes to this table need maintainer approval. See [the architecture guide](./docs/architecture.md) for package names and installation links.

The [Blood migration](https://github.com/odonckers/botd/issues/192) defines two paths for requests. Repository renames are already in place. Keep using the Rust commands until each replacement qualifies.

- **Memory** follows botd → memlib → memd. The planned public SDK calls the service, which authorizes access and persists memories.
- **Clients** follow Pulse/Oxi → shared client → botlib → Wire → botd. The shared client is a separate package in botlib, above the SDK. Clients submit requests and display committed state. Only botd schedules work and commits decisions.

| Layer | Component | Repository | Responsibility | Builds on | Status |
| --- | --- | --- | --- | --- | --- |
| Daemon and CLI | botd | [botd](https://github.com/odonckers/botd) | Owns Wire, administration, scheduling and decisions. | Harness adapters and memory protocol | Rust v0.2.0 bundle, unified CLI on main |
| Memory SDK | memlib | [memlib](https://github.com/odonckers/memlib) | Embeds a Markdown store today. Will connect botd and independent apps to memd. | Memory protocol | Rust source, Blood client planned |
| Memory service | memd | [memd](https://github.com/odonckers/memd) | Owns files, IDs, indexing, recall, Priming and access control. | Rust memlib and `botd-memory-server` today | `botd-mem` today, `memd` planned with `botd-mem` compatibility |
| Harness | Heme | [heme](https://github.com/odonckers/heme) | Hosts the Rust loop and the planned supervised Blood harness. | Model and tools supplied by the host today | `botd-loop` and `botd-loop-tools` v0.3.0, `heme` package and command planned |
| Upstream tracking | OpenCode | [opencode](https://github.com/odonckers/opencode) | Tracks upstream changes, parity tests and patches for Heme. | [anomalyco/opencode](https://github.com/anomalyco/opencode) | Fork |
| Client libraries | botlib | [botlib](https://github.com/odonckers/botlib) | Hosts TypeScript, Python, Go and Swift clients. | Wire | Source, Blood SDK and separate shared client planned |
| Terminal | Pulse | [pulse](https://github.com/odonckers/pulse) | Shows tasks and sends user responses. | Rust `botd-client` today | Rust package `botd-tui` builds `botui` on main, `pulse` planned |
| Desktop and iOS | Oxi | [oxi](https://github.com/odonckers/oxi) | Connects paired devices to botd. | Rune desktop preview and native iOS client today | Source, Oxi replacements planned |
| Raycast | Raybot | [raybot](https://github.com/odonckers/raybot) | Lists sessions and sends requests. | Local Wire connection | Source |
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
