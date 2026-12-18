---
title: A tab per bot in Rex
description: "The setup botd is designed around: one Rex tab for each bot, diffs and notes in a split beside it, a key to capture a thought, and tabs that survive a restart."
---

[Rex](https://www.superlogical.com/rex) is the terminal botd treats as its first-class host. botd leaves tabs and splits to the terminal, and Rex lets `bot` drive them: name a tab, open a split, and bring the tab back after a restart. The result feels like a small office where each bot has its own desk.

> **Planned for milestone 4.** Tab names, resume commands, tool splits and the capture key are not built yet. Today, run `bot` or `bot attach <bot>` in a Rex tab and it works as it does [in any terminal](./terminal.md). [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## The layout

Your Rex tabs read chief, writer, and any thread you chose to watch. Inside chief's tab:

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

- **One tab per bot.** Each tab runs `bot attach <bot>` and shows that bot only: its conversation in the middle, its tasks and threads on the right.
- **A tab for a thread you want to watch.** From the picker, open any thread in a new tab. It shows that thread until you close it.
- **Your tools in a split.** Diffs, Git and Markdown open in a split on the right of the tab, so the conversation stays in view while you read.

## Set it up

Open a tab for each bot you work with, and attach it:

```sh
bot attach chief
bot attach writer
```

Under Rex, each tab takes the bot's name and registers `bot attach <bot>` as its resume command. Quit Rex or restart the machine, and the tabs come back showing the same bots. The daemon kept working the whole time, so each tab picks up where the bot is now.

Tell botd which tools to open. These are the [suggested tools](../tools.md); use your own if you have them:

```toml
# ~/.config/botd/config.toml
[tools]
diff     = "ydiff -s"
git      = "lazygit"
markdown = "leaf --watch {file}"
```

## A working session

```mermaid
sequenceDiagram
  actor You
  participant Tab as chief's tab
  participant Bot as chief
  participant Thread as worker thread
  participant Split as split on the right
  You->>Tab: "fix the flaky login test"
  Tab->>Bot: your message
  Bot->>Thread: new task, new thread
  Thread-->>Tab: working, shown in the tab's status
  Thread-->>Tab: approval needed: run the full test suite?
  You->>Tab: yes
  Thread-->>Tab: done, with a diff
  You->>Split: open the diff
  Split-->>You: ydiff -s, in the thread's worktree
  You->>Tab: "looks good, open the pull request"
```

1. **Talk in the bot's tab.** Say what you want in plain words. The bot files it as a task and starts threads.
2. **Watch the tab's status.** Rex shows each tab's state from botd: idle, working, done, blocked on a question or an approval, or error. You can work in another tab and see at a glance which bot needs you.
3. **Answer where you are.** A decision goes to the front end you are using now, so a question from writer shows up even while you are in chief's tab.
4. **Review in the split.** Pick a thread's changes and the diff opens beside the conversation, in that thread's worktree, with `{base}` set to the commit the thread started from. Close the split when you are done.

## Capture a thought from anywhere

A thought that comes up while you work goes to a bot without leaving your tab:

```sh
bot capture "the export button does nothing on Safari"
```

It goes to chief unless you name another bot, and returns as soon as the daemon has it. The bot files it on a task it belongs to, as a subtask, or as a new task, and records where it went. Milestone 4 ships a Rex action for `init.lua` that puts the same thing behind one key: a text prompt, then `bot capture`.

## How it differs in other terminals

Everything above works in any terminal, with plain fallbacks where Rex does the work:

| In Rex | In any other terminal |
| --- | --- |
| Tabs take the bot's name and come back after a restart. | You open the tabs or tmux windows yourself and run `bot attach` in each. |
| Tools open in a split beside the conversation. | `bot` hands the screen to the tool and takes it back when the tool exits. |
| Each tab's status shows whether its bot is working or waiting on you. | The picker and the options bar show it inside `bot`. |
| Links open on the device you are viewing from, even over SSH. | Links open with the system's opener on the machine `bot` runs on. |
| A key in Rex sends a capture. | Bind `bot capture` in your shell, launcher or window manager. |

[In any terminal](./terminal.md) walks through that setup.
