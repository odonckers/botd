---
title: Glossary
description: Look up terms used in botd commands, configuration files and activity logs. See how profiles, harnesses and providers fit together.
---

## Where a bot's thinking comes from

In `work/vendor/model`, `work` selects a [profile](./configuration.md#profilesprofile). Everything after the first slash is the model ID. The profile selects a [harness](./harnesses.md). For the botd harness, the profile also names a [provider](./harnesses.md#providers).

## Terms

| Term | Meaning |
| --- | --- |
| ACP agent | A program that speaks the [Agent Client Protocol](https://agentclientprotocol.com). An [ACP profile](./harnesses.md#acp-agents) tells botd how to launch it. |
| activity log | A record of steps and events available through [`botd log`](./commands.md#botd-log). |
| address | A person or bot name paired with a daemon name, such as `chief@home-mac`. |
| agent | A model using a harness to read messages, use tools and respond. |
| agent tool endpoint | The [interface](./specs/agent-tools.md) an agent uses to request actions from botd. |
| approval | A decision that authorizes or refuses a particular action. |
| bot | A named agent with a standing conversation. It can own tasks and use memory. |
| bot file | The [TOML declaration](./configuration.md#bot-files) for one bot. |
| botd-mem | The [separately installed memory server](./install.md#install-the-memory-server) for a source build. |
| botd harness | The [built-in harness](./harnesses.md#the-botd-harness) that calls a model provider directly. |
| botlib | A [collection of client libraries](./libraries.md) that speak Wire. |
| botmemd | The memory server included in the [bundled release](./upgrading.md#what-changed). |
| botui | A [terminal client](./clients.md#botui) installed separately from the combined CLI. |
| capture | A thought a bot can file as a note, a subtask or a task. |
| chief | The initial bot created when botd starts without a bots directory. |
| client | A program that connects to the daemon. A front end is a client with a user interface. |
| daemon | The running botd process that coordinates work across clients. |
| decision | A question or approval waiting for a response. |
| harness | The software that runs an agent’s turns and handles its tools. |
| Heme | An [experimental harness](./architecture.md#heme) for supervised turns. |
| host | A local name for a daemon and its connection routes. |
| memd | The [default memory service](./memd.md). |
| memory server | A service that stores learned information and selects relevant memories for a turn. |
| model | The inference model requested from a harness. Its ID can include slashes. |
| origin | The [attribution](./commands.md#who-wrote-a-step) that botd records for a step or event. |
| Oxi | A client for Apple devices. |
| preset | A [named set of starting values](./configuration.md#preset-files) for a worker or an ask. |
| priming | The [memory context](./specs/priming.md) selected for a turn. |
| profile | A named configuration of a harness, including its account or provider settings. |
| project | A working folder on the daemon’s machine. |
| provider | An inference service that accepts model requests. |
| Pulse | A [terminal client available as a source preview](./clients.md#try-pulse). |
| session | A conversation on a project without a bot or task. An ask creates a session by default. |
| soul | An optional [Markdown file](./souls.md) that describes a bot’s voice and values. |
| standing thread | The ongoing conversation with a bot, shared across connections. |
| subtask | A task that belongs to a parent task. |
| task | Work assigned to one bot, with its own ID, status and outcome. |
| thread | A conversation that runs one turn at a time. |
| turn | The work an agent does in response to one input, including tool calls. |
| Wire | The [open protocol](./specs/wire/index.md) clients use to exchange requests, replies and events with botd. |
| worker thread | A conversation that a bot starts to handle part of a task. |

<a id="retired-words"></a>

## Older configuration terms

Check [profiles and providers](./configuration.md#profilesprofile) before adapting an example. A provider describes how to reach a model service. A profile selects a harness.

| Older term | Current term |
| --- | --- |
| provider instance | profile |
| Harness settings under `[providers.<instance>]` | `[profiles.<profile>]` |
| `driver` | `harness` |
| API driver | botd harness |
| `harness = "bitloop"` | `harness = "botd"` |
| profile file | preset file |
