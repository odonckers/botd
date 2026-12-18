---
title: Providers
description: Where a bot's thinking comes from. botd drives a vendor's agent CLI, or runs the agent loop itself against a model API with your key. Mistral comes both ways.
---

> **Partly built.** Claude Code and ACP agents, Mistral Vibe among them, work today. The `codex` driver comes in milestone 8, and the `api` and `pi` drivers, and so `mistral-api`, in milestone 13. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

A provider is where a thread's model comes from. A provider instance is one account on one provider, configured as a `[providers.<instance>]` table in `config.toml`. A bot or a profile names a model as `instance/model`, so the same bot can run on Claude Code at work and on Mistral at home.

botd reaches a model in one of two ways.

- **It drives an agent CLI.** The vendor's own agent, such as Claude Code, runs the loop and the tools. botd starts it, talks to it over its protocol, and passes its questions to you. This is how you use a plan you signed in to, and how you get each vendor's own tools and tuning.
- **It runs the agent itself.** botd sends the conversation to a model API with your API key, runs the tools the model asks for, and sends back the results. No vendor CLI is installed. This works with any model that can call tools, including models on your own machine.

Both ways sit behind the same [provider interface](./architecture.md). The engine, the TUI and every front end see the same threads, turns, approvals and events, whichever way a thread runs.

```mermaid
flowchart LR
  engine[botd engine] --> iface{{provider interface}}
  iface --> cli[CLI drivers]
  iface --> acp[ACP driver]
  iface --> api[API driver]
  cli --> claude[claude]
  cli --> codex[codex app-server]
  cli --> pi[pi --mode rpc]
  acp --> vibe[vibe-acp]
  acp --> others[other ACP agents]
  api --> loop[botd agent loop]
  loop --> tools[botd tools: read, edit, shell, web]
  loop --> mistral[(Mistral API)]
  loop --> compat[(OpenAI-compatible APIs: Ollama, LM Studio, vLLM)]
```

## The drivers

`driver` in an instance's table says which kind it is.

