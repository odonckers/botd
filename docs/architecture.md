---
title: Layers and protocols
description: "The layers of botd, from the front ends you attach with down to the agents, memory and storage it drives, and the open protocols that join them."
---

botd is one daemon in the middle of a few open protocols. Front ends attach to it from above. It drives coding agents, a memory server, a database and Git below. Everything that crosses a line between two parts crosses it through a published protocol or a plain command, so you can swap any part out.

[Follow a turn](./turn-lifecycle.md) from the terminal to the model and back, then check what finished while you were away.

## Repositories

Each layer builds only on published packages and open protocols of the layers below it. Never read another repository's files directly. Choose the repository that owns the change. For a new wire operation, start with the protocol in botd. For a missing language binding, start with botlib. For how a client presents a result, use its front end. Product names can differ from repository and command names.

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

### botd

[Install the release](./install.md) or [build from source](./install.md#build-from-source). The daemon owns turns, approvals and recovery. [Follow a turn](./turn-lifecycle.md) to see why closing a client leaves the work running.

<a id="bitloop"></a>

### Heme

The [v0.3.0 library release](https://github.com/odonckers/heme/releases/tag/v0.3.0) has its own version. The published Rust crates are [`botd-loop`](https://crates.io/crates/botd-loop/0.3.0) and [`botd-loop-tools`](https://crates.io/crates/botd-loop-tools/0.3.0). A host supplies the model and handles tool calls. The [Swift bindings](https://github.com/odonckers/heme/tree/main/crates/botd-loop-ffi) expose the loop through `BotdLoop`. Its [conversation files](https://github.com/odonckers/heme/blob/main/docs/conversation.md) are distinct from the daemon's event store.

### memd

Current source uses the standalone `botd-mem` server. [Install it from source](./install.md#install-the-memory-server), [locate its files](./server.md#memory) or [implement the protocol](./protocols/memory-server.md). The v0.2.0 daemon release bundles its own memory server.

### memlib

[The Rust library](https://github.com/odonckers/memlib) provides the
Markdown store used by [memd](https://github.com/odonckers/memd). It keeps the priming log and rebuilds the search index from files. Embedded callers
own the storage directory and decide which minds the caller may read.
Use the [memory protocol](./specs/memory.md) when connecting a daemon or
another process. The socket and access policy belong to memd.

### botlib

[Choose a client library](./libraries.md) for the wire protocol. The non-Rust clients are available from source. Check the pinned schema and server support before using newer operations.

### botui

[Open a conversation in the terminal](./clients.md#botui). Build from source for the standalone client described here. Its [manifest](https://github.com/odonckers/pulse/blob/bc7da843aed557f3c8e0db00f6c727f45e9f6916/Cargo.toml) pins the Rust client for daemon access and `botd-config` for `[hosts]` at the same revision. `botd-domain` is a test dependency. The older [`botd-tui` crate](https://crates.io/crates/botd-tui/0.2.0) belongs to the v0.2.0 release, which includes the UI in `bot`.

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

This diagram shows Rust main. Today botd talks to the memory server over the memory protocol and memd embeds memlib. In the [Blood design](#repositories), memlib moves to the caller’s side of that connection.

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
