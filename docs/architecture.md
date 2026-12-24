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
| Let an agent ask botd to start a worker | [Agent tool endpoint](./specs/agent-tools.md) |
| Supply context before a turn or record it afterward | [Priming](./specs/priming.md) |
| Read or edit a memory | [Memory HTTP API](./specs/memory.md) |
| Exchange a handoff between daemons | [Peer protocol draft](./specs/peer.md) and [local handoff guide](./peer-lab.md) |

## Repositories

Use the [repository map](https://github.com/odonckers/botd#repositories) to find the source for each component.

<a id="botd"></a>

[botd](https://github.com/odonckers/botd) provides both sides of a command line request. [`botd serve`](./server.md) runs the daemon. [`botd task`](./commands.md#botd-task) asks it about work.

<a id="bitloop"></a>
<a id="heme"></a>

[Heme](https://github.com/odonckers/heme) is an experimental harness. See [Harnesses](./harnesses.md) for the options you can use with botd.

<a id="memd"></a>
<a id="memlib"></a>

[memd](https://github.com/odonckers/memd) provides the default memory service. [memlib](https://github.com/odonckers/memlib) lets applications call it. You can also [implement a memory server](./protocols/memory-server.md). Check the [installation reference](./reference.md) to see when you need the separate `botd-mem` program.

<a id="botlib"></a>

[botlib](https://github.com/odonckers/botlib) separates Wire calls from shared client behavior such as reconnecting. [Compare client libraries](./libraries.md).

<a id="botui"></a>
<a id="pulse"></a>
<a id="raybot"></a>
<a id="botline"></a>
<a id="oxi"></a>

[Pulse](https://github.com/odonckers/pulse), the [Raycast extension](https://github.com/odonckers/raybot) and [Oxi](https://github.com/odonckers/oxi) are client projects. [Try Pulse](./clients.md#try-pulse) to see how a terminal client presents a request.

<a id="botbook"></a>
<a id="manual"></a>
<a id="distribution"></a>

The [manual](https://github.com/odonckers/botd/tree/main/docs) lives with botd. The [Homebrew formula](https://github.com/odonckers/homebrew-tap/blob/main/Formula/botd.rb) lists what the tap installs.

## The crates

The [architecture specification](https://github.com/odonckers/botd/tree/main/.ael) defines which components may depend on each other.

<details>
<summary>Show the crate dependencies</summary>

An arrow points to a permitted dependency. The diagram omits arrows to domain and config.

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

</details>
