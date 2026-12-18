---
title: Skills
description: Give a bot know-how it loads only when a job calls for it, as Agent Skills folders that you attach to the bot by name in its bot file.
---

> **Planned for milestone 12.** This page describes skills as they will work. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today.

A skill is know-how a bot loads when a job calls for it: how to write a release note, how to file an expense, how your team reviews a pull request. A bot's soul says who it is and its instructions say what its job is. Its skills say how to do the parts of the job that need more than a line.

botd does not invent a format for skills. A skill is an [Agent Skills](https://agentskills.io) folder, the open format Claude Code and Codex both read: a `SKILL.md` file with a name and a description in its front matter, and any scripts, references and templates it needs beside it. A skill you wrote for Claude Code works in botd as it is, and a skill from botd works in Claude Code.

| Part | Says | Where it lives | Read |
| --- | --- | --- | --- |
| Soul | Who the bot is. | `bots/<name>.soul.md` | Every turn. |
| Instructions | What the bot does. | `instructions` in `bots/<name>.toml` | Every turn. |
| Skills | How to do one kind of job. | `skills/<skill>/SKILL.md` | The name and description every turn. The rest only when the agent opens it. |
| Memory | What the bot has learned. | The [memory server](../docs/botmemd.md) | Primed each turn. |

## The skills folder

Skills live in `$XDG_CONFIG_HOME/botd/skills/`, one folder each. The folder name is the skill's name: lowercase letters, digits and `-`, and it must match `name` in the front matter.

```text
~/.config/botd/skills/
  release-notes/
    SKILL.md
    template.md
  expenses/
    SKILL.md
    scripts/
      receipts.sh
```

```markdown
---
name: release-notes
description: Write release notes from merged pull requests. Use when a task asks for release notes or a changelog entry.
---

Read the merged pull requests since the last tag. Group them by kind...
```

A skill sits in the folder and does nothing until a bot file or a profile names it. `bot skills` lists every skill, where it came from, and which bots and profiles use it. `bot skills show <skill>` prints its `SKILL.md`.

## Attaching skills to a bot

The `skills` key in a bot file names the skills the bot has. A bot has only the skills its file names, plus the built-in botd skill every bot and session starts with.

```toml
# ~/.config/botd/bots/writer.toml
description = "Drafts posts and docs."
instructions = "You write. Ask the researcher for facts."
skills = ["release-notes", "house-style"]
```

| Key      | Type             | Default | Meaning |
| -------- | ---------------- | ------- | ------- |
| `skills` | array of strings | `[]`    | Skills from `$XDG_CONFIG_HOME/botd/skills/` the bot has, by folder name. A name with no folder is an error that names it, and the bot does not start until it is fixed. |

Profiles take the same key, so a worker thread has the skills of the profile it was started from. When a bot starts a worker thread it can add skills from its own list, never one it does not have. Plain sessions and `bot ask` take theirs from `[threads] skills` and `[ask] skills`, both empty by default.

Changes apply from the bot's next turn.

## How an agent gets its skills

botd hands each thread its skills the way its provider supports, the same way it hands over the botd skill: it builds a folder for the thread under `$XDG_STATE_HOME/botd/skills/<thread>/` with links to the skills the thread has, and points the provider at it. It never writes a skill into your project or into the provider's own skill folders, so a skill on one bot never leaks to another, or to Claude Code or Codex used on their own.

The agent sees each skill's name and description on every turn and reads the rest only when it decides the skill fits, so a bot with twenty skills pays for twenty descriptions, not twenty files. A provider that cannot load skills does not start the thread, and says why. botd never pastes a skill into the prompt to fake it.

## Skills, scripts and routines

All three save work, in different ways.

- **A skill** is know-how for a model. It costs tokens when the agent opens it, and it makes the agent better at a job.
- **A [script](https://github.com/odonckers/botd/blob/main/ROADMAP.md#routines-webhooks-and-scripts)** is a capability that runs with no model and costs no tokens. Every bot can call approved scripts as tools.
- **A routine** decides when work runs: on a schedule, a webhook or an event.

A skill can carry scripts of its own in its folder, which the agent runs from its shell, under the thread's `shell` tool limit and its permission mode. They run as you, so botd treats a skill's scripts like any script: a skill whose folder holds an executable file is shown in full and waits for your yes before a bot can have it, and botd records the hash of every file it approved. A skill changed after approval waits again.

## Bots that write skills

A bot that keeps explaining the same procedure to its workers can write it down. With `propose_skill` it proposes a new skill, or a change to one it has, and the whole folder waits in your decision queue. `skills` in the bot's [`[access]`](../docs/configuration.md#access) table sets what happens next.

| `[access] skills` | What happens when the bot writes a skill |
| --- | --- |
| `"ask"` (default) | The folder waits for your yes, and is written only then. |
| `"tell"` | A skill with no executable files is written at once, and you get the diff. One with scripts still waits for your yes. |
| `"locked"` | The bot cannot write skills. |

A bot can attach a skill to itself or to another bot only as its `configure` list allows. Every skill written, changed or attached is in the activity log with its diff.

## Skills from a marketplace

Skills can come from a [marketplace](./marketplace.md), alone or as part of a bot or a team. An installed skill is an ordinary folder in `skills/`, marked with where it came from, and you can read and edit it like your own.
