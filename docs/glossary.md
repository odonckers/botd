---
title: Glossary
description: "Every word botd gives a meaning to, defined once: harness, profile, provider, preset, bot, task, thread and the rest, with the words they replace."
---

This page defines every word botd uses in its own sense. The docs, the configuration keys, the wire protocol and the code use these words, each with one meaning. A word that is not here has its everyday meaning.

## Where a bot's thinking comes from

Three words name the layers between a bot and a model.

```mermaid
flowchart LR
  bot["bot or session"] -->|"names profile/model"| profile["profile: home"]
  profile -->|"runs"| botdh["harness: the botd harness, botd's own"]
  botdh -->|"sends model calls to"| provider["provider: fireworks"]
  provider --> api[("the provider's API, with your key")]
  bot2["bot or session"] -->|"names profile/model"| profile2["profile: claude-work"]
  profile2 -->|"runs"| harness["harness: Claude Code, a fallback"]
  harness --> vendor[("the vendor's models, through your sign-in")]
```

- A **harness** is the program that runs an agent: it holds the conversation, offers the model its tools, runs them, and asks you before it acts. botd ships its own, drives any ACP agent such as Mistral Vibe, and falls back to Claude Code, Codex and pi.
- A **profile** is one setup of one harness, with its own sign-in and settings. `claude-work` and `claude-home` can be two profiles of Claude Code, each signed in to a different account. A bot names a model as `profile/model`, such as `claude-work/opus`.
- botd's own harness, the **botd harness**, is the main one. It has no sign-in of its own, so a profile that runs it names a **provider**: an inference service and your API key for it, such as Mistral, Fireworks AI or a model server on your own network.

Only the botd harness uses a provider. Every other harness reaches its vendor's models through its own sign-in. [Harnesses](./harnesses.md) lists each one, and [Configuration](./configuration.md#profilesprofile) has the keys.

## Terms

| Term | Meaning |
| --- | --- |
| ACP agent | A harness that speaks the [Agent Client Protocol](https://agentclientprotocol.com), such as Mistral Vibe. Its profiles set `harness = "acp"`. See [ACP agents](./harnesses.md#acp-agents). |
| activity log | Every step botd took: prompts, replies, tool calls, waits and decisions, in PostgreSQL. See [`botd log`](./commands.md#botd-log). |
| address | The name of a person or a bot, as `name@daemon`, such as `chief@home-mac`. Every message, event and step names its author by one. See [Who wrote a step](./commands.md#who-wrote-a-step). |
| agent | A model at work inside a harness: what reads a message, calls tools and answers. A thread's agent runs in the thread's harness. |
| agent tool endpoint | How an agent in a bot's thread calls back into botd. See [Agent tool endpoint](./specs/agent-tools.md). |
| bitloop | The standalone [agent loop library](./architecture.md#bitloop). The daemon uses it inside the botd harness. |
| bot | A named agent with a soul and a memory, declared in a bot file. |
| bot file | `$XDG_CONFIG_HOME/botd/bots/<name>.toml`, the file that declares a bot. See [Configuration](./configuration.md#bot-files). |
| botd harness | The harness botd ships: botd's own agent loop, also a library other programs can link. botd itself holds the conversation, runs the tools and asks you before it acts, and sends the model calls to a provider. Its profiles set `harness = "botd"`. See [The botd harness](./harnesses.md#the-botd-harness). |
| botd-mem | The memory server botd uses by default, in its own repository. See [botd-mem](https://github.com/odonckers/botd-mem). |
| capture | A thought you hand a bot with `botd capture`. The bot files it as a note, a subtask or a task. |
| chief | The bot botd writes on its first start, and the default bot. |
| daemon | `botd`, the long-lived process that owns all the work. |
| decision | A question that waits on you, from an agent or a harness, in the decision queue. Answer with `botd decide`. |
| front end | Any program that attaches to the daemon, such as [botui](https://github.com/odonckers/botd-tui) or the Raycast extension. |
| harness | The program that runs an agent: Claude Code, Codex, pi, an ACP agent, or the botd harness. See [Harnesses](./harnesses.md). |
| memory server | The service a bot remembers through, botd-mem unless you name another. See [botd-mem](https://github.com/odonckers/botd-mem). |
| model | What a harness runs a turn on, named as `profile/model`, such as `claude/opus`. |
| origin | Who wrote an event or a step (its author's address), how it came in, and whom it acts for. botd fills it in, and a client or an agent cannot set it. See [Who wrote a step](./commands.md#who-wrote-a-step). |
| preset | A named starting point for a worker thread: model, instructions, permission mode and tools. See [Preset files](./configuration.md#preset-files). |
| priming | What a bot reads from its memory before each turn. See [Priming](./specs/priming.md). |
| profile | One setup of one harness, with its own sign-in and settings, set as `[profiles.<profile>]`. Two profiles share no sign-in, session or environment. See [Configuration](./configuration.md#profilesprofile). |
| project | A folder where work happens: a repository, a folder of notes, anything. |
| provider | An inference service and your API key for it, set as `[providers.<provider>]`. Only the botd harness uses one. See [Providers](./harnesses.md#providers). |
| session | One agent on one project, with no bot, task or memory. |
| soul | A bot's voice, values and limits, in a Markdown file beside its bot file. See [Souls](./souls.md). |
| standing thread | The one thread where you talk to a bot. It keeps its history across restarts. |
| subtask | A task under another task. A task is done only when its subtasks are. |
| task | A described chunk of work owned by one bot. |
| thread | One agent conversation, which runs one turn at a time. |
| turn | One message to an agent and everything it does until it answers. |
| worker thread | A thread a bot starts for a task. It has no soul and no memory. |

## Retired words

botd used these words before it had the ones above. Read them as shown when you meet them in an old issue or a release note. The docs do not use them, and a test fails when a page does.

| Retired | Use instead |
| --- | --- |
| provider instance | profile |
| `[providers.<instance>]` | `[profiles.<profile>]` |
| `driver` | `harness` |
| API driver | botd harness |
| `harness = "bitloop"` | `harness = "botd"` |
| botmemd | botd-mem |
| profile file | preset file |
