---
title: Layers and protocols
description: "The layers of botd, from the front ends you attach with down to the agents, memory and storage it drives, and the open protocols that join them."
---

botd is one daemon in the middle of a few open protocols. Front ends attach to it from above. It drives coding agents, a memory server, a database and Git below. Everything that crosses a line between two parts crosses it through a published protocol or a plain command, so you can swap any part out.

## The layers

```mermaid
flowchart TB
  subgraph front["Front ends: what you attach with"]
    tui["bot, the TUI"]
    cli["bot run, bot ask, bot capture"]
    raycast["Raycast extension"]
    yours["a front end you write"]
  end

  subgraph daemon["botd, the daemon"]
    server["server: sockets, devices, fan-out"]
    engine["engine: bots, tasks, threads, sessions"]
    store["store: the event log"]
    server --> engine --> store
  end

  subgraph below["What botd drives"]
    agents["harnesses: Claude Code, Codex, Mistral Vibe"]
    providers["providers: model APIs, for Bitloop"]
    memory["botmemd, or any memory server"]
    pg["PostgreSQL"]
    git["Git"]
  end

  front -- "wire protocol" --> server
  engine -- "harness adapters" --> agents
  engine -- "Bitloop" --> providers
  agents -- "agent tool endpoint" --> engine
  engine -- "Priming and the memory protocol" --> memory
  store --> pg
  engine -- "checkpoints and worktrees" --> git
```

- **Front ends** show what the daemon holds and send it your requests. The TUI and the command line are both `bot`. Several can attach at once, from this machine or another. None of them keeps state of its own: close one and nothing stops.
- **The daemon** owns every bot, task, thread and session. Its server takes connections and sends each front end the events it follows. Its engine runs the work. Its store keeps the event log that everything else is rebuilt from.
- **Below the daemon** are the programs it drives and never replaces: the harnesses you are signed in to, the model APIs Bitloop, botd's own harness, calls, the memory server, the database and Git. Git is used only where a project has it.

## Bots, tasks, threads and sessions

The engine runs bots, the tasks handed to them, the threads that do the work, and plain sessions. [Architecture](./concepts.md) draws how they relate and defines each one.

## The protocols

| Between | Protocol | What it carries | Specification |
| --- | --- | --- | --- |
| Front end and daemon | Wire protocol | Requests, snapshots, events and streamed output, as length-prefixed JSON over a socket, TLS or any byte stream | [Wire protocol](./specs/wire/index.md) |
| Agent and daemon | Agent tool endpoint | An agent's calls back to botd: start a thread, message a thread, raise a decision, file a capture, create a subtask and report a task. MCP over HTTP on loopback, one token per thread | [Agent tool endpoint](./specs/agent-tools.md) |
| Daemon and memory server | Priming | What a bot reads before each turn, and the record of the turn after it | [Priming](./specs/priming.md) |
| Anyone and memory server | Memory protocol | Priming over HTTP, plus the calls to list, read, edit, pin and forget memories | [Memory protocol](./specs/memory.md) |
| Daemon and harness | Harness adapters | Each harness's own protocol: `claude` stream-json, `codex app-server` JSON-RPC, the Agent Client Protocol, or a provider's chat completions API for Bitloop, botd's own harness | In the code, behind one Rust interface |
| Daemon and daemon | Daemon links | Messages and hand-offs between bots on linked daemons | Planned for milestone 10 |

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
    cmp_bitloop["bitloop"]
    cmp_bitloop_5f_tools["bitloop_tools"]
    cmp_botmemd["botmemd"]
    cmp_cli["cli"]
    cmp_client["client"]
    cmp_config["config"]
    cmp_domain["domain"]
    cmp_engine["engine"]
    cmp_harness_5f_acp["harness_acp"]
    cmp_harness_5f_api["harness_api"]
    cmp_harness_5f_bitloop["harness_bitloop"]
    cmp_harness_5f_claude["harness_claude"]
    cmp_harness_5f_codex["harness_codex"]
    cmp_harness_5f_pi["harness_pi"]
    cmp_memory["memory"]
    cmp_memory_5f_server_5f_package["memory_server_package"]
    cmp_protocol["protocol"]
    cmp_server["server"]
    cmp_store["store"]
    cmp_tui["tui"]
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
    cmp_rex["rex"]
  end
  cmp_bitloop --> cmp_model_5f_api
  cmp_botmemd --> cmp_memory_5f_server_5f_package
  cmp_cli --> cmp_botmemd
  cmp_cli --> cmp_client
  cmp_cli --> cmp_engine
  cmp_cli --> cmp_harness_5f_acp
  cmp_cli --> cmp_harness_5f_bitloop
  cmp_cli --> cmp_harness_5f_claude
  cmp_cli --> cmp_harness_5f_codex
  cmp_cli --> cmp_harness_5f_pi
  cmp_cli --> cmp_memory
  cmp_cli --> cmp_memory_5f_server_5f_package
  cmp_cli --> cmp_server
  cmp_cli --> cmp_store
  cmp_cli --> cmp_tui
  cmp_client -->|"via wire_protocol"| cmp_protocol
  cmp_engine -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_engine --> cmp_memory
  cmp_engine --> cmp_store
  cmp_engine --> cmp_vcs
  cmp_harness_5f_acp --> cmp_acp_5f_agent
  cmp_harness_5f_acp -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_bitloop --> cmp_bitloop
  cmp_harness_5f_bitloop --> cmp_bitloop_5f_tools
  cmp_harness_5f_bitloop -->|"via harness_adapter"| cmp_harness_5f_api
  cmp_harness_5f_bitloop --> cmp_model_5f_api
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
  cmp_tui --> cmp_client
  cmp_tui --> cmp_rex
  cmp_vcs --> cmp_git_5f_cli
```

<!-- end of generated diagram -->

- **domain** holds the shared types: ids, events and the reducers that fold events into state. Every other crate depends on it, and it depends on nothing.
- **protocol** is the wire protocol's frames and their JSON Schema. **server** speaks it to front ends, and **client** speaks it for `bot`.
- **engine** runs bots, tasks and turns. It reaches agents only through **harness_api**, the interface that every harness adapter implements: **harness_claude**, **harness_codex**, **harness_acp** and **harness_bitloop**, which runs Bitloop, botd's own agent loop. The loop itself is **bitloop**, and its file and web tools are **bitloop_tools**: two libraries that may reach no other part of botd, so any program can link them.
- **store** keeps the event log, **memory** is the client for the memory server, **vcs** runs Git for checkpoints and worktrees, and **config** reads and checks the TOML files.
- **cli** builds the `botd` and `bot` binaries and is the one place that wires adapters into the engine. **botmemd** is the memory daemon, a separate binary that shares only the config crate and **memory_server_package**, `botd-memory-server`, the package any Rust memory server can build on.

To explore the spec yourself, install [ael](https://github.com/0xff-ai/ael) and run `ael map` for every part and its rules, or `ael inspect --mermaid <component>` for one part and its neighbors.
