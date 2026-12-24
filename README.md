<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/brand/lockup-dark.svg" />
    <img src="./docs/brand/lockup-light.svg" height="64" alt="botd" />
  </picture>
</h1>

<p align="center">A self-hosted daemon for bots that keep working after you close the terminal.</p>

<a id="goals"></a>

Choose the machine and the model. Start a task from your laptop and let botd run it on your server. If a tool needs permission, botd waits for your decision. Reconnect from another client to review the work and its history.

[Read the manual](https://botd.sh/) · [Install botd](https://botd.sh/install) · [Build a client](https://botd.sh/protocols) · [Project status](./ROADMAP.md#status)

## Install

On macOS or Linux, Homebrew installs PostgreSQL and the **v0.2.0** Rust bundle with `botd`, `bot` and a [memory server](./docs/upgrading.md#what-changed).

```sh
brew install odonckers/tap/botd
botd status
```

A stopped service is normal on first install. [Set up a model](https://github.com/odonckers/botd/blob/v0.2.0/docs/setup.md), then run `bot` to open the terminal UI. Or try this in a project you trust.

```sh
bot run "List the five largest files here and explain what each one does."
```

Once `bot run` prints the task ID, you can close the terminal. Find it later with `bot tasks --all`. Run `bot task` with the ID to read the result. [Walk through your first task](https://github.com/odonckers/botd/blob/v0.2.0/docs/first-task.md).

<a id="build"></a>

## Try Pulse from source

**Already using botd?** Run `botd --help`. If it lists `serve`, you have the combined CLI from source. Both builds can report 0.2.0. [Back up](./docs/backup.md) before [switching versions](./docs/upgrading.md).

[Build botd from source](./docs/install.md#build-from-source) and start `botd serve`. In another terminal, follow the [Pulse source instructions](https://github.com/odonckers/pulse) or use the [Rust `botui` fallback](./docs/clients.md#botui).

Pulse is part of the move to Blood. The previews are opt-in. Rust still handles the daemon, authentication and distribution.

<a id="works-well-with"></a>

## Build a client

[Write a front end](./docs/protocols/front-end.md) with [botlib](https://github.com/odonckers/botlib) or implement [Wire v1](https://botd.sh/specs/wire). Clients send requests and display committed state. Only botd schedules work and commits decisions. For a memory integration, start with [Memory](./docs/specs/memory.md) and [Priming](./docs/specs/priming.md).

## Repositories

Try [offline replay](./blood/replay/README.md) or the [recovery drill](./blood/store-recovery/README.md) to evaluate Blood against Rust. See [how the layers fit together](./docs/architecture.md).

| Layer | Component | Repository | Responsibility | Builds on | Status |
| --- | --- | --- | --- | --- | --- |
| Daemon and CLI | botd | [botd](https://github.com/odonckers/botd) | Schedules work and records decisions | Wire, harnesses and memory | Rust release, Blood replay preview |
| Memory SDK | memlib | [memlib](https://github.com/odonckers/memlib) | Calls memd | Memory and Priming | Blood source preview |
| Memory service | memd | [memd](https://github.com/odonckers/memd) | Stores Markdown, indexes and controls access | Memory and Priming | Blood subset, Rust `botd-mem` |
| Harness | Heme | [heme](https://github.com/odonckers/heme) | Runs a supervised turn | OpenCode | [Experimental Blood port](https://github.com/odonckers/heme/pull/9) |
| Upstream tracking | OpenCode | [opencode](https://github.com/odonckers/opencode) | Tracks the harness source | [OpenCode upstream](https://github.com/anomalyco/opencode) | Fork |
| Client libraries | botlib | [botlib](https://github.com/odonckers/botlib) | Wire SDK and separate shared client | Wire v1 | Blood source preview |
| Terminal | Pulse | [pulse](https://github.com/odonckers/pulse) | Shows tasks and sends replies | botlib | Blood source preview, Rust `botui` fallback |
| Desktop and iOS | Oxi | [oxi](https://github.com/odonckers/oxi) | Connects paired devices | Wire | Rune and iOS today, native Blood apps planned |
| Raycast | Raybot | [raybot](https://github.com/odonckers/raybot) | Lists sessions and sends requests | Local Wire | Source |
| Documentation | Manual | [botd/docs](https://github.com/odonckers/botd/tree/main/docs) | Publishes the manual | Blume | Live |
| Distribution | Homebrew tap | [homebrew-tap](https://github.com/odonckers/homebrew-tap) | Installs the release | Published binaries | `botd` formula |

## Contributing

See the [build and test guide](./CONTRIBUTING.md) and [design goals](./docs/why.md).

## Security

Keep pairing invitations, provider keys and private logs out of issues and pull requests.

## License

[MIT](./LICENSE)
