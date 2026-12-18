---
title: Trust a project
description: "Let botd run a project's own Claude Code settings, hooks, MCP servers and instructions, after you have read them, and take that trust back."
---

A session runs Claude Code with only your own Claude Code settings until you trust the project, so a cloned repository cannot run code as you before you have read it. Until then botd passes `--setting-sources user`, and Claude Code skips everything the project supplies:

- `.claude/settings.json` and `.claude/settings.local.json`, with their hooks, `env` and helpers;
- the MCP servers in `.mcp.json`;
- `CLAUDE.md`, `CLAUDE.local.md` and `.claude/rules`;
- the project's skills, commands and subagents.

Your own settings in `~/.claude` still load. Every project starts untrusted, including projects you used before this release, so trust the ones you rely on.

After you read the project's settings, trust it from its folder:

```sh
bot project trust
```

`bot project trust PATH` trusts the project at `PATH` instead. The project must already exist on the server, so start a session in it first. A change applies from each session's next turn: a session that loaded the project's settings does not take another turn once you take trust back. To take trust back, run `bot project untrust`.

> **Not built yet.** botd does not ask you in the decision queue when an untrusted project has its own settings.
