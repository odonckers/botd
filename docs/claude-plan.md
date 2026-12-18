---
title: Using your Claude plan
description: How botd uses a Claude Free, Pro, Max or Ultra plan within Anthropic's terms, when to use an API key instead, and what botd will never do with your sign-in.
---

botd runs Claude Code the way you would run it from a script: the unmodified `claude` command, signed in by you. Anthropic's terms allow that for your own use. This page says what that means for how you set botd up.

The rules come from Anthropic's [legal and compliance page](https://code.claude.com/docs/en/legal-and-compliance) and [Consumer Terms](https://www.anthropic.com/legal/consumer-terms). If this page and those disagree, those win. Tell us in an issue, and we fix this page.

## What botd does with your sign-in

You sign in with `claude` itself, in a terminal, before botd starts a session. botd then starts `claude -p` with your own config directory, so the CLI uses your sign-in as it would anywhere else.

botd never:

- offers a sign-in screen of its own;
- asks for, reads, copies, stores, logs or forwards your session or OAuth token;
- replaces Claude Code's system prompt or changes how it identifies itself;
- passes `--bare`, which skips the plan sign-in.

For the same reason, botd refuses a config that passes `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_OAUTH_REFRESH_TOKEN` or `CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR` in `env`, `env_files` or `inherit_env`. A plan signs in through `claude`, and an API key goes in `env_files`.

## One person per plan

A plan login serves only the person who signed in. Your own devices can attach to your botd: your laptop, your phone, Raycast, a second terminal. Other people cannot use botd on your plan, even on your machine.

When someone else wants to use your server, they attach to an instance set up with their own API key, or they run their own botd. A server shared by a team runs on an API key or a cloud account the team holds, never on one person's plan.

## Plan limits assume ordinary use

Anthropic's plan limits "assume ordinary, individual usage of Claude Code and the Agent SDK". botd can run many sessions and bots at once, which can go past that without you noticing. Keep the number of sessions you run at once modest, and run heavy or always-on work on an API key.

When Anthropic refuses a turn for billing, puts the account on hold, or a limit is reached, the turn fails with that reason first, in plain words. Claude Code reports when a usage limit resets only with `CLAUDE_CODE_RETRY_WATCHDOG` set; set it in the instance's `env` to see the time.

## Use an API key for heavy or shared bots

A second Claude instance with an API key keeps that work off your plan. Create a key in the [Claude Console](https://platform.claude.com), save it in a file only you can read, and name the file in `env_files`:

```toml
[providers.claude-api]
driver = "claude"
display_name = "Claude (API key)"
home = "~/.config/claude-api"
env_files = { ANTHROPIC_API_KEY = "~/.config/botd/secrets/anthropic" }
```

`home` gives the instance its own Claude Code config directory, so it does not pick up your plan sign-in. Choose the instance in the model picker. [Configuration](./configuration.md#providersinstance) lists every key.

## Projects you have not trusted

Without `--bare`, `claude -p` runs a project's hooks and starts the MCP servers in its `.mcp.json`, with no trust prompt. botd runs Claude Code in a project you have not trusted without that project's own Claude Code settings, and every project starts untrusted. Read the project's settings, then run `bot project trust` in its folder. [Trust a project](./install.md#trust-a-project) lists what is skipped until you do.

## The botd tools

A bot's standing thread and its worker threads get an MCP server named `botd`, which holds the tools they call to start workers, message threads and report tasks. botd passes it with `--mcp-config`, and the config names an environment variable, `BOTD_TOOL_TOKEN`, in its `Authorization` header, so the thread's token is in the Claude Code process's environment and never on its command line. Its tools run without asking, because they act only as the thread. [Agent tool endpoint](./protocol/agent-tools.md) lists them. A plain session gets no `botd` server.

## Claude Code versions

botd supports the Claude Code versions it was checked against and refuses newer minor versions until they are checked. Claude Code plans to make `--bare` the default for `-p`, and bare mode does not use your plan. botd raises its version limit only after it confirms that `-p` still uses your sign-in.
