---
title: Working in any terminal
description: "botd without Rex: one window with a picker to switch bots, tools that take the screen and give it back, and tmux or your own tabs for more."
---

botd works in every terminal that speaks the standard sequences: Ghostty, kitty, WezTerm, iTerm2, Alacritty, the macOS Terminal, a Linux console, or an SSH session from your phone. Rex adds a few comforts, and nothing depends on it.

> **What works today.** `bot` opens the TUI on your sessions, and `^x p` opens the picker to switch or start one. `bot attach --session <id>` opens one session in the TUI, wherever you run it. `bot attach <bot>` opens a bot's standing thread, and bare `bot` opens the default bot's. `[tools]` arrives in milestone 4. See the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md).

## One window

The simplest setup is a single terminal window running `bot`:

```sh
bot
```

You see one bot or session at a time: the conversation in the middle, its tasks on the right, the composer below. To switch, press `^x p` and the picker floats over the middle with your bots, tasks, threads and sessions. Pick one and the same window shows it. [Keys](../keys.md) has the rest.

```mermaid
flowchart LR
  win["bot, in one window"] -- "^x p" --> picker{"picker"}
  picker --> chief["chief"]
  picker --> writer["writer"]
  picker --> thread["a thread of a task"]
  picker --> session["a plain session"]
```

## Tools take the screen and give it back

Without Rex there are no splits for `bot` to open, so it does what `git commit` does with your editor: it hands the whole terminal to the tool, waits, and comes back exactly where you were when the tool exits.

```mermaid
sequenceDiagram
  actor You
  participant Bot as bot
  participant Tool as lazygit
  You->>Bot: open Git for this thread
  Bot->>Tool: run lazygit in the thread's worktree
  Note over Bot,Tool: lazygit has the whole screen
  You->>Tool: stage, commit, quit
  Tool-->>Bot: exits
  Bot-->>You: back on the same thread, redrawn
```

The tools are the same ones you would set for Rex, in `[tools]`. See [Tools that work well with botd](../tools.md).

## More than one bot at a time

When you want a bot per tab, use your terminal's own tabs or a multiplexer, and attach each one:

```sh
bot attach chief          # in one tab
bot attach writer         # in another
bot attach --thread 4f2a  # a thread you want to watch
```

Each tab shows what its command named, and never switches on its own. With tmux, a window per bot keeps the names and survives a closed terminal:

```sh
tmux new-session -d -s bots -n chief 'bot attach chief'
tmux new-window -t bots -n writer 'bot attach writer'
tmux attach -t bots
```

A tmux split works for tools too: run `lazygit` or `leaf --watch notes.md` in a pane beside `bot`.

## Quick questions and captures

Two commands never open the full screen, so they fit anywhere: a shell prompt, a launcher such as fuzzel, rofi or Raycast, or a key in your window manager.

```sh
bot ask "how do I undo a rebase?"            # answers and exits
bot capture "draft the release notes for 0.2" # hands a bot a thought and exits
```

`bot ask` is a plain session with no bot. [Quick questions](../ask.md) covers it. `bot capture` goes to a bot, which files it as a note on a task, a subtask or a task of its own.

## What Rex adds

| You get in Rex | Here instead |
| --- | --- |
| Tabs named after their bot, back after a restart | Your terminal's tabs or tmux windows, which you open |
| Tools in a split beside the conversation | Tools that take the screen and give it back, or a tmux split |
| A status per tab: working, done, waiting on you | The picker and options bar inside `bot`, and system notifications |
| Links that open on the device you view from | The system opener on the machine `bot` runs on |

[A tab per bot in Rex](./rex.md) shows that setup in full.
