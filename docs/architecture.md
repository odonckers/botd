---
title: Layers and protocols
description: Trace a request from a client through botd to a harness. Find the protocols for building a client, connecting a memory server or handing off work.
---

A client can ask for work, a harness can run it and a memory server can supply context. **botd schedules the work and records the decision.** Two clients can follow the same request without each running a copy of it.

## The layers

Follow a request to summarize a folder. The client sends it over [Wire](./specs/wire/index.md). The server checks the caller’s role. The engine queues the request and starts a [harness](./harnesses.md) when the thread is ready.

The harness can report a tool request. If the request needs approval, the client shows the choice and sends back the answer. The daemon records the outcome. A second client can catch up from that record. [How a turn runs](./turn-lifecycle.md) explains which updates survive a disconnect.

## Bots, tasks, threads and sessions

A client following the whole job tracks its task ID. A client displaying a conversation follows its thread ID. One task can involve several threads. A plain session has a thread without a task. See [how bots organize work](./concepts.md#tasks-and-threads).

## The protocols

For an independent implementation, start with the [protocol specifications](./protocols/index.md#specifications). Choose the interface by the request you need to make.

| Goal | Interface |
| --- | --- |
| Display a thread or answer a decision | [Connect a client over Wire](./protocols/index.md#connect-a-client) |
| Let an agent ask botd to start a worker | [Agent tool endpoint](./specs/agent-tools.md) over MCP on the loopback interface |
| Supply context before a turn or record it afterward | [Priming](./specs/priming.md) |
| Read or edit a memory | [Memory HTTP API](./specs/memory.md) |
| Exchange a handoff between daemons | [Peer protocol draft](./specs/peer.md) and [local handoff guide](./peer-lab.md) |

## Repositories

Use the [repository map](https://github.com/odonckers/botd#repositories) to find the source for each component.

### botd

The [daemon and command line](https://github.com/odonckers/botd) share the name `botd`. [`botd serve`](./server.md) runs the server. A command like [`botd task`](./commands.md#botd-task) acts as a client.

<a id="bitloop"></a>

### Heme

[Heme](https://github.com/odonckers/heme) is an experimental harness based on the [OpenCode fork](https://github.com/odonckers/opencode). The built-in botd harness uses [`botd-loop`](https://crates.io/crates/botd-loop/0.3.0) and [`botd-loop-tools`](https://crates.io/crates/botd-loop-tools/0.3.0). The loop’s [conversation file](https://github.com/odonckers/heme/blob/main/docs/conversation.md) lets it resume a model conversation. Clients follow the daemon’s event history.

### memd

[memd](https://github.com/odonckers/memd) provides the default memory service. In the [source install](./install.md#install-the-memory-server), look for the separate program `botd-mem`. On Linux, botd looks for `botd.service` and `botd-mem.service`. Their launchd labels on macOS are `sh.botd.botd` and `sh.botd.botd-mem`. Check the [installation reference](./reference.md) for bundle differences.

### memlib

[memlib](https://github.com/odonckers/memlib) lets an application call the memory service without opening its files. To provide the service yourself, see [Implement a memory server](./protocols/memory-server.md).

### botlib

[botlib](https://github.com/odonckers/botlib) separates Wire calls from shared client behavior such as reconnecting. [Choose a client library](./libraries.md) for your implementation.

<a id="botui"></a>

### Pulse

[Pulse](https://github.com/odonckers/pulse) is a terminal client. [Try the offline fixture](./clients.md#try-pulse) to see how it presents a request. The [`botui` guide](./clients.md#botui) covers the separate `botui` executable.

### raybot

The [Raycast extension](https://github.com/odonckers/raybot) uses the local socket. See [raybot](./clients.md#raybot) for its commands.

<a id="botline"></a>

### Oxi

[Oxi](https://github.com/odonckers/oxi) is the app project. For device connections, [Wire pairing](./specs/wire/tcp.md#pairing) defines how a client joins a daemon and which role it receives.

<a id="botbook"></a>

### Manual

The [site](https://github.com/odonckers/botd/tree/main/site) renders the [manual and protocol specifications](https://github.com/odonckers/botd/tree/main/docs) from this repository.

### Distribution

The [Homebrew formula](https://github.com/odonckers/homebrew-tap/blob/main/Formula/botd.rb) identifies the programs and dependencies installed by the tap.

## The crates

The [architecture specification](https://github.com/odonckers/botd/tree/main/.ael) defines which components may depend on each other. An arrow points to a permitted dependency. The diagram omits arrows to domain and config for readability. It shows code boundaries. A permitted dependency alone does not mean the server uses it at runtime.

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
