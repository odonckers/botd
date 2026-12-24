---
title: Harnesses
description: "Choose a model provider, an ACP agent, Claude Code or pi. Check which harnesses the daemon can run and how each one signs in."
---

> **Check availability.** Run `botd status` to see which profiles the local daemon registered. The configuration accepts `codex`, but `botd serve` skips the [native Codex profile](#codex) in the default build.

botd attaches a bot to a **harness**, the program that runs an agent: it holds the conversation, offers the model its tools, runs them, and asks you before it acts.

botd runs a model two ways, and we suggest both:

- **Directly, through an API.** The botd harness runs the agent loop itself, [bitloop](https://github.com/odonckers/bitloop), and calls an inference **provider** you choose with your own API key: Mistral, Fireworks AI, a model server on your own network, or any OpenAI-compatible API. Nothing sits between you and the model but botd, which you can read, configure and log. See [The botd harness](#the-botd-harness).
- **Through ACP.** The `acp` harness drives any agent that speaks the [Agent Client Protocol](https://agentclientprotocol.com), an open standard that editors such as Zed and JetBrains IDEs use too. Mistral Vibe, OpenCode, Gemini CLI and Goose speak it, and Claude Code and Codex can through adapters. botd talks to the agent only through the protocol, so any ACP agent is a full peer of botd's own loop. See [ACP agents](#acp-agents).

Claude Code and pi are [fallbacks](#fallbacks) for one person on their own machine. Each uses its own protocol and sign-in.

A **profile** is one setup of one harness, configured as a `[profiles.<profile>]` table in `config.toml`. A bot or a preset names a model as `profile/model`, so the same bot can run on Mistral at home and on another provider at work. When nothing names a model, a thread takes the first registered profile in this order — the botd harness, an ACP agent, pi, then Claude Code. The [glossary](./glossary.md#where-a-bots-thinking-comes-from) has a picture of the three words.

Whichever harness runs the turn, it reaches botd's data and tools the same way: through MCP. botd serves its [agent tool endpoint](./specs/agent-tools.md) to each harness as an MCP server named `botd` (pi, which loads no MCP, gets the same tools through a small extension), so a bot on OpenCode or Vibe hands off tasks, reads its memory and reports to you exactly as a bot on the botd harness does.

## Why botd keeps its own loop

botd could leave every turn to an outside harness and only serve data to it. We keep a loop of our own because three things need botd to own the turn:

- **Apps that run the loop themselves.** A phone app needs a loop it can link and run inside the app, for a quick chat when your daemons are out of reach. botd-loop is a library that can. An outside harness such as OpenCode or pi runs as its own process and cannot go inside an iPhone app.
- **Approvals on every tool call.** A household can trust a bot only if botd sees each edit, command and fetch before it runs, and asks when the rules say so. On its own loop, botd gates every call the same way. Outside harnesses each gate a little differently, and pi does not ask at all, so botd can run it only with full access.
- **A complete record.** botd logs every prompt, reply and tool call when it runs the loop. Through another harness it sees only what that harness reports.

So botd-loop stays a plain loop: a conversation, a few tools, a short system prompt, and no extras. Features belong in botd, outside the loop, where every harness gets them. ACP agents are full peers of the loop, not a second tier.

Every harness sits behind the same [harness interface](./architecture.md). The engine and every front end see the same threads, turns, approvals and events, whichever harness a thread runs in.

```mermaid
flowchart LR
  engine[botd engine] --> iface{{harness interface}}
  iface --> botdh[botd: botd-loop, direct to an API]
  botdh --> provider{{provider, with your key}}
  provider --> hosted[(Mistral, Fireworks AI, any OpenAI-compatible API)]
  provider --> local[(a model on your own network: Ollama, vLLM, LM Studio)]
  iface --> acp[acp: any ACP agent]
  acp --> agents[Mistral Vibe, Gemini CLI, Goose, OpenCode]
  iface -. fallback .-> claude[claude: Claude Code]
  iface -. fallback .-> pi[pi: pi --mode rpc]
```

## The harnesses

`harness` in a profile's table says which harness it runs.

| `harness` | Runs | Signs in with | First models |
| --- | --- | --- | --- |
| `claude` | `claude`, stream-json | Claude Code's own sign-in, or an API key | Claude |
| `codex` | [App Server](#codex) in an experimental build | Local owner’s CLI sign-in | One model per session |
| `pi` | `pi --mode rpc` | pi's own sign-in, or an API key | Every model pi supports |
| `acp` | Any [Agent Client Protocol](https://agentclientprotocol.com) agent | The agent's own sign-in, or an API key | Mistral Vibe |
| `botd` | Nothing: botd is the harness | A [provider](#providers), with your API key or none for a local server | Mistral, then any OpenAI-compatible server |

Profiles named `claude`, `codex`, `pi` and `mistral` need no `harness`: botd knows them. `claude` and `codex` exist without a table. The others exist once their table has at least one key. Any other name needs a `harness`, an `acp` profile needs a `binary` too, and a `botd` profile needs a `provider`.

### The botd skill

botd hands every agent it runs a built-in `botd` skill, built for the session when it opens, that says what botd is, which bot the agent is and what it may change. It is never written into your project or into the files of your agent's own home. Each harness takes it the way it has:

| Harness | How the skill arrives |
| --- | --- |
| `claude` | As a plugin folder botd keeps in its own data directory and passes with `--plugin-dir`. |
| `botd` | In the system prompt, as a `<skill name="…">` block after the tool list. |
| `acp` | As the first text block of the first prompt of a new session. The protocol has no system prompt, so a resumed session is not given it again. A prompt the agent does not accept does not use it up: it goes ahead of the next one. |
| `pi` | In the first prompt of a new session, ahead of your message. A resumed session already has it, but a resume that finds pi's session file gone starts a new session, and that one is given it. |
| `codex` | The experimental build passes the skill in `developerInstructions` when starting the thread. |

A harness with no way to hand a skill over is given none, and botd never falls back to writing a file into your project. An agent without the skill still has `botd help --agent`, which holds the same rules.

## The botd harness

With `harness = "botd"`, botd is the harness. It keeps the conversation, sends it to the model, runs the tools the model calls, and loops until the model answers without a tool call or the turn is interrupted.

The loop is modeled on pi's: one small loop, a handful of tools, a short system prompt, and nothing hidden. It is written in Rust inside botd, not run as pi, and it runs as tasks in the server, not as a child process. Only the commands it runs are processes.

### Where the conversation lives

The adapter may not reach botd's store, so it keeps each conversation as a file of its own, in botd's data folder: `$XDG_DATA_HOME/botd/conversations/<profile>/<id>.jsonl`. It is plain JSONL you can read, in the shape pi keeps its sessions, and [Conversation files](https://github.com/odonckers/bitloop/blob/main/docs/conversation.md), in botd-loop, specifies it. Every line is an entry with an id and the id of its parent, and the newest line is the end of the conversation. A line marks where each botd turn starts. The thread's native reference is the conversation's id.

Every thread operation is real, not emulated:

- **Resume** reads the file. A thread whose file is gone cannot resume, and botd says so. A last line that a crash cut short is cut off the file, so nothing is ever glued onto it, and every line is on disk before the loop acts on it. A tool call that never got a reply, as a crash leaves it, is answered with an "interrupted" reply in the next request, so the server does not refuse it. A recorded id that is not a plain conversation id is a broken thread.
- **Steer** adds your message before the model's next call. A message that arrives after the loop decided to stop waits for the next turn, and so does one with an attachment.
- **Rollback** appends a line that points back at the end of a turn, or at the start. Nothing is rewritten, so the file keeps what was cut.
- **Fork** copies the entries up to a turn into a file of its own for the new thread.
- **Compact** asks the model for a summary and appends it. The next request starts from the summary.

The botd harness takes no attachments yet: a message with one fails its turn and says so.

### Tools

botd's own tools, one set for every model, one kind each. `tools` in a profile, bot file or `[ask]` decides which the model is offered at all. A tool it is not offered, it cannot call.

| Kind | Tools |
| --- | --- |
| `read` | `read`, `grep`, `find`, `ls` |
| `edit` | `edit`, `write` |
| `shell` | `bash` |
| `web` | `fetch`, and `search` where a search script is configured |

The agent tool endpoint's tools (`botd` commands, `message_bot`, memory and the rest) reach the model whatever the kinds. The loop is a small MCP client over HTTP for the endpoint: it lists the tools when the thread's first turn starts and offers them as `botd__<name>`. They run without asking, as they do for Claude Code. The endpoint is on this machine, so it is reached without any proxy, and its token never passes through one. If the endpoint does not answer, the turn fails and says so. Skills are not built yet, so the loop offers none.

Every command runs in the thread's folder, in a process group of its own, recorded in the process ledger like any harness process. An interrupt, or closing the session, kills the group, and anything a command left running ends with the command. Its environment is the profile's, and never holds the API key: a command never sees the key. Standard error joins standard output, and the model gets the last 2000 lines or 50 KiB. `read`, `grep` and `find` give the first 2000 lines or 50 KiB, and say how to ask for more.

botd runs no sandbox of its own at first, and a path may name any file you can, so `bash` needs approval in every mode but `full_access`, and the docs say so plainly. A thread you give `web` can send a URL out, and the page it fetches can say what to fetch next, so three limits hold in every mode:

- **Credentials stay closed.** `read`, `grep`, `find`, `ls`, `edit` and `write` refuse the files in the `env_files` of every configured profile and the `key_file` of every provider, and `/proc/self` and the daemon's own `/proc/<pid>`, by any name: a relative path, a symlink, a hard link. Leaving the thread's folder is allowed, and `bash` is not covered, so it asks in the modes that ask.
- **Secrets are stripped.** Every key and token botd holds is replaced with `[redacted]` in what a tool brings back, before it goes to the model or the conversation file: the key of every provider, the values of `env`, `env_files` and `inherit_env` of every configured profile, and the thread's tool token. A secret shorter than six characters is left alone, as in the activity log.
- **`fetch` stays off this machine's network.** It refuses loopback, private (`10/8`, `172.16/12`, `192.168/16`), shared (`100.64/10`), link-local (`169.254/16`, `fe80::/10`), unique-local (`fc00::/7`), unspecified and multicast addresses, and IPv4-mapped forms of them, whether the URL writes the address, a name resolves to it, or a redirect points at it. The host of `base_url` and the hosts in `fetch_allow` are the exceptions. Behind a proxy (`HTTPS_PROXY`), the proxy resolves names, so botd can check only an address written in the URL or a redirect. A body is read a chunk at a time and cut at 2 MiB.

In `approval_required`, `fetch` asks before it runs and shows the URL. In the other modes it asks nothing.

`search` needs a search backend, and botd does not pick one for you. `[profiles.<profile>] search` names a script that takes a query and prints results, in the same form as the [routine scripts](https://github.com/odonckers/botd/blob/main/ROADMAP.md#routines-webhooks-and-scripts). The script must be an executable file. botd runs it in the thread's folder with the profile's environment, gives it the query as its one argument, and waits 60 seconds at most. With no script, `web` gives only `fetch`, and the model is offered no `search`.

### Approvals

The permission modes work as they do for every harness. botd asks you through the same decision queue.

| Mode | Asks before |
| --- | --- |
| `approval_required` | every edit, every command and every `fetch` |
| `auto_accept_edits` | every command |
| `full_access` | nothing |

The ask is a request with two options, allow once and deny. It names the file an edit or write would really touch, with symlinks resolved, and shows the lines an edit removes and adds or the start of what a write puts in the file, cut short. For a command it shows the command, and for `fetch` the URL. A denied call is not run, and the model is told the user denied it. An interrupt withdraws a request that is open. There is no "always" option yet.

`auto` is not offered: it means the harness's own judgement of what to ask, and the botd harness has none. botd does not invent one.

### What a `botd` profile declares

`approval_required`, `auto_accept_edits` and `full_access`; resume, rollback, fork and compact; interrupt; a model change that applies at once; command approval; MCP tools; and steering with text. It declares no plan mode, no subagents and no structured questions, because the loop has none. A change of permission mode applies from the next turn.

### The system prompt

The system prompt is short, as pi's is: what the agent is, the tools it has with a line each, a few rules, the project's `AGENTS.md` (or else `CLAUDE.md`) when the user trusts the project, today's date and the working folder. A bot's soul, instructions and memory reach the model in the message, as they do for every harness, so the prompt holds none of them.

### Providers

A provider is an inference service and your API key for it, as a `[providers.<provider>]` table. A `botd` profile names one in its `provider` key, and several profiles may name the same one. Its `api` names the wire format, and `base_url` says where to send it. `mistral` and `openai` need neither. [Configuration](./configuration.md#providersprovider) lists every key.

| `api` | For | First |
| --- | --- | --- |
| `mistral` | Mistral's chat completions API | Yes |
| `openai` | Any OpenAI-compatible chat completions server: Ollama, LM Studio, vLLM, llama.cpp, OpenRouter | Yes |
| `gemini` | Google's Gemini API | Later |
| `anthropic` | Anthropic's Messages API | Later |

A local server needs no key:

```toml
[providers.local]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"   # Ollama

[profiles.local]
harness = "botd"
provider = "local"
```

## ACP agents

The `acp` harness speaks the [Agent Client Protocol](https://agentclientprotocol.com), an open standard for talking to coding agents, and is the second of botd's two main paths. botd reaches the agent only through the protocol, asks you before it acts, and records every step, as with the botd harness. Mistral Vibe is the first agent botd configures for you, below. Gemini CLI, Goose, OpenCode and other agents speak ACP too, and a profile for one is a few lines:

```toml
[profiles.goose]
harness = "acp"
binary = "goose"
args = ["acp"]
```

botd learns what the agent can do when the server starts. It runs the agent once, reads its `initialize` reply, opens one session in an empty folder with no MCP server, and offers nothing the two do not show. So an agent that is not installed or not signed in then offers no permission modes until the server restarts.

An agent with no session modes gets `approval_required`, because ACP agents ask before they act and botd passes every request to you. An agent with modes botd cannot name gets no permission mode, because botd cannot tell what they allow. One that cannot load or resume a session cannot resume a thread in a new process, and botd says so on the thread. An agent whose tools botd cannot limit runs only where `tools` lists every kind. botd advertises no client capability, so the agent reads files and runs commands itself. botd's own tools reach the agent as an HTTP MCP server named `botd`, sent inside `session/new`, so the token is on no command line. A thread that needs them, such as a task's worker, does not start on an agent without HTTP MCP.

For agents botd knows, such as Mistral Vibe, a small table in the adapter maps botd's permission modes, tool kinds and telemetry setting to the agent's own. An agent botd does not know gets only what plain ACP gives.

## Mistral

Mistral comes both of botd's main ways: its own agent, Vibe, through ACP, and its API with the botd harness, under [Providers](#providers). Configure either, or both.

### Mistral Vibe, through ACP

[Mistral Vibe](https://docs.mistral.ai/vibe/) is Mistral's coding agent. It ships `vibe-acp`, an ACP server that editors such as Zed, JetBrains IDEs and Xcode already use. botd drives it the same way.

```toml
[profiles.mistral]
# harness = "acp" and binary = "vibe-acp" are the defaults for this name.
home = "~/.vibe"   # passed as VIBE_HOME
```

Sign in once with `vibe --setup` in a terminal, or put `MISTRAL_API_KEY` in a key file named in `env_files`. botd never offers a sign-in of its own and never reads Vibe's stored key.

What botd maps, and how:

| botd | Mistral Vibe |
| --- | --- |
| `approval_required` | the `ask` mode |
| `auto_accept_edits` | the `accept-edits` mode |
| `auto` | the `smart-approve` mode, which Vibe may hide; botd offers it only when the session lists it |
| `full_access` | the `auto-approve` mode |
| Model | the session's `model` config option, set before each turn |
| A `thinking` model option | the session's `thought_level` config option, where the model has levels |
| Interrupt | `session/cancel` |
| Resume a thread | `session/resume` where Vibe offers it, else `session/load`, with the recorded session id |
| Fork | not yet: `session/fork` copies the whole session, and a botd fork may cut at a turn |
| `tools` | `enabled_tools`, set with `VIBE_ENABLED_TOOLS` for the process, which beats Vibe's user and project config files (agent files are checked below): `web` is `web_fetch` and `web_search`, `read` is `read_file` and `grep`, `edit` is `edit` and `write_file`, `shell` is `bash` |
| No telemetry | `VIBE_ENABLE_TELEMETRY=false`, always |

botd checks three things Vibe could otherwise get past it:

- **Tool limits.** A Vibe agent file can set its own tools, and Vibe lets it win. So when `tools` leaves out a kind, botd refuses the thread if any file in `$VIBE_HOME/agents/` or the project's `.vibe/agents/` sets `enabled_tools` or `disabled_tools`, and names the file.
- **Project trust.** Vibe keeps its own list of trusted folders. When botd does not trust a project and Vibe does, botd refuses to open the session and says which entry to change.
- **Sign-in at start.** botd learns Vibe's modes when the server starts, waiting 10 seconds at most. A Vibe that is signed out or silent then is logged as degraded and offers no permission mode until botd restarts.

Vibe's approval options reach you unchanged, as with every harness. A Mistral plan you signed in to through Vibe serves only you, like a Claude or ChatGPT plan. A shared bot is run on an API key.

For the Mistral API itself, with no CLI, use the botd harness: see [Providers](#providers).

## Fallbacks

Claude Code and pi bring their own loop, their own tools and their own sign-in. botd drives each one unmodified, through the protocol it ships, and maps it to the same threads, approvals and events.

Neither Claude Code nor Codex speaks ACP itself today. Adapters do exist: [claude-agent-acp](https://github.com/agentclientprotocol/claude-agent-acp), built on the Claude Agent SDK, and [codex-acp](https://github.com/agentclientprotocol/codex-acp), built on the Codex App Server. Both began at Zed and now live in the Agent Client Protocol project. The `acp` harness runs either one as a full ACP agent, like any other:

```toml
[profiles.claude-acp]
harness = "acp"
binary = "claude-agent-acp"
env_files = { ANTHROPIC_API_KEY = "~/.config/botd/keys/anthropic" }
```

botd's own checks have not covered these adapters yet. Give an adapter an API key. For a Claude plan login, use the `claude` harness below, which runs the unmodified `claude` command you signed in to.

We suggest the fallbacks for one person on their own machine. A plan login serves only the person who signed in, and the vendor's own program decides what the agent sends and where. A daemon that runs all the time, or that others use, runs on the botd harness or an ACP agent, with an API key you hold. [Accounts and terms](#accounts-and-terms) has the rules.

## Claude

The `claude` harness is [Claude Code](https://code.claude.com), signed in with your Claude plan or an API key. A profile named `claude` exists with no configuration.

botd runs Claude Code the way you would run it from a script: the unmodified `claude` command, signed in by you. Anthropic's terms allow that for your own use. This section says what that means for how you set botd up.

The rules come from Anthropic's [legal and compliance page](https://code.claude.com/docs/en/legal-and-compliance) and [Consumer Terms](https://www.anthropic.com/legal/consumer-terms). If this section and those disagree, those win. Tell us in an issue, and we fix it.

### What botd does with your sign-in

You sign in with `claude` itself, in a terminal, before botd starts a session. botd then starts `claude -p` with your own config directory, so the CLI uses your sign-in as it would anywhere else.

botd never:

- offers a sign-in screen of its own;
- asks for, reads, copies, stores, logs or forwards your session or OAuth token;
- replaces Claude Code's system prompt or changes how it identifies itself;
- passes `--bare`, which skips the plan sign-in.

For the same reason, botd refuses a config that passes `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_OAUTH_REFRESH_TOKEN` or `CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR` in `env`, `env_files` or `inherit_env`. A plan signs in through `claude`, and an API key goes in `env_files`.

### One person per plan

A plan login serves only the person who signed in. Your own devices can attach to your botd: your laptop, your phone, Raycast, a second terminal. Other people cannot use botd on your plan, even on your machine.

When someone else wants to use your server, they attach to a profile set up with their own API key, or they run their own botd. A server shared by a team runs on an API key or a cloud account the team holds, never on one person's plan.

### Plan limits assume ordinary use

Anthropic's plan limits "assume ordinary, individual usage of Claude Code and the Agent SDK". botd can run many sessions and bots at once, which can go past that without you noticing. Keep the number of sessions you run at once modest, and run heavy or always-on work on an API key.

When Anthropic refuses a turn for billing, puts the account on hold, or a limit is reached, the turn fails with that reason first, in plain words. Claude Code reports when a usage limit resets only with `CLAUDE_CODE_RETRY_WATCHDOG` set; set it in the profile's `env` to see the time.

### Use an API key for heavy or shared bots

A second Claude profile with an API key keeps that work off your plan. Create a key in the [Claude Console](https://platform.claude.com), save it in a file only you can read, and name the file in `env_files`:

```toml
[profiles.claude-api]
harness = "claude"
display_name = "Claude (API key)"
home = "~/.config/claude-api"
env_files = { ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic" }
```

`home` gives the profile its own Claude Code config directory, so it does not pick up your plan sign-in. Choose the profile in the model picker. [Configuration](./configuration.md#profilesprofile) lists every key.

### Two sign-ins, picked by folder

If you have two Claude logins of your own, such as work and personal, give each its own profile and let the folder a project sits in choose which one it uses.

Make one profile for each login. Each needs its own `home`, the config directory botd passes to Claude Code as `CLAUDE_CONFIG_DIR`:

```toml
[profiles.claude-work]
harness = "claude"
display_name = "Claude (work)"
home = "~/.config/claude-work"

[profiles.claude-personal]
harness = "claude"
display_name = "Claude (personal)"
home = "~/.config/claude-personal"
```

Sign in to each one yourself, with `claude` and the same directory, before botd starts a session on it:

```sh
CLAUDE_CONFIG_DIR=~/.config/claude-work claude
CLAUDE_CONFIG_DIR=~/.config/claude-personal claude
```

Then set the default model by folder. The model is `profile/model`, so naming the profile picks the sign-in:

```toml
[threads]
default_model = "claude-personal/opus"

[[folders]]
path = "~/work"

[folders.threads]
default_model = "claude-work/opus"
```

A new session in a project under `~/work` now takes `claude-work/opus`, and so the work login. A session anywhere else takes the personal one. This holds for a session you start with `botd new` or from the TUI, for a `botd ask` that runs in a project (`--here`, or `[ask] run_in = "here"`) when `[ask]` and its preset name no model, and for a worker a bot starts on a task in the project when the bot's file names no model or model options. The server asks for the project's settings when the thread starts, so an edit to `config.toml` or to a project's `.botd.toml` applies to the next thread.

A thread already running keeps its profile, and you can pick another model in the model picker. A project can choose a model in its own `.botd.toml`, which wins over the folder. A bot whose file names a model keeps it everywhere, and a bot's own standing thread takes `[threads] default_model`, as it has no project. See [Settings by folder](./configuration.md#settings-by-folder-folders) for the rules.

Both logins are yours, so this stays within [one person per plan](#one-person-per-plan).

### Projects you have not trusted

Without `--bare`, `claude -p` runs a project's hooks and starts the MCP servers in its `.mcp.json`, with no trust prompt. botd runs Claude Code in a project you have not trusted without that project's own Claude Code settings, and every project starts untrusted. Read the project's settings, then run `botd project trust` in its folder. [`botd project`](./commands.md#botd-project) lists what is skipped until you do.

### The botd tools

A bot's standing thread and its worker threads get an MCP server named `botd`, which holds the tools they call to start workers, message threads and report tasks. botd passes it with `--mcp-config`, and the config names an environment variable, `BOTD_TOOL_TOKEN`, in its `Authorization` header, so the thread's token is in the Claude Code process's environment and never on its command line. Its tools run without asking, because they act only as the thread. [Agent tool endpoint](./specs/agent-tools.md) lists them. A plain session gets no `botd` server.

### Claude Code versions

botd supports the Claude Code versions it was checked against and refuses newer minor versions until they are checked. Claude Code plans to make `--bare` the default for `-p`, and bare mode does not use your plan. botd raises its version limit only after it confirms that `-p` still uses your sign-in.

## Codex

The default build skips the native `codex` profile. An experimental source build supports one local owner sending text over the Unix socket. It uses Codex CLI 0.179.0 and the owner's existing ChatGPT sign-in. The live check has verified session startup only. A successful model answer is still pending.

Build with `cargo build --locked -p botd --features local-codex`. In a separate botd configuration, use the absolute path to the pinned executable and the home directory of that CLI. Choose a model available to your account.

```toml
[server]
listen = []

[memory]
server = "off"

[threads]
default_model = "codex/gpt-5.4"
permission_mode = "approval_required"

[profiles.claude]
enabled = false

[profiles.codex]
binary = "/absolute/path/to/codex"
home = "~/.codex"
max_sessions = 1
```

Start `target/debug/botd serve` and check `target/debug/botd status` in a second terminal using the same botd configuration. Registration requires an explicit profile, no TCP listeners, no custom arguments or environment settings and no default model options. Startup checks the effective CLI configuration too. Configured MCP servers, custom providers, a base URL override or notification commands can prevent a session from opening. Leave your regular settings intact if they are incompatible.

Set a default model for the local profile. To choose another for a new conversation, run `botd new --model codex/gpt-5.4 "Explain this error"` or use the [botui model picker](./clients.md#choose-a-model-for-a-new-session). Substitute your enabled profile name and a model your account can use. The adapter checks that Codex confirms the requested model before sending the prompt. The choice stays fixed for the thread, including when resuming native history. Model options and mid-thread switches are unsupported.

The CLI works in a temporary directory, outside the selected project. The default local profile excludes bots, project commands and external tools. You can interrupt a turn and reconnect a client to the running session. With the configuration above, botd keeps its transcript and the native Codex thread ends when the session closes. Start a fresh thread after a daemon restart.

### Recover after an authorization failure

A local sign-in can still be rejected by the provider. If Codex ends a turn with an authorization error, botd records a fixed message, closes the session and leaves the failed turn in the transcript. It never starts a login or resubmits that prompt. Intermediate retries inside the CLI do not end the session.

Check the configured CLI as the daemon user on the machine where it runs. Use the same executable, CLI home and account as the profile. For the example above, run the following command in a private terminal.

```sh
CODEX_HOME="$HOME/.codex" /absolute/path/to/codex login status
```

If needed, use the CLI's own sign-in flow there. Keep login material and device codes out of chat, logs and configuration. If the CLI reports a login but still cannot answer, resolve the account or model access issue with the provider first.

When ready, send a new message. The new CLI process checks the account and effective settings again. A signed-out attempt stops before submitting the message. The [history profile](#keep-a-codex-conversation-across-restarts) also verifies the original native thread on resume. For temporary sessions, restate any context you need. If a task failed, review its outcome before submitting a new one.

### Talk directly to a standing bot

The experimental `codex-chat` profile accepts direct messages from the owner on the local Unix socket. Each turn checks the recorded sender before opening or reusing a session. The profile can also serve a plain session. It cannot run workers, take inbox deliveries, handle tasks submitted with `botd run` or call agent tools. Use a separate test configuration with no queued work. If you accidentally submit a task, the first delivery fails and the task stays pending. Cancel it with `botd task <id> --cancel`. Changing a bot's profile can replace its standing thread.

Keep the server, memory and Claude settings from the Codex example. Replace the threads and Codex sections with the following settings.

```toml
[threads]
default_model = "codex-chat/gpt-5.4"
permission_mode = "approval_required"

[profiles.codex]
enabled = false

[profiles.codex-chat]
harness = "codex"
binary = "/absolute/path/to/codex"
home = "~/.codex"
max_sessions = 1
```

Restart botd. Run `botd bots` and find the standing thread ID of a bot using this profile, such as chief in a new installation. Open `botui attach --thread <id>` and send a message. The CLI stays in a temporary directory without project tools or an agent token.

The bot's soul and instructions go to Codex with the message. With memory off, botd retains the transcript locally and starts a fresh CLI context when the old session ends. To test durable recall, start `botd-mem serve` under the same OS account, set `server = "botd-mem"` in the memory section and restart botd. Memory can include private information. Enable it only if you intend to send the selected memories to Codex. Use [botd memory](./commands.md#botd-memory) to inspect stored episodes.

### Run a standalone text task

Use the experimental `codex-task` profile when the local owner needs a recorded result from a single text request. In the [standing bot example](#talk-directly-to-a-standing-bot), replace both occurrences of `codex-chat` with `codex-task`. Start with a fresh test home and no pending inbox items. Restart botd, check the bot inventory with `botd bots`, then submit a task.

```sh
botd run --bot chief --wait "List three edge cases for a date parser."
botd tasks --all
```

The first line of standard output is the task ID. Use `botd task <id>` to read the recorded result after restarting the daemon. To watch the standing thread, run `botui attach --thread <id>` with the **standing thread ID** from `botd bots`. Use Ctrl+X then l to focus Tasks.

Each turn gets a fresh CLI session. The daemon verifies the original inbox sender and checks the task still belongs to the bot. Only independent tasks submitted through the local owner socket are eligible. The project associated with the task is a label for this workflow. The CLI has no access to its files, commands, workers or agent tools. The bot may receive its instructions and selected memories as in the chat example. A refused capture or delegation can leave an inbox item pending. Keep this profile separate from bots that process other inbox work.

For a completed turn, the daemon takes a final reply beginning with `DONE:` as the result and `FAILED:` as a failure. Missing, empty, oversized or malformed results fail the task. Interruption and failed execution also fail the task. A task with prerequisites is refused before inference. A successful text result records the model's answer. It provides no evidence of changes to a project.

### Approve one text assignment for a Codex worker

The experimental `codex-worker` profile lets a standing bot ask for one text reply from Codex. The parent needs a harness that can call `start_worker`. Neither `codex-chat` nor `codex-task` can act as that parent. Keep the parent's default model, set `threads.permission_mode` to `"approval_required"`, leave default model options empty and disable TCP listeners. Add the worker to the local daemon configuration.

```toml
[profiles.codex-worker]
harness = "codex"
binary = "/absolute/path/to/codex"
home = "~/.codex"
max_sessions = 1
```

Create `$XDG_CONFIG_HOME/botd/presets/review.toml` (by default `~/.config/botd/presets/review.toml`) and select a model available to your account.

```toml
model = "codex-worker/gpt-5.4"
tools = []
permission_mode = "approval_required"
instructions = "Answer concisely."
```

Restart botd. Submit a new top-level task through the local socket and ask the standing bot to use the `review` preset. In the standing thread, read the recipient, model, instructions and prompt before approving. The parent can include sensitive information in the assignment. Approval sends that text to Codex and returns the reply to the requesting bot. Deny any unexpected request.

Each assignment requires a separate local decision. An answer from another device or a change to the reviewed preset cannot release the assignment. The worker runs outside the project without tools, bot credentials or follow-up messages. The standing bot remains responsible for reporting the task result.

### Coordinate one local task with two Codex profiles

The experimental `codex-coordinator` profile lets the local owner's standing bot propose a text assignment without receiving an agent token. In a fresh local configuration, keep the worker and review preset above. Replace the threads section and add the coordinator profile. Disable TCP listeners. Choose a model available to the signed-in owner.

```toml
[threads]
default_model = "codex-coordinator/gpt-5.4"
permission_mode = "approval_required"

[profiles.codex-coordinator]
harness = "codex"
binary = "/absolute/path/to/codex"
home = "~/.codex"
max_sessions = 1
```

Restart the daemon. Submit the task through the local socket.

```sh
botd run --bot chief 'Use the review worker preset to check the claim that all primes are odd. Give a counterexample if needed.'
botd bots
```

Attach botui to the standing thread. Open Tasks with Ctrl+X then l. A model may answer directly or propose a worker. If a decision appears, select it and press Enter. Read the whole assignment before choosing **a** or **d** and confirming with Enter. An approval can send the assignment to the worker and the original task and worker result to the coordinator for a fresh final turn. Each parent turn can also receive the bot's instructions and relevant memories. Use `botd task <id>` to read the recorded outcome.

A denial or refused launch ends the task locally. A failed or interrupted worker cannot trigger a final inference. The final reply must report success or failure. It cannot start a second worker. This workflow accepts independent local owner tasks only. It grants no permission to a peer or another device. The [worker rules](./specs/agent-tools.md#worker-profiles-that-require-the-local-owner) explain how the engine binds the decision to the assignment.

### Keep a Codex conversation across restarts

To opt into native history, keep the server, memory and Claude settings above and replace the threads and Codex sections with these settings.

```toml
[threads]
default_model = "codex-history/gpt-5.4"
permission_mode = "approval_required"

[profiles.codex]
enabled = false

[profiles.codex-history]
harness = "codex"
binary = "/absolute/path/to/codex"
home = "~/.codex"
max_sessions = 1
```

Start a new session. Existing temporary threads cannot be converted. Codex now also stores conversations in its own home, separately from the botd transcript. Manage retention in both places.

After a restart, reopen the same botd session and send a follow-up. The driver asks Codex for the saved thread by ID in a fresh temporary directory. It checks the returned identity, model, provider and workspace restrictions before sending the follow-up. If restoration fails, the driver reports an error and leaves the conversation in place. It never silently starts a replacement thread. Recovery has been exercised with an offline provider. Live account recovery still needs verification.

### Review a file with Codex

The experimental `codex-review` profile lets a local owner send a source file to Codex after reviewing a request in botui. It uses temporary Codex threads. The CLI stays in a scratch directory with shell commands, project hooks and edits disabled. The daemon handles the file request.

First register the project with a plain session. Inspect the directory and its configuration before running [botd project trust](./commands.md#botd-project). This trust setting applies to other harnesses too. Replace the threads and Codex sections from the first example with the following and restart the daemon.

```toml
[threads]
default_model = "codex-review/gpt-5.4"
permission_mode = "approval_required"

[profiles.codex]
enabled = false

[profiles.codex-review]
harness = "codex"
binary = "/absolute/path/to/codex"
home = "~/.codex"
max_sessions = 1
```

From the trusted project, try a new session with a relative path.

```sh
session=$(botd new "Use botd_read to review src/lib.rs for missing error handling")
botui attach --thread "$session"
```

The request names the file. **Read once** sends its contents to Codex. Choose **Deny** to withhold it or **Cancel turn** to stop. An unanswered request expires after two minutes. Each new read needs a separate decision. Keep secrets out of files you approve. The tool result in botd records the path and outcome. The assistant can quote source in its reply, which is part of the transcript.

The adapter accepts regular UTF-8 files up to 32 KiB with one link. Paths are limited to 128 ASCII characters using letters, digits, hyphens, underscores, dots and directory separators. Hidden components, symlinks and parent traversal are refused. Supported extensions are `rs`, `go`, `py`, `js`, `mjs`, `jsx`, `ts`, `tsx`, `swift`, `c`, `h`, `cpp`, `hpp`, `java`, `kt`, `rb`, `css`, `html`, `sql`, `sh` and `md`. If a file is replaced during review, request it again.

### Create one source file with Codex

The experimental `codex-create` profile adds the `botd_create` tool to the file review workflow. It uses the same temporary CLI thread and project trust check. Every read and every creation needs a new decision. To opt in, replace both occurrences of `codex-review` in the example above with `codex-create`, restart botd and start a new session in the trusted project.

```sh
session=$(botd new "Use botd_create to propose a new hello.rs with a minimal Rust greeting")
botui attach --thread "$session"
```

Review the file name and the entire proposal before choosing **Create file**. Scroll up for long proposals. The preview uses a JSON string so you can see newlines, tabs and backslashes. The proposal becomes part of the transcript even if you choose **Deny**. Keep secrets out of proposals. Use **Cancel turn** to stop the turn. An unanswered request expires after two minutes.

Only new files directly in the project root are eligible. The name must start with a letter or digit and follow the source file rules above. The content must be 1 to 4,096 bytes of printable ASCII, tabs or line feeds. The daemon creates a private file without granting execute permission. It will refuse an existing name, including a symlink or a file added while you were reviewing. If a write fails or the connection drops, inspect the destination before retrying. A partial or completed file may remain. The CLI cannot run the new code, replace existing files or remove them. Review generated code before building the project.

### Replace one source file after review

The experimental `codex-edit` profile lets the local owner replace a small existing file in a trusted project on macOS or Linux. In the file review example, change both occurrences of `codex-review` to `codex-edit`. Restart the daemon. Start in a project you control and save or commit any pending work first.

```sh
session=$(botd new "Use botd_read on src/lib.rs, then use botd_edit to propose a spelling correction")
botui attach --thread "$session"
```

1. Review the path. **Read once** sends the file to Codex. An approved read applies only to the next file request for that path in the same turn.
2. Review the entire proposed replacement in botui. Press **v** to read the full request, then **v** again to return to the choices. The JSON string contains every new byte, including escapes for tabs, quotes and line breaks. The proposal is recorded even if you deny it. Keep secrets out of source files and proposals.
3. Choose **Replace file** to apply the text once, **Deny** to leave the file alone or **Cancel turn** to stop. Ask for a fresh read before another edit. Read permission alone never approves a write.

The source must meet the read rules above and fit in 4,096 bytes. The replacement must contain 1 to 4,096 bytes of printable ASCII, tabs or line feeds. The daemon refuses executable files, files writable by other users, links, files with extended attributes and unsupported filesystems. Use ordinary owner-writable source files without special permissions or ACLs. This profile cannot create new source files or run commands.

The daemon checks the file identity and approved bytes again, takes an advisory lock and exchanges the file with a prepared replacement. Stop other writers first. An editor can ignore an advisory lock. If another save races the exchange, a sync fails or the daemon stops unexpectedly, inspect both the source and any adjacent `.botd-edit-*` file before retrying. That file can contain the prior version or the proposal. Keep recovery files private and out of commits.

### Check a shell script without running it

The experimental `codex-check` profile adds one command to the read and replacement workflow. To opt in, replace both occurrences of `codex-review` in the review example with `codex-check`, restart botd and open a session in your trusted project. For example, with an existing `src/test.sh` file, run

```sh
session=$(botd new "Use botd_check on src/test.sh and tell me whether the syntax check passed")
botui attach --thread "$session"
```

Choose **Check syntax** to let botd read that file once and pass its contents to the system parser. The command is fixed at `/bin/sh -n -s`. The file goes to standard input. The parser runs from `/` without the daemon's environment. It reports status only. A check does not send source or diagnostic text to Codex. A separate **Read once** decision would share the source.

The file must follow the review rules and have a lowercase `.sh` extension. If the file changes during review, request a new check. **Deny** rejects one request and **Cancel turn** stops the turn. Each request expires after two minutes. The parser has a three-second limit. A failed check can also mean that botd could not read the snapshot or start the parser. A pass says nothing about runtime behavior or compatibility with a different shell.

### Offline Codex tests

The offline tests use a pinned Codex App Server with a disposable home and a local scripted provider. They do not require an account.

In those tests, threads share one App Server per profile. Closing an active session while another session is open interrupts only the closing thread. The adapter waits for Codex to confirm that the turn ended. If it cannot confirm the stop, it shuts down the server and reports each unfinished turn as failed so the caller can retry. Closing the last session stops the server.

## pi

[pi](https://github.com/badlogic/pi-mono) is a small, open coding harness with many providers and models. botd drives it through its RPC mode, as it drives Claude Code, for anyone who already uses pi or wants a model only pi reaches.

```toml
[profiles.pi]
# harness = "pi" and binary = "pi" are the defaults for this name.
home = "~/.pi/agent"   # passed as PI_CODING_AGENT_DIR
```

| botd | pi |
| --- | --- |
| Turn | `prompt`, ended by `agent_settled` |
| Steer | `steer` |
| Interrupt | `abort` |
| Model | `set_model`, from `get_available_models` |
| A `thinking` model option | `set_thinking_level` |
| Compact | `compact` |
| Resume | pi's session files, kept in `$XDG_DATA_HOME/botd/pi-sessions/<profile>/` with `--session-dir`. botd stores pi's session id and opens the file with `switch_session`. If the file is gone, the thread starts a new pi session. |
| Fork and rollback | Not offered. pi's `fork` switches the process's own session, and its entries do not map to botd's turns reliably. |
| Attachments | Not sent yet. |
| `tools` | `--tools`: `read` is `read`, `grep`, `find` and `ls`, `edit` is `edit` and `write`, `shell` is `bash`. pi has no web tool, so a thread allowed only `web` gets no built-in tool. |
| The botd tools | A small extension file in a private temporary folder registers them as `mcp__botd__<tool>` and calls botd's endpoint over HTTP itself. The folder also holds the token in a file the extension reads once and deletes, so the token is never in pi's environment or in the extension, and botd removes the folder when the thread closes. |
| No network of its own | `PI_OFFLINE=1`, always |

A thread that limits tools or has the botd tools loads no extension of the user's, because an extension could widen the tool set while it runs. A thread with the botd tools loads only botd's extension. pi's MCP support is not loaded, so no server in `~/.pi/agent/mcp.json` or a trusted project's `.pi/mcp.json` starts, and a server named `botd` there changes nothing. A thread with no botd tools starts pi with `--no-mcp`.

Two things follow for a user of pi. Adding the endpoint turns the user's own pi extensions off for that thread. And an extension of the user's that replaces pi's MCP support is not told about `--no-mcp`, so where it loads, such as in a thread that does not limit tools and has no endpoint, it still starts the servers it knows.

The token for the botd tools is on no command line and not in pi's environment. pi's `bash` tool can read its own environment, so botd replaces the token and every value the profile sets in `env` wherever it records text, arguments, results or pi's error output.

botd starts pi with `--no-approve` when it has not trusted the project, so project prompts, skills and extensions stay unloaded. For a trusted project it leaves the decision to pi and never passes `--approve`. Context files such as `AGENTS.md` and `CLAUDE.md` still load. A pi extension that asks the user a question gets a cancelled answer, because botd has no surface for it yet.

botd treats pi as signed in when `get_available_models` lists at least one model. The probe runs `pi --version`, then a throwaway RPC process with no session, extensions, MCP or tools. Steering carries text only. The profile's `PI_CODING_AGENT` is removed from pi's environment.

pi can sign in to some vendors' consumer plans. A plan's terms decide whether a third-party agent may use it, and Anthropic's do not allow it for a Claude plan, so give a pi profile API keys, or sign-ins whose terms allow it. botd cannot see which pi uses.

pi asks before nothing: its tools run with the permissions of its process. So a pi profile offers only `full_access`, and botd says so. For approvals, use the botd harness, which works the same way with botd asking first.

## Accounts and terms

- **Plan logins stay in their harness.** A Claude, ChatGPT or Mistral plan is signed in to through the vendor's own CLI, by the one person who runs the server. botd drives that harness unmodified and never touches the plan's tokens. The botd harness never uses a plan login.
- **API keys are yours to use directly.** The botd harness sends a provider's key only to that provider's `base_url`, read from its `key_file`. It never appears on a command line or in `botd log`.
- **Shared bots run on keys.** A daemon with more than one member runs its bots on API keys or cloud accounts its owners hold, through any harness.
- **Nothing else leaves the machine.** The botd harness sends requests only to the configured `base_url`, to the pages a thread you gave `web` fetches, and, for `search`, through your search script. The key goes only to `base_url`, and botd's own tool endpoint, which is on this machine, is reached without any proxy so its token never passes through one. It reports nothing to anyone.

## Usage

Every API turn records its input and output tokens, as the model's reply reports them, summed over the turn's model calls. Cached input tokens are counted where the server reports them. botd does not guess prices.
