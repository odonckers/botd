---
title: A day with botd
description: "How working with botd feels day to day: a tab per bot, your own tools beside it, thoughts captured from anywhere, and bots that keep going while you are away."
---

botd is built for one way of working: you keep a few bots running, you talk to them when you have something to say, and they do the work in the background and come back when they need you. Nothing about that asks you to change terminals, editors or Git tools. This section shows how it fits together, so you can picture your own day with it before you install anything.

> **Partly built.** Bots, tasks, captures and decisions work today. The Rex tabs and tool splits come in milestone 4, and the task archive in milestone 5. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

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

1. **You say what you want.** Type it in a bot's tab, or send it with `bot capture` from any shell or a key in your terminal. The bot decides whether it is a new task, a subtask, or a note on work already under way.
2. **The bot runs the work.** It splits the task, starts threads, and keeps going when every front end is closed. You can watch any thread, or not.
3. **It comes back only when it needs you.** A question or an approval lands in the decision queue, and botd tells the front end you are using now, or your system's notifications when none is open.
4. **You review with your own tools.** Diffs open in ydiff or delta, history in lazygit, plans and notes in leaf. botd draws none of these itself.
5. **The work stays findable.** A finished task keeps its brief, journal and artifacts in the archive, with links to [the files it touched](https://github.com/odonckers/botd/blob/main/plans/files.md), and bots can search it later.

## Pick your setup

- [A tab per bot in Rex](./rex.md): the setup botd is designed around. Each bot lives in its own tab, tools open in a split beside it, and the tabs come back after a restart.
- [In any terminal](./terminal.md): the same work in one window, with the picker to switch and tools that take over the screen and give it back. Add tmux or your terminal's own tabs if you like.
- [Across machines](https://github.com/odonckers/botd/blob/main/plans/machines.md): a bot on a home server that never sleeps, front ends on every machine you own, and later, bots a whole team shares.

Whichever you pick, it is the same daemon, the same bots and the same protocols underneath. [How botd fits together](../architecture.md) shows those layers.

## Why it works this way

- **One daemon, many doors.** The daemon owns the work. Front ends only show it, so closing a tab, a laptop lid or an SSH session never stops a bot.
- **What a tab shows is fixed by the command that opened it.** `bot attach chief` shows chief until you close it. It never jumps to another bot because you changed directory or another tab looked elsewhere.
- **Your tools, not ours.** Good terminal tools for diffs, Git and Markdown exist, and you have picked yours. botd opens them in the right directory and gets out of the way. [Tools that work well with botd](../tools.md) lists our suggestions.
- **Any work, not only code.** A project is a directory: a repository, a folder of notes, a trip plan. Git features appear only where Git does.
