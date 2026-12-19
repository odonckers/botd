---
title: Bitloop
description: "botd's own agent loop, named Bitloop and packaged as a library, so an iPhone app or any other program can chat with a model directly and still reach your daemons."
---

> **Partly built.** The `bitloop` and `bitloop-tools` crates exist in botd's workspace, and botd runs them as `harness = "bitloop"`. The conversation format spec, the Swift package and paired TCP are still planned, from step 3 of [In what order](#in-what-order). [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today.

botd ships one harness of its own: a small agent loop, modeled on pi's, that keeps the conversation, calls a model through a provider with your API key, runs the tools the model calls, and asks you before it acts. That loop lived inside the server, with no name but "the botd harness", until it was split out.

Bitloop is that loop with a name, cut free of the server. Any program can link it: botd, a phone app, a script, another daemon. A bit is the part of a harness that steers; the loop is the agent loop.

## Why a library

Some front ends want to talk to a model themselves. An iPhone app wants a quick chat that works when your laptop is asleep and your NAS is far away. It should not need a daemon to answer "what does this error mean". The same app also wants your bots, on your Mac and your NAS, over your tailnet.

```mermaid
flowchart LR
  subgraph phone["iPhone app"]
    bl["Bitloop"]
    cl["Swift client"]
  end
  prov["Mistral, an OpenAI-compatible server, later Anthropic and Gemini"]
  subgraph mac["Mac"]
    macd["botd"]
  end
  subgraph nas["NAS"]
    nasd["botd"]
  end
  bl -- "HTTPS, your API key" --> prov
  cl -- "paired TLS over your tailnet" --> macd & nasd
  macd & nasd -- "Bitloop inside, as a harness" --> prov
```

The phone runs two packages. Bitloop talks to the model directly, for quick chats with no bot. The Swift client from [Client packages](./sdks.md) talks to your daemons, for everything that belongs to a bot: its soul, its memory, its tasks and its threads. botd runs Bitloop too, as the harness it already is. One loop, the same everywhere.

## What Bitloop is

Four parts, so a program takes only what it can use:

| Part | What it does | Runs where |
| --- | --- | --- |
| The loop | Sends the conversation, streams the reply, runs tool calls, loops until the model stops calling tools or you interrupt it | Anywhere Rust runs: macOS, Linux, Windows, iOS, Android |
| Providers | The wire formats: `mistral` and `openai` first, `anthropic` and `gemini` later | Anywhere |
| Conversations | The JSONL file botd keeps today: entries with parent ids, turn marks, rollback, fork and compact. In memory, or in a file you name | Anywhere |
| Workspace tools | `read`, `grep`, `find`, `ls`, `edit`, `write`, `bash`, `fetch` and `search`, with their guards: closed credential files, stripped secrets, `fetch` kept off the local network | Desktops and servers only |

A tool is a trait, not a fixed list. A phone app offers its own: the calendar, the clipboard, a botd client call. botd offers the workspace tools and its agent tool endpoint, as it does today.

Approvals are a callback. The loop hands you a request with the tool, its input and what it would touch, and waits for allow or deny. botd answers it with the decision queue. A phone app shows a sheet.

What Bitloop does not do:

- **Hold a key.** You pass the key in. botd reads it from `key_file`. A phone app keeps it in the Keychain.
- **Send anything you did not ask for.** Requests go to the provider's `base_url` and to what a tool the caller gave it fetches. No telemetry, no update check.
- **Start a process.** Only the `bash` tool runs commands, and only where the caller links the workspace tools.
- **Know about bots.** Souls, memory and tasks stay in botd. A program that wants a bot talks to a daemon.

## How it reads

Rust:

```rust
use bitloop::{Agent, Conversation, Event, Provider};

let provider = Provider::mistral(key);
let agent = Agent::new(provider, "mistral-medium-latest");
let mut chat = Conversation::in_memory();

let mut turn = agent.send(&mut chat, "What does EADDRINUSE mean?");
while let Some(event) = turn.next().await {
    match event? {
        Event::Text(delta) => print!("{delta}"),
        Event::Ask(ask) => ask.allow(),
        _ => {}
    }
}
```

Swift:

```swift
import Bitloop

let agent = Agent(provider: .mistral(key: key), model: "mistral-medium-latest")
let chat = Conversation()

for try await event in agent.send("What does EADDRINUSE mean?", in: chat) {
    if case .text(let delta) = event { reply += delta }
}
```

## Where it lives

| Package | Name | Repository |
| --- | --- | --- |
| The loop, providers, conversations | `bitloop` crate | `odonckers/botd`, `crates/bitloop` |
| Workspace tools | `bitloop-tools` crate | `odonckers/botd`, `crates/bitloop-tools` |
| botd's harness adapter | `botd-harness-bitloop` | `odonckers/botd` |
| Swift | `Bitloop` | `odonckers/botd-sdk`, beside the Swift client |
| Kotlin | `bitloop` | `odonckers/botd-sdk`, later |

The Rust crates stay in botd's workspace, so botd's tests guard every change to the loop and one release publishes them. Other languages bind the Rust core with [UniFFI](https://github.com/mozilla/uniffi-rs) rather than port it: the loop, its guards and its file format stay one implementation, and a fix lands everywhere at once. The Swift package ships the core as an XCFramework built from the botd commit in `protocol/SOURCE`, the same pin the clients use.

TypeScript, Python and Go get Bitloop only when someone needs it. Their programs can already reach a model through many libraries. What they cannot get elsewhere is botd, which their clients already give them.

## What changes in botd

- `harness = "botd"` becomes `harness = "bitloop"`. This breaks existing config, so it lands with the code, not before. A profile that still says `botd` fails to load and names the new value.
- `crates/botd-harness-botd` splits three ways: `bitloop` takes the loop, providers and conversations; `bitloop-tools` takes the file, shell and web tools with their guards; `botd-harness-bitloop` keeps only what ties them to botd: the harness driver, the process ledger, the agent tool endpoint as a tool source, and the decision queue as the approval callback.
- The architecture spec gains `bitloop` and `bitloop-tools` as components that may not reach the store, the config or the server. That boundary is what makes them a library.
- The conversation file format moves into the docs as a specification of its own, so another program can read and write a Bitloop conversation. That also lets a chat started on the phone move to a bot later, if botd gains a wire call to import one.
- The glossary renames the botd harness to Bitloop, and adds "the botd harness" to its retired words.

## What the phone needs from botd

The Swift client reaches a daemon by a paired TLS route, because a phone has no SSH bridge. botd listens on TCP only from [milestone 7](https://github.com/odonckers/botd/blob/main/ROADMAP.md#milestones). For the iPhone app, paired TCP comes forward, as the bridge route did for the TUI. Over Tailscale, the route's address is the daemon's tailnet name, such as `nas.tailnet.ts.net:7443`, and pairing still pins the daemon's certificate, so nothing rests on the tailnet alone.

## In what order

1. This plan.
2. Split the crate in botd: `bitloop`, `bitloop-tools` and the adapter, with the spec change and the `harness = "bitloop"` rename. The loop's behavior does not change.
3. Specify the conversation file format: [Conversation files](../docs/specs/conversation.md).
4. `bitloop-ffi` and the Swift package in `botd-sdk`, with a test app that chats with a local OpenAI-compatible server in CI.
5. Paired TCP with TLS in botd, pulled forward from milestone 7, and the Swift client on it.
6. Publish the crates and the Swift package with botd's next release.
7. Kotlin, then other languages when asked.
