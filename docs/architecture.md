---
title: Layers and protocols
description: "The layers of botd, from the front ends you attach with down to the agents, memory and storage it drives, and the open protocols that join them."
---

Clients connect to botd over Wire. The daemon schedules work, checks permissions and records decisions. It drives a harness for each turn and calls a memory server for recall.

[Follow a turn](./turn-lifecycle.md) to see what happens when a client disconnects.

## Repositories

Use published packages and open protocols across repositories. Start a Wire change in botd, a language binding in botlib and a display change in the client. Check [project status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) before choosing a preview.

- **Clients.** Pulse uses botlib. The independent Wire SDK handles protocol calls. The shared client above it manages connection gaps, reconnects and decisions. Oxi is the planned native Blood client for desktop and iOS.
- **Memory.** The Blood memlib SDK connects applications to memd. The server owns storage, recall, Priming and authorization. [The daemon integration preview](https://github.com/odonckers/botd/pull/224) tests scoped reads through an adapter.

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

### botd

[Install the release](./install.md) or [build from source](./install.md#build-from-source). The daemon owns turns, approvals and recovery. [Follow a turn](./turn-lifecycle.md) to see why closing a client leaves the work running.

<a id="bitloop"></a>

### Heme

Heme is an experimental Blood port of the harness in the [OpenCode fork](https://github.com/odonckers/opencode). botd supervises the work. Turn behavior and output parity remain under evaluation.

The [Rust v0.3.0 libraries](https://github.com/odonckers/heme/releases/tag/v0.3.0) ship as [`botd-loop`](https://crates.io/crates/botd-loop/0.3.0) and [`botd-loop-tools`](https://crates.io/crates/botd-loop-tools/0.3.0). The host supplies the model and handles tool calls. The [Swift bindings](https://github.com/odonckers/heme/tree/main/crates/botd-loop-ffi) expose `BotdLoop`. The host keeps [conversation files](https://github.com/odonckers/heme/blob/main/docs/conversation.md) separate from daemon history.

### memd

The v0.2.0 bundle includes [its own memory server](./upgrading.md#what-changed). For Rust main, [install `botd-mem`](./install.md#install-the-memory-server) separately. The [Blood server](https://github.com/odonckers/memd/tree/main/blood) implements a subset of Memory and Priming. Use disposable stores for evaluation. See [memory files](./server.md#memory) and [how to implement a server](./protocols/memory-server.md).

### memlib

The [Blood SDK](https://github.com/odonckers/memlib/tree/main/blood) calls the [memory protocol](./specs/memory.md) without opening memory files. The Rust implementation of memd embeds the Rust memlib store to manage Markdown and rebuild its search index.

### botlib

[Choose a client library](./libraries.md) for Wire. The [Blood SDK and shared client](https://github.com/odonckers/botlib/pull/15) have separate interfaces. Check the pinned schema and server support before using newer operations.

### botui

[Try Pulse from source](https://github.com/odonckers/pulse) to evaluate the Blood terminal. For the Rust fallback, build [`botui`](./clients.md#botui) from the `botd-tui` package. The [v0.2.0 release](https://crates.io/crates/botd-tui/0.2.0) includes its terminal UI in `bot`.

### raybot

The [Raycast extension](./clients.md#raybot) connects to a local daemon. The repository contains the extension source and its command definitions.

<a id="botline"></a>

### Oxi

Keep the [Rune desktop preview](https://github.com/odonckers/oxi/tree/main/apps/desktop) and the [existing iOS app](https://github.com/odonckers/oxi/tree/main/apps/ios) available during evaluation. The iOS bundle ID stays `dev.odonckers.botd.ios`. For the connection model see [pairing](./specs/wire/tcp.md#pairing).

<a id="botbook"></a>

### Manual

The old botd-docs repository is archived. To fix a page, edit [botd/docs](https://github.com/odonckers/botd/tree/main/docs). The [Blume site](https://github.com/odonckers/botd/tree/main/site) builds those files for botd.sh. See [how to contribute](https://github.com/odonckers/botd/blob/main/CONTRIBUTING.md).

### Distribution

Check the [Homebrew formula](https://github.com/odonckers/homebrew-tap/blob/main/Formula/botd.rb) for the exact programs and PostgreSQL dependency in the tap.

## The layers

This diagram shows the Rust source build. The daemon calls the memory server over the memory protocol. The Rust server embeds memlib. In the [Blood preview](#repositories), applications use memlib on the client side.

```mermaid
flowchart TB
  subgraph front["Front ends: what you attach with"]
    tui["botui, the TUI"]
    cli["botd run, botd ask, botd capture"]
    raycast["raybot, the Raycast extension"]
    yours["your client using botlib"]
  end

  subgraph daemon["botd, the daemon"]
    server["server: sockets, devices, fan-out"]
    engine["engine: bots, tasks, threads, sessions"]
    store["store: the event log"]
    server --> engine --> store
  end

  subgraph below["What botd drives"]
    providers["providers: model APIs you choose, for the botd harness"]
    acpagents["ACP agents: Mistral Vibe, Goose, Gemini CLI"]
    agents["fallback harnesses: Claude Code, pi"]
    memory["memd (botd-mem) or a compatible server"]
    library["memlib • Markdown, index and priming"]
    pg["PostgreSQL"]
    git["Git"]
  end

  front -- "wire protocol" --> server
  engine -- "the botd harness" --> providers
  engine -- "ACP" --> acpagents
  engine -- "harness adapters" --> agents
  acpagents -- "agent tool endpoint" --> engine
  agents -- "agent tool endpoint" --> engine
  engine -- "Priming and the memory protocol" --> memory
  memory -- "inside memd only" --> library
  store --> pg
  engine -- "checkpoints and worktrees" --> git
```

- **Front ends** show what the daemon holds and send it your requests. The TUI is [botui](https://github.com/odonckers/pulse), and the command line is `botd`. Several can attach at once, from this machine or another. Closing a client leaves the daemon’s work running.
- **The daemon** owns every bot, task, thread and session. Its server takes connections and sends each front end the events it follows. Its engine runs the work. Its store keeps the event log that everything else is rebuilt from.
- **Below the daemon** are the programs it drives and never replaces: the harnesses you are signed in to, the model APIs the botd harness calls, the memory server, the database and Git. Git is used only where a project has it.

## Bots, tasks, threads and sessions

The engine runs bots, the tasks handed to them, the threads that do the work, and plain sessions. [Architecture](./concepts.md) draws how they relate and defines each one.

## The protocols

| Between | Protocol | What it carries | Specification |
| --- | --- | --- | --- |
| Front end and daemon | Wire protocol | Requests, snapshots, events and streamed output, as length-prefixed JSON over a socket, TLS or any byte stream | [Wire protocol](./specs/wire/index.md) |
| Agent and daemon | Agent tool endpoint | An agent's calls back to botd: start a thread, message a thread, raise a decision, file a capture, create a subtask and report a task. MCP over HTTP on loopback, one token per thread | [Agent tool endpoint](./specs/agent-tools.md) |
| Daemon and memory server | Priming | What a bot reads before each turn, and the record of the turn after it | [Priming](./specs/priming.md) |
| Anyone and memory server | Memory protocol | Priming over HTTP, plus the calls to list, read, edit, pin and forget memories | [Memory protocol](./specs/memory.md) |
| Daemon and harness | Harness adapters | Each harness's own protocol: `claude` stream-json, pi RPC, the Agent Client Protocol, or a provider's chat completions API for the botd harness | In the code, behind one Rust interface |
| Daemon and daemon | Daemon links | Authenticated task handoffs and reviewed results over mutual TLS | [Peer protocol draft](./specs/peer.md) and [local handoff guide](./peer-lab.md) |

One turn of a bot's thread uses most of them:

```mermaid
sequenceDiagram
  participant You as You, in a front end
  participant D as botd
  participant M as Memory server
  participant A as Agent
  You->>D: send a message (wire protocol)
  D->>M: prime: what should this bot have in mind?
  M-->>D: standing, cued and recent memories
  D->>A: start the turn: soul, priming, then your message
  A->>D: start a worker thread (agent tool endpoint)
  A->>D: raise a decision for you
  D-->>You: events: the reply as it streams, and the decision
  A-->>D: turn done, with the memories it used
  D->>M: remember the turn
```

## The crates

The architecture spec in [`.ael/`](https://github.com/odonckers/botd/tree/main/.ael) names each part of botd, the files it owns, and which other parts it may use. `ael check` holds the code to it on every pull request. The diagram below is drawn from that spec by `ael inspect --mermaid`, so it shows the architecture the checks enforce, not one drawn by hand. An arrow means a part may use the one it points to. Nearly every part uses domain and config, so those arrows are left out.

<!-- generated from .ael by .github/scripts/ael-diagram.sh -->

```mermaid
flowchart LR
  subgraph botd["botd"]
    cmp_cli["cli"]
    cmp_client["client"]
    cmp_config["config"]
    cmp_domain["domain"]
    cmp_engine["engine"]
    cmp_harness_5f_acp["harness_acp"]
    cmp_harness_5f_api["harness_api"]
    cmp_harness_5f_botd["harness_botd"]
    cmp_harness_5f_claude["harness_claude"]
    cmp_harness_5f_codex["harness_codex"]
    cmp_harness_5f_pi["harness_pi"]
    cmp_memory["memory"]
    cmp_memory_5f_server_5f_package["memory_server_package"]
    cmp_protocol["protocol"]
    cmp_server["server"]
    cmp_store["store"]
    cmp_vcs["vcs"]
  end
  subgraph outside["outside botd"]
    cmp_acp_5f_agent["acp_agent"]
    cmp_claude_5f_cli["claude_cli"]
    cmp_codex_5f_cli["codex_cli"]
    cmp_git_5f_cli["git_cli"]
    cmp_memory_5f_server["memory_server"]
    cmp_model_5f_api["model_api"]
    cmp_pi_5f_cli["pi_cli"]
    cmp_postgres["postgres"]
  end
  cmp_cli --> cmp_client
  cmp_cli --> cmp_engine
  cmp_cli --> cmp_harness_5f_acp
  cmp_cli --> cmp_harness_5f_botd
  cmp_cli --> cmp_harness_5f_claude
  cmp_cli --> cmp_harness_5f_codex
  cmp_cli --> cmp_harness_5f_pi
  cmp_cli --> cmp_memory
  cmp_cli --> cmp_memory_5f_server
  cmp_cli --> cmp_memory_5f_server_5f_package
  cmp_cli --> cmp_server
  cmp_cli --> cmp_store
  cmp_client -->|"via wire_protocol"| cmp_protocol
  cmp_engine -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_engine --> cmp_memory
  cmp_engine --> cmp_store
  cmp_engine --> cmp_vcs
  cmp_harness_5f_acp --> cmp_acp_5f_agent
  cmp_harness_5f_acp -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_botd -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_botd --> cmp_model_5f_api
  cmp_harness_5f_claude --> cmp_claude_5f_cli
  cmp_harness_5f_claude -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_codex --> cmp_codex_5f_cli
  cmp_harness_5f_codex -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_pi -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_pi --> cmp_pi_5f_cli
  cmp_memory --> cmp_memory_5f_server
  cmp_server --> cmp_engine
  cmp_server -->|"via wire_protocol"| cmp_protocol
  cmp_store --> cmp_postgres
  cmp_vcs --> cmp_git_5f_cli
```

<!-- end of generated diagram -->

- **domain** holds the shared types: ids, events and the reducers that fold events into state. Every other crate depends on it, and it depends on nothing.
- **protocol** is the wire protocol's frames and their JSON Schema. **server** speaks it to front ends, and **client** speaks it for `botd`.
- **engine** runs bots, tasks and turns. It reaches agents only through **harness_api**, the interface that every harness adapter implements: **harness_botd**, **harness_acp**, **harness_pi** and **harness_claude**. The crate map also includes **harness_codex**, which is [under test](./harnesses.md#codex).
- **store** keeps the event log, **memory** is the client for the memory server, **vcs** runs Git for checkpoints and worktrees, and **config** reads and checks the TOML files.
- **cli** builds the `botd` binary and is the one place that wires adapters into the engine. **memory_server_package**, `botd-memory-server`, is the package any Rust memory server can build on. [memd](https://github.com/odonckers/memd), the default memory server, is built on it in its own repository and uses the memory protocol to talk to botd.

To explore the spec yourself, install [ael](https://github.com/0xff-ai/ael) and run `ael map` for every part and its rules, or `ael inspect --mermaid <component>` for one part and its neighbors.