| `driver` | Runs | Loop and tools | Signs in with | First providers |
| --- | --- | --- | --- | --- |
| `claude` | `claude`, stream-json | Claude Code's | The CLI's own sign-in, or an API key | Claude |
| `codex` | `codex app-server` | Codex's | The CLI's own sign-in, or an API key | OpenAI |
| `pi` | `pi --mode rpc` | pi's | pi's own sign-in, or an API key | Every model pi supports |
| `acp` | Any [Agent Client Protocol](https://agentclientprotocol.com) agent | The agent's | The agent's own sign-in, or an API key | Mistral Vibe |
| `api` | Nothing: botd calls the model API | botd's | An API key, or none for a local server | Mistral, then any OpenAI-compatible server |

Instances named `claude`, `codex`, `pi`, `mistral` and `mistral-api` need no `driver`: botd knows them. `claude` and `codex` exist without a table. The others exist once their table has at least one key. Any other name needs one, and an `acp` instance needs a `binary` too.

## Claude

The `claude` driver runs [Claude Code](https://code.claude.com), signed in with your Claude plan or an API key. An instance named `claude` exists with no configuration.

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

When someone else wants to use your server, they attach to an instance set up with their own API key, or they run their own botd. A server shared by a team runs on an API key or a cloud account the team holds, never on one person's plan.

### Plan limits assume ordinary use

Anthropic's plan limits "assume ordinary, individual usage of Claude Code and the Agent SDK". botd can run many sessions and bots at once, which can go past that without you noticing. Keep the number of sessions you run at once modest, and run heavy or always-on work on an API key.

When Anthropic refuses a turn for billing, puts the account on hold, or a limit is reached, the turn fails with that reason first, in plain words. Claude Code reports when a usage limit resets only with `CLAUDE_CODE_RETRY_WATCHDOG` set; set it in the instance's `env` to see the time.

### Use an API key for heavy or shared bots

A second Claude instance with an API key keeps that work off your plan. Create a key in the [Claude Console](https://platform.claude.com), save it in a file only you can read, and name the file in `env_files`:

```toml
[providers.claude-api]
driver = "claude"
display_name = "Claude (API key)"
home = "~/.config/claude-api"
env_files = { ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic" }
```

`home` gives the instance its own Claude Code config directory, so it does not pick up your plan sign-in. Choose the instance in the model picker. [Configuration](./configuration.md#providersinstance) lists every key.

### Projects you have not trusted

Without `--bare`, `claude -p` runs a project's hooks and starts the MCP servers in its `.mcp.json`, with no trust prompt. botd runs Claude Code in a project you have not trusted without that project's own Claude Code settings, and every project starts untrusted. Read the project's settings, then run `bot project trust` in its folder. [`bot project`](./commands.md#bot-project) lists what is skipped until you do.

### The botd tools

A bot's standing thread and its worker threads get an MCP server named `botd`, which holds the tools they call to start workers, message threads and report tasks. botd passes it with `--mcp-config`, and the config names an environment variable, `BOTD_TOOL_TOKEN`, in its `Authorization` header, so the thread's token is in the Claude Code process's environment and never on its command line. Its tools run without asking, because they act only as the thread. [Agent tool endpoint](./specs/agent-tools.md) lists them. A plain session gets no `botd` server.

### Claude Code versions

botd supports the Claude Code versions it was checked against and refuses newer minor versions until they are checked. Claude Code plans to make `--bare` the default for `-p`, and bare mode does not use your plan. botd raises its version limit only after it confirms that `-p` still uses your sign-in.

## Codex

> **Planned for milestone 8.** The `codex` driver, which runs `codex app-server`, is not built yet. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## Mistral

Mistral comes both ways. Configure either, or both.

### Mistral Vibe, through ACP

[Mistral Vibe](https://docs.mistral.ai/vibe/) is Mistral's coding agent. It ships `vibe-acp`, an ACP server that editors such as Zed, JetBrains IDEs and Xcode already use. botd drives it the same way.

```toml
[providers.mistral]
# driver = "acp" and binary = "vibe-acp" are the defaults for this name.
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

Vibe's approval options reach you unchanged, as with every provider. A Mistral plan you signed in to through Vibe serves only you, like a Claude or ChatGPT plan. A shared bot runs on an API key.

### The Mistral API, with botd's own loop

```toml
[providers.mistral-api]
# driver = "api", api = "mistral" and base_url = "https://api.mistral.ai/v1"
# are the defaults for this name.
env_files = { MISTRAL_API_KEY = "~/.config/botd/keys/mistral" }
```

botd lists the models from the API's own `/models` route and offers those that can call tools. `hidden_models` hides any of them. Nothing else is needed: no CLI, no sign-in.

## pi

[pi](https://github.com/badlogic/pi-mono) is a small, open coding agent with many providers and models. botd drives it through its RPC mode, as it drives Claude Code, for anyone who already uses pi or wants a model only pi reaches.

```toml
[providers.pi]
# driver = "pi" and binary = "pi" are the defaults for this name.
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
| Resume | sessions kept in a folder botd gives each instance with `--session-dir`, opened with `switch_session` |
| Fork | `fork` at the turn's entry |
| `tools` | `--tools`: `read` is `read`, `grep`, `find` and `ls`, `edit` is `edit` and `write`, `shell` is `bash`. pi has no web tool. |
| No network of its own | `PI_OFFLINE=1`, always |

pi can sign in to some vendors' consumer plans. A plan's terms decide whether a third-party agent may use it, and Anthropic's do not allow it for a Claude plan, so give a pi instance API keys, or sign-ins whose terms allow it. botd cannot see which pi uses.

pi asks before nothing: its tools run with the permissions of its process. So a pi instance offers only `full_access`, and botd says so. For approvals, use the `api` driver, which works the same way with botd asking first.

## ACP agents

The `acp` driver speaks the [Agent Client Protocol](https://agentclientprotocol.com), an open standard for talking to coding agents. Mistral Vibe is the first agent botd configures for you. Gemini CLI, Goose, OpenCode and other agents speak ACP too, and an instance for one is a few lines:

```toml
[providers.goose]
driver = "acp"
binary = "goose"
args = ["acp"]
```

botd learns what the agent can do when the server starts. It runs the agent once, reads its `initialize` reply, opens one session in an empty folder with no MCP server, and offers nothing the two do not show. So an agent that is not installed or not signed in then offers no permission modes until the server restarts.

An agent with no session modes gets `approval_required`, because ACP agents ask before they act and botd passes every request to you. An agent with modes botd cannot name gets no permission mode, because botd cannot tell what they allow. One that cannot load or resume a session cannot resume a thread in a new process, and botd says so on the thread. An agent whose tools botd cannot limit runs only where `tools` lists every kind. botd advertises no client capability, so the agent reads files and runs commands itself. botd's own tools reach the agent as an HTTP MCP server named `botd`, sent inside `session/new`, so the token is on no command line. A thread that needs them, such as a task's worker, does not start on an agent without HTTP MCP.

For agents botd knows, such as Mistral Vibe, a small table in the adapter maps botd's permission modes, tool kinds and telemetry setting to the agent's own. An agent botd does not know gets only what plain ACP gives.

## The API driver

With `driver = "api"`, botd is the agent. It keeps the conversation, sends it to the model, runs the tools the model calls, and loops until the model answers without a tool call or the turn is interrupted.

The loop is modeled on pi's: one small loop, a handful of tools, a short system prompt, and nothing hidden. It is written in Rust inside botd, not run as pi, because botd's store owns the conversation. That is what lets resume, fork and the activity log work the same on every model.

### Where the conversation lives

The conversation is part of the thread, in botd's own store. So every thread operation is real, not emulated:

- **Resume** reads the thread back. There is no native session to lose.
- **Steer** adds your message before the model's next step.
- **Rollback** and **fork** cut or copy the stored conversation at a turn.
- **Compact** asks the model for a summary and starts the next step from it.

### Tools

botd's own tools, one set for every model, one kind each. `tools` in a profile, bot file or `[ask]` decides which the model is offered at all. A tool it is not offered, it cannot call.

| Kind | Tools |
| --- | --- |
| `read` | `read`, `grep`, `find`, `ls` |
| `edit` | `edit`, `write` |
| `shell` | `bash` |
| `web` | `fetch`, and `search` where a search script is configured |

The agent tool endpoint's tools (`bot` commands, `message_bot`, memory and the rest) and the thread's skills are offered as they are to any provider.

Every command runs in the thread's folder, in a process group of its own, recorded in the process ledger like any provider process. Its environment is the instance's. botd runs no sandbox of its own at first, so `bash` needs approval in every mode but `full_access`, and the docs say so plainly.

`search` needs a search backend, and botd does not pick one for you. `[providers.<instance>] search` names a script that takes a query and prints results, in the same form as the [routine scripts](https://github.com/odonckers/botd/blob/main/ROADMAP.md#routines-webhooks-and-scripts). With no script, `web` gives only `fetch`, and the instance's capabilities say so.

### Approvals

The permission modes work as they do for every provider. botd asks you through the same decision queue.

| Mode | Asks before |
| --- | --- |
| `approval_required` | every edit and every command |
| `auto_accept_edits` | every command |
| `full_access` | nothing |

`auto` is not offered: it means the provider's own judgement of what to ask, and the API driver has none. botd does not invent one.

### The system prompt

botd writes the system prompt for API threads: the bot's soul and instructions, the botd skill, the names and descriptions of its skills, and, in a trusted project, the project's `AGENTS.md`. `bot log` shows the prompt each turn was sent.

### APIs

`api` names the wire format. `base_url` says where to send it.

| `api` | For | First |
| --- | --- | --- |
| `mistral` | Mistral's chat completions API | Yes |
| `openai` | Any OpenAI-compatible chat completions server: Ollama, LM Studio, vLLM, llama.cpp, OpenRouter | Yes |
| `gemini` | Google's Gemini API | Later |
| `anthropic` | Anthropic's Messages API | Later |

A local server needs no key:

```toml
[providers.local]
driver = "api"
api = "openai"
base_url = "http://127.0.0.1:11434/v1"   # Ollama
```

## Accounts and terms

- **Plan logins stay in their CLI.** A Claude, ChatGPT or Mistral plan is signed in to through the vendor's own CLI, by the one person who runs the server. botd drives that CLI unmodified and never touches the plan's tokens. The API driver never uses a plan login.
- **API keys are yours to use directly.** The API driver sends your key only to the instance's `base_url`, from a key file in `env_files` or a variable in `inherit_env`. It never appears on a command line or in `bot log`.
- **Shared bots run on keys.** A daemon with more than one member runs its bots on API keys or cloud accounts its owners hold, through any driver.
- **Nothing else leaves the machine.** The API driver sends requests only to the configured `base_url` and, for `search`, through your search script. It reports nothing to anyone.

## Usage

Every API turn records its input and output tokens, as the model's reply reports them, in the activity log, where `bot log` shows them. botd does not guess prices.
