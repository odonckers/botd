---
title: How botd fits together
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
    agents["Claude Code and Codex"]
    memory["botmemd, or any memory server"]
    pg["PostgreSQL"]
    git["Git"]
  end

  front -- "wire protocol" --> server
  engine -- "provider adapters" --> agents
  agents -- "agent tool endpoint" --> engine
  engine -- "Priming and the memory protocol" --> memory
  store --> pg
  engine -- "checkpoints and worktrees" --> git
```

- **Front ends** show what the daemon holds and send it your requests. The TUI and the command line are both `bot`. Several can attach at once, from this machine or another. None of them keeps state of its own: close one and nothing stops.
- **The daemon** owns every bot, task, thread and session. Its server takes connections and sends each front end the events it follows. Its engine runs the work. Its store keeps the event log that everything else is rebuilt from.
- **Below the daemon** are the programs it drives and never replaces: the agents you are signed in to, the memory server, the database and Git. Git is used only where a project has it.

## Bots, tasks, threads and sessions

```mermaid
flowchart LR
  botd(["botd"])
  botd --> chief["bot: chief"]
  botd --> writer["bot: writer"]
  botd --> session["plain session"]
  chief --> standing["standing thread: where you talk to it"]
  chief --> task["task: a brief and an outcome"]
  task --> subtask["subtask"]
  task --> t1["thread"]
  subtask --> t2["thread"]
  t1 --> t3["thread it started"]
  writer --> wtask["task"]
  wtask --> t4["thread"]
```

- A **bot** is a named agent with a soul and a memory. You talk to it in its standing thread.
- A **task** is a described chunk of work handed to one bot. The bot splits it into subtasks and starts as many **threads** as it needs. A thread can start threads of its own.
- A **session** is one agent on one project, with no bot, task or memory. `bot new` and `bot ask` start one.

Every thread, whoever started it, runs one agent turn at a time and records each step in the event log.

## The protocols

| Between | Protocol | What it carries | Specification |
| --- | --- | --- | --- |
| Front end and daemon | Wire protocol | Requests, snapshots, events and streamed output, as length-prefixed JSON over a socket, TLS or any byte stream | [Wire protocol](./protocol/index.md) |
| Agent and daemon | Agent tool endpoint | An agent's calls back to botd: start a thread, message a thread, create a subtask, report a task, and later raise a decision and file a capture. MCP over HTTP on loopback, one token per thread | [Agent tool endpoint](./protocol/agent-tools.md) |
| Daemon and memory server | Priming | What a bot reads before each turn, and the record of the turn after it | [Priming](./memory/priming.md) |
| Anyone and memory server | Memory protocol | Priming over HTTP, plus the calls to list, read, edit, pin and forget memories | [Memory protocol](./memory/protocol.md) |
| Daemon and agent | Provider adapters | Each agent's own stdio protocol: `claude` stream-json, `codex app-server` JSON-RPC | In the code, behind one Rust interface |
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
    cmp_botmemd["botmemd"]
    cmp_cli["cli"]
    cmp_client["client"]
    cmp_config["config"]
    cmp_domain["domain"]
    cmp_engine["engine"]
    cmp_memory["memory"]
    cmp_protocol["protocol"]
    cmp_provider_5f_acp["provider_acp"]
    cmp_provider_5f_api["provider_api"]
    cmp_provider_5f_api_5f_loop["provider_api_loop"]
    cmp_provider_5f_claude["provider_claude"]
    cmp_provider_5f_codex["provider_codex"]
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
    cmp_postgres["postgres"]
    cmp_rex["rex"]
  end
  cmp_cli --> cmp_botmemd
  cmp_cli --> cmp_client
  cmp_cli --> cmp_engine
  cmp_cli --> cmp_provider_5f_acp
  cmp_cli --> cmp_provider_5f_api_5f_loop
  cmp_cli --> cmp_provider_5f_claude
  cmp_cli --> cmp_provider_5f_codex
  cmp_cli --> cmp_server
  cmp_cli --> cmp_store
  cmp_cli --> cmp_tui
  cmp_client -->|"via wire_protocol"| cmp_protocol
  cmp_engine --> cmp_memory
  cmp_engine -->|"via provider_adapter"| cmp_provider_5f_api
  cmp_engine --> cmp_store
  cmp_engine --> cmp_vcs
  cmp_memory --> cmp_memory_5f_server
  cmp_provider_5f_acp --> cmp_acp_5f_agent
  cmp_provider_5f_acp -->|"via provider_adapter"| cmp_provider_5f_api
  cmp_provider_5f_api_5f_loop --> cmp_model_5f_api
  cmp_provider_5f_api_5f_loop -->|"via provider_adapter"| cmp_provider_5f_api
  cmp_provider_5f_claude --> cmp_claude_5f_cli
  cmp_provider_5f_claude -->|"via provider_adapter"| cmp_provider_5f_api
  cmp_provider_5f_codex --> cmp_codex_5f_cli
  cmp_provider_5f_codex -->|"via provider_adapter"| cmp_provider_5f_api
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
- **engine** runs bots, tasks and turns. It reaches agents only through **provider_api**, the interface that **provider_claude** and **provider_codex** implement.
- **store** keeps the event log, **memory** is the client for the memory server, **vcs** runs Git for checkpoints and worktrees, and **config** reads and checks the TOML files.
- **cli** builds the `botd` and `bot` binaries and is the one place that wires adapters into the engine. **botmemd** is the memory daemon, a separate binary that shares only the config crate.

To explore the spec yourself, install [ael](https://github.com/0xff-ai/ael) and run `ael map` for every part and its rules, or `ael inspect --mermaid <component>` for one part and its neighbors.
