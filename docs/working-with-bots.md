---
title: Work with bots
description: "How a day with botd goes: a terminal tab per bot, thoughts captured from anywhere, your own tools for diffs and notes, and bots that work on."
---

botd is built for one way of working. You keep a few bots running, talk to them when you have something to say, and they do the work in the background and come back when they need you. Nothing about that asks you to change terminals, editors or Git tools. This page shows how it fits together, in any terminal.

> **Partly built.** Bots, tasks, captures and decisions work today. The task archive comes in milestone 5. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## The shape of a day

```mermaid
flowchart TB
  thought(["a thought, from anywhere"]) -- "botd capture" --> bot["a bot, in its own tab"]
  you(["you, in the bot's tab"]) -- "talk" --> bot
  bot -- "files it as a task" --> task["task"]
  task -- "starts" --> threads["worker threads"]
  threads -- "a question or an approval" --> decision{"decision"}
  decision -- "you answer" --> threads
  threads -- "changes to look at" --> review["your diff, Git and Markdown tools"]
  review --> done(["the task's outcome, archived and searchable"])
```

1. **You say what you want.** Type it in a bot's tab, or send it with [`botd capture`](./commands.md#botd-capture) from any shell, launcher or key. The bot chooses whether it is a new task, a subtask, or a note on work under way.
2. **The bot does the work.** It splits the task, starts threads, and keeps going when every front end is closed. Watch any thread, or don't.
3. **It comes back only when it needs you.** A question or an approval lands in the decision queue, and botd tells the front end you are using, or your system's notifications when none is open.
4. **You review with your own tools.** Diffs in ydiff or delta, history in lazygit, notes in leaf. botd draws none of these itself.
5. **The work stays findable.** A finished task keeps its brief, journal and links to the files it touched, and bots can search it later.

Three rules make this work. The daemon owns the work and front ends only show it, so closing a tab, a laptop lid or an SSH session never stops a bot. What a tab shows is fixed by the command that opened it: `botui attach chief` shows chief until you close it. And a project is any folder, a repository, a folder of notes or a trip plan; Git features appear only where Git does.

## A tab per bot

The terminal client is [botui](https://github.com/odonckers/botd-tui), a program of its own that attaches to the daemon with `botd-client`. Open a terminal tab for each bot you work with, and attach it:

```sh
botui attach chief
botui attach writer
botui attach --thread 4f2a   # a task's thread you want to watch
```

Inside each tab, the bot's conversation fills the middle, its tasks and threads sit on the right, and the composer is below. A picker floats over the middle and switches the tab to another bot, task, thread or session. botui's own documentation has its keys, its settings, and how it opens your diff, Git and Markdown tools beside the conversation, in [Rex](https://www.superlogical.com/rex) or any other terminal.

A working session in chief's tab:

```mermaid
sequenceDiagram
  actor You
  participant Tab as chief's tab
  participant Bot as chief
  participant Thread as worker thread
  participant Tool as your diff tool
  You->>Tab: "fix the flaky login test"
  Tab->>Bot: your message
  Bot->>Thread: new task, new thread
  Thread-->>Tab: approval needed: run the full test suite?
  You->>Tab: yes
  Thread-->>Tab: done, with a diff
  You->>Tool: open the diff
  Tool-->>You: ydiff -s, in the thread's worktree
  You->>Tab: "looks good, open the pull request"
```

A decision goes to the front end you are using now, so a question from writer reaches you even while you are in chief's tab.

With tmux, a window per bot keeps the names and survives a closed terminal:

```sh
tmux new-session -d -s bots -n chief 'botui attach chief'
tmux new-window -t bots -n writer 'botui attach writer'
tmux attach -t bots
```

## Questions and thoughts from anywhere

Two commands never open the full screen, so they fit a shell prompt, a launcher such as fuzzel, rofi or Raycast, or a key in your window manager:

```sh
botd ask "how do I undo a rebase?"              # answers and exits, no bot involved
botd capture "draft the release notes for 0.2"  # hands a bot a thought and exits
```

[Commands](./commands.md) lists both, and every other command.

### A capture key in Rex

A Rex action puts `botd capture` behind one key. Add it to Rex's [`init.lua`](https://www.superlogical.com/rex/docs/customize/config), then run `rex config reload`:

```lua
rex.action{
  name     = "bot_capture",
  title    = "botd: Capture a Thought…",
  keywords = { "bot", "botd", "capture" },
  run      = function(ctx, args)
    local thought = rex.ui.input{
      title       = "Capture a thought",
      placeholder = "In your own words",
      confirm     = "Send to the bot",
    }
    if thought == nil or thought:match("^%s*$") then return end
    -- The thought goes in on standard input, so no word of it is read as an option.
    local r, err = rex.exec({ "botd", "capture", "-" }, { stdin = thought, timeout = 30 })
    if r == nil then error(err, 0) end
    if not r.ok then error(r.stderr, 0) end
  end,
}

rex.bind("alt+cmd+c", "bot_capture")
```

The key opens a text field in Rex's command palette. Press return, and the thought goes to your default bot. To send it to another bot, add `"--bot", "writer"` before `"-"`. If Rex cannot find `botd`, write its full path, which `command -v botd` prints.

## Your own tools

Set `[tools]` in `~/.config/botui/config.toml` to choose a diff viewer, Git client or Markdown reader. The commands run in the current thread’s folder. Leave a setting unset to disable that action. See the [botui settings](https://github.com/odonckers/botd-tui#configuration) for examples using ydiff, lazygit and leaf.

## Next

- [Commands](./commands.md): every command `botd` has.
- [Architecture](./concepts.md): bots, tasks, threads and sessions, and how they relate.
- [Across machines](https://github.com/odonckers/botd/blob/main/plans/machines.md): the plan for a bot on a home server and front ends on every machine you own.
