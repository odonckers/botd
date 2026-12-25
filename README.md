<h1 align="center">
  <img src="./site/public/highlands/botd-icon.png" width="128" height="128" alt="" /><br />
  botd
</h1>

<a id="goals"></a>

botd runs your bots on a machine you control. Give a bot a task, close the terminal and reconnect to review the result or answer a request for approval.

## Install

[Install botd](https://botd.sh/install) on macOS or Linux. To check which commands you have and whether the server is running, run these commands in a terminal.

```sh
command -v botd
botd --help
botd status
```

Look for the executable path, the command list and the server’s `running` line. A new installation can show `no`. Choose the guide that matches the commands, even if two builds report the same version.

| What help lists | Next step |
| --- | --- |
| `service` and `status` without `serve` | The bundle includes the `bot` client and `botmemd`. [Set up a model](https://github.com/odonckers/botd/blob/v0.2.0/docs/setup.md) and [start a task](https://github.com/odonckers/botd/blob/v0.2.0/docs/first-task.md). |
| `serve` and `bridge` | The source build combines server and client commands in `botd`. [Set up the server](https://botd.sh/server) and [start a task](https://botd.sh/first-task). |

If the path is missing or unexpected, [check the installation](https://botd.sh/install#start). Before switching builds, [back up your data](https://botd.sh/backup) and [test the upgrade](https://botd.sh/upgrading).

[How bots work](https://botd.sh/basics) · [Commands for the combined CLI](https://botd.sh/commands) · [Configuration](https://botd.sh/configuration)

<a id="build"></a>

## Try Pulse from source

[Pulse](https://botd.sh/clients#try-pulse) is a terminal client available as a source preview. It connects to a running daemon. The [client guide](https://botd.sh/clients) also covers the separate `botui` executable.

<a id="works-well-with"></a>

## Build a client

Choose a [client library](https://botd.sh/libraries) or [implement Wire](https://botd.sh/protocols). Wire is the open protocol. The botlib repository provides an SDK and a shared client. Only botd schedules work and records decisions.

## Repositories

[Explore the components](https://botd.sh/ecosystem) or [trace a request](./docs/architecture.md).

| Layer | Component | Repository | Responsibility | Builds on | Status |
| --- | --- | --- | --- | --- | --- |
| Daemon and CLI | botd | <a id="botd"></a>[botd](https://github.com/odonckers/botd) | Schedules work and records decisions | Wire, harnesses and memory | Rust release, Blood replay preview |
| Memory SDK | memlib | <a id="memlib"></a>[memlib](https://github.com/odonckers/memlib) | Calls memd | Memory and Priming | Blood source preview |
| Memory service | memd | <a id="memd"></a>[memd](https://github.com/odonckers/memd) | Stores Markdown, indexes and controls access | Memory and Priming | Blood subset, Rust `botd-mem` |
| Harness | Heme | <a id="bitloop"></a><a id="heme"></a>[heme](https://github.com/odonckers/heme) | Runs a supervised turn | OpenCode | [Experimental Blood port](https://github.com/odonckers/heme/pull/9) |
| Upstream tracking | OpenCode | [opencode](https://github.com/odonckers/opencode) | Tracks the harness source | [OpenCode upstream](https://github.com/anomalyco/opencode) | Fork |
| Client libraries | botlib | <a id="botlib"></a>[botlib](https://github.com/odonckers/botlib) | Wire SDK and separate shared client | Wire v1 | Blood source preview |
| Terminal | Pulse | <a id="botui"></a><a id="pulse"></a>[pulse](https://github.com/odonckers/pulse) | Shows tasks and sends replies | botlib | Blood source preview, Rust `botui` fallback |
| Desktop and iOS | Oxi | <a id="botline"></a><a id="oxi"></a>[oxi](https://github.com/odonckers/oxi) | Connects paired devices | Wire | Rune and iOS today, native Blood apps planned |
| Raycast | Raybot | <a id="raybot"></a>[raybot](https://github.com/odonckers/raybot) | Lists sessions and sends requests | Local Wire | Source |
| Documentation | Manual | <a id="botbook"></a><a id="manual"></a>[botd/docs](https://github.com/odonckers/botd/tree/main/docs) | Publishes the manual | Blume | Live |
| Distribution | Homebrew tap | <a id="distribution"></a>[homebrew-tap](https://github.com/odonckers/homebrew-tap) | Installs the release | Published binaries | `botd` formula |

## Support

For help with startup, check [server setup](https://botd.sh/server). If a problem persists, [report it](https://github.com/odonckers/botd/issues) with the install method, operating system, command, what you expected and what happened. Use a minimal example with invented data.

## Contributing

See the [build and test guide](./CONTRIBUTING.md) and [roadmap](./ROADMAP.md#status).

## Security

Keep pairing invitations, provider keys and private logs out of issues and pull requests.

## License

[MIT](./LICENSE)
