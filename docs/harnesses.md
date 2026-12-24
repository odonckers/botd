---
title: Harnesses and providers
description: Compare direct model connections, ACP agents and personal command line tools. See how each profile signs in and when it asks for approval.
---

A **harness** runs the conversation and tools. A **profile** names one configuration of a harness. In `desk/default`, `desk` is the profile and `default` selects its default model.

## The harnesses

With [current source](./install.md#build-from-source), `botd status` lists profiles registered on the local daemon. A profile can still need a working account or model.

| Choose | When you have | What controls tool use |
| --- | --- | --- |
| [botd](#the-botd-harness) | A local model server or a provider key | botd permission settings |
| [ACP](#acp-agents) | An agent that speaks the Agent Client Protocol | Modes the agent offers and botd recognizes |
| [pi](#pi) | A personal pi setup | Full access only |
| [Claude Code](#claude) | A personal Claude Code setup | Supported Claude Code modes |

<a id="why-botd-keeps-its-own-loop"></a>

## The botd harness

botd sends the conversation to the selected provider and runs tool calls itself. This gives botd direct control over approvals. With an outside agent, botd can show only the actions the agent reports.

### Providers

| Service | Provider settings |
| --- | --- |
| Local OpenAI-compatible server | `api = "openai"` and the server’s API base URL. Omit the key for a server that needs none. |
| Mistral or OpenAI | Name the provider `mistral` or `openai` for the built-in address and format. Supply `key_file` and `model`. |
| Another chat completions service | Set `api = "openai"` and the service’s HTTPS base URL. Use its exact model ID. |

For Mistral, use these tables in place of the local provider and profile in [setup](./setup.md#connect-a-model). Use a private file owned by the daemon user with permissions set to `600`. Store only the key in it. Check the destination before sending work. A hosted provider receives prompts and tool results.

```toml
[providers.mistral]
key_file = "~/.config/botd/keys/mistral"
model = "mistral-small-latest"

[profiles.desk]
harness = "botd"
provider = "mistral"
```

See [provider settings](./configuration.md#providersprovider) for field names and defaults.

<a id="what-a-botd-profile-declares"></a>

### Tools

The profile can offer file reads, edits, shell commands and web access. A shell command can reach files outside the project with the daemon user’s permissions.

### Approvals

| Mode | Actions that ask first |
| --- | --- |
| `approval_required` | Edits, shell commands and web fetches |
| `auto_accept_edits` | Shell commands |
| `full_access` | None of these actions |

Bot actions such as handing work to another bot have [separate access rules](./configuration.md#access).

<a id="where-the-conversation-lives"></a>
<a id="the-system-prompt"></a>

### The botd skill

botd supplies instructions about the bot’s role and permitted actions when a session starts. The instructions stay out of your project files. The [configuration reference](./configuration.md) covers local data and project settings.

## ACP agents

An [Agent Client Protocol](https://agentclientprotocol.com) profile names the executable and arguments that start the agent. Here is a profile for Goose installed and signed in as the daemon user.

```toml
[profiles.goose]
harness = "acp"
binary = "goose"
args = ["acp"]
```

Adding this profile leaves `desk/default` selected. To use Goose for new threads, change `default_model` in the existing `[threads]` table to `"goose/default"`. Restart botd and look for `goose` in `botd status`. If it’s missing, check the executable and sign-in under the daemon account.

To try Goose for just one session, keep your default and run this from a scratch folder after restarting botd.

```sh
session=$(botd new --project . --model goose/default "Reply with just the word ready.")
botd sessions --inspect "$session"
botui attach --session "$session"
```

Check for `goose` under `recorded.profile` and read the reply in [botui](./clients.md#botui). With `default`, Goose chooses the model. Check Goose’s logs for that turn to confirm which model answered. Session inspection shows the requested selection only.

Task workers need an agent that accepts an HTTP MCP server.

<a id="mistral"></a>

## Mistral Vibe, through ACP

The `mistral` profile defaults to `vibe-acp`. It uses Vibe’s own sign-in. For a direct model connection without Vibe, use the [Mistral provider](#providers).

## Fallbacks

<a id="accounts-and-terms"></a>
<a id="one-person-per-plan"></a>
<a id="plan-limits-assume-ordinary-use"></a>
<a id="use-an-api-key-for-heavy-or-shared-bots"></a>

Keep personal plan logins for your own use. For shared work, choose an account and credentials that permit it.

## pi

The [pi](https://github.com/badlogic/pi-mono) profile runs pi with its own credentials. It can run commands without asking. Choose another harness if you need approval prompts.

## Claude

<a id="what-botd-does-with-your-sign-in"></a>
<a id="claude-code-versions"></a>
<a id="projects-you-have-not-trusted"></a>
<a id="the-botd-tools"></a>

The `claude` profile uses [Claude Code](https://code.claude.com). Sign in through its CLI as the daemon user. If the profile fails to start, check the version reported at startup. Review project hooks and servers before [trusting a project](./commands.md#botd-project).

### Two sign-ins, picked by folder

Give each [profile](./configuration.md#profilesprofile) a separate `home`. Sign in with `CLAUDE_CONFIG_DIR` set to that directory. Use [folder settings](./configuration.md#settings-by-folder-folders) to select the matching profile for new sessions.

## Codex

The daemon skips native `codex` profiles even when configuration validation succeeds.

## Usage

For direct API calls, token counts depend on what the provider reports. Check the provider account for charges.

[Connect a model and check the first reply](./setup.md#connect-a-model).
