---
title: Work with bots
description: "How a day with botd goes: a terminal tab per bot, thoughts captured from anywhere, your own tools for diffs and notes, and bots that work on."
---

botd is built for one way of working. You keep a few bots running, talk to them when you have something to say, and they do the work in the background and come back when they need you. Nothing about that asks you to change terminals, editors or Git tools. This page shows how it fits together, in Rex or any other terminal.

> **Partly built.** Bots, tasks, captures, decisions, the `[tools]` settings, Rex tab names, status, resume and tool splits work today. The task archive comes in milestone 5. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## The shape of a day

```mermaid
flowchart TB
  thought(["a thought, from anywhere"]) -- "bot capture" --> bot["a bot, in its own tab"]
  you(["you, in the bot's tab"]) -- "talk" --> bot
  bot -- "files it as a task" --> task["task"]
  task -- "starts" --> threads["worker threads"]
  threads -- "a question or an approval" --> decision{"decision"}
  decision -- "you answer" --> threads
  threads -- "changes to look at" --> review["your diff, Git and Markdown tools"]
  review --> done(["the task's outcome, archived and searchable"])
```

1. **You say what you want.** Type it in a bot's tab, or send it with [`bot capture`](./commands.md#bot-capture) from any shell, launcher or key. The bot decides whether it is a new task, a subtask, or a note on work under way.
2. **The bot runs the work.** It splits the task, starts threads, and keeps going when every front end is closed. Watch any thread, or don't.
3. **It comes back only when it needs you.** A question or an approval lands in the decision queue, and botd tells the front end you are using, or your system's notifications when none is open.
4. **You review with your own tools.** Diffs in ydiff or delta, history in lazygit, notes in leaf. botd draws none of these itself.
5. **The work stays findable.** A finished task keeps its brief, journal and links to the files it touched, and bots can search it later.

Three rules make this work. The daemon owns the work and front ends only show it, so closing a tab, a laptop lid or an SSH session never stops a bot. What a tab shows is fixed by the command that opened it: `bot attach chief` shows chief until you close it. And a project is any folder, a repository, a folder of notes or a trip plan; Git features appear only where Git does.

## A tab per bot

Open a terminal tab for each bot you work with, and attach it:

```sh
bot attach chief
bot attach writer
bot attach --thread 4f2a   # a task's thread you want to watch
```

Inside each tab, the bot's conversation fills the middle, its tasks and threads sit on the right, and the composer is below. Press `^x p` for the picker, which floats over the middle and switches the tab to another bot, task, thread or session. The [keys](./configuration.md#default-keys) are in Configuration.

```mermaid
block-beta
  columns 3
  block:main:2
    columns 2
    convo["chief's conversation"] tasks["its tasks and threads"]
    composer["the composer"]:2
  end
  split["split: ydiff, lazygit or leaf, in the thread's directory"]
```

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

## In Rex or any terminal

[Rex](https://www.superlogical.com/rex) is the terminal botd treats as its first-class host, because it lets `bot` drive tabs and splits. Every other terminal that speaks the standard sequences works too: Ghostty, kitty, WezTerm, iTerm2, Alacritty, the macOS Terminal, a Linux console, or SSH from your phone.

| In Rex | In any other terminal |
| --- | --- |
| Each tab takes its bot's name, or its thread's title, and comes back after a restart. Ctrl-t in the picker opens a bot or session in a new tab. | You open tabs or tmux windows yourself and run `bot attach` in each. |
| Tools open in a split beside the conversation. | `bot` hands the screen to the tool and takes it back when the tool exits, as `git commit` does with your editor. |
| Each tab's status shows whether its bot is working, idle or waiting on you, with one line per decision. | The picker and the options bar show it inside `bot`, with system notifications. |
| Links open on the device you view from, even over SSH. | Links open with the system's opener on the machine `bot` runs on. |
| A key in Rex sends a capture. | Bind `bot capture` in your shell, launcher or window manager. |

With tmux, a window per bot keeps the names and survives a closed terminal:

```sh
tmux new-session -d -s bots -n chief 'bot attach chief'
tmux new-window -t bots -n writer 'bot attach writer'
tmux attach -t bots
```

## Questions and thoughts from anywhere

Two commands never open the full screen, so they fit a shell prompt, a launcher such as fuzzel, rofi or Raycast, or a key in your window manager:

```sh
bot ask "how do I undo a rebase?"              # answers and exits, no bot involved
bot capture "draft the release notes for 0.2"  # hands a bot a thought and exits
```

[Commands](./commands.md) lists both, and every other command.

### A capture key in Rex

A Rex action puts `bot capture` behind one key. Add it to Rex's [`init.lua`](https://www.superlogical.com/rex/docs/customize/config), then run `rex config reload`:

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
    local r, err = rex.exec({ "bot", "capture", "-" }, { stdin = thought, timeout = 30 })
    if r == nil then error(err, 0) end
    if not r.ok then error(r.stderr, 0) end
  end,
}

rex.bind("alt+cmd+c", "bot_capture")
```

The key opens a text field in Rex's command palette. Press return, and the thought goes to your default bot. To send it to another bot, add `"--bot", "writer"` before `"-"`. If Rex cannot find `bot`, write its full path, which `command -v bot` prints.

## Your own tools

botd lives beside the tools you already use. It draws no diff viewer, Git client or Markdown reader. `bot` opens the one you name, in the directory of the thread on screen, its worktree when it has one:

```toml
# ~/.config/botd/config.toml
[tools]
diff     = "ydiff -s"
git      = "lazygit"
markdown = "leaf --watch {file}"
files    = "yazi"
browser  = "carbonyl {url}"
```

`^x d`, `^x g`, `^x m`, `^x f` and `^x b` open them. `{file}` is a file you pick from the ones the thread changed, or any path you type, and `{base}` the commit the thread started from. `{url}` is a link you pick from the thread, newest first, or any address you type; the browser opens even when the thread's folder is on another machine. An unset tool hides the action that uses it. Our suggestions, all free and terminal-only:

| Job | Tools |
| --- | --- |
| Diffs | [ydiff](https://github.com/ymattw/ydiff) (side by side, our default), [delta](https://github.com/dandavison/delta) (a pager for `git diff`), [difftastic](https://github.com/Wilfred/difftastic) (compares syntax, not lines) |
| Git | [lazygit](https://github.com/jesseduffield/lazygit), [gitui](https://github.com/gitui-org/gitui), [tig](https://jonas.github.io/tig/) |
| Markdown | [leaf](https://github.com/RivoLink/leaf) (reloads on save, our default), [glow](https://github.com/charmbracelet/glow) |
| The web | [Carbonyl](https://github.com/fathyb/carbonyl) (Chromium in the terminal), [Browsh](https://www.brow.sh), [w3m](https://github.com/tats/w3m) |
| Files and editing | [yazi](https://github.com/sxyazi/yazi), [Helix](https://helix-editor.com), [Neovim](https://neovim.io). `bot` opens `$EDITOR` to edit a message or a file. |

Bots can browse too: [agent-browser](https://github.com/vercel-labs/agent-browser) is a command line a bot drives one command at a time. To suggest a tool, open a pull request that adds it here and says why; it belongs when it runs in any terminal, does one job well, and needs no account.

## Next

- [Commands](./commands.md): every command `bot` has.
- [Architecture](./concepts.md): bots, tasks, threads and sessions, and how they relate.
- [Across machines](https://github.com/odonckers/botd/blob/main/plans/machines.md): the plan for a bot on a home server and front ends on every machine you own.
