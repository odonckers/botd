---
title: Hand a bot its first task
description: "A first run of botd: talk to chief, the bot botd starts with, hand it a small task in a folder of yours, and read every step it took."
---

In this tutorial you talk to chief, the bot botd starts with, hand it a small task in a folder of your own, and read what it did. You end with a finished task, and you will have used the commands you need every day.

## What you need

- botd installed, as [Install botd](./install.md) says, and [botui](https://github.com/odonckers/botd-tui) for the terminal UI.
- An inference [provider](./harnesses.md#providers) and a profile for it in `config.toml`, or, on your own machine, [Claude Code](https://code.claude.com) installed and signed in.
- A folder with a few files in it, such as a repository you know.

## 1. Say hello to chief

Open a terminal and run:

```sh
botui
```

The TUI, [botui](https://github.com/odonckers/botd-tui), opens on chief's standing thread. Write `hello, what can you do?` and press enter. chief's answer streams into the middle of the screen. This thread is where you talk to chief from now on, and it keeps its history when you close `botui`.

Press `^x ?` to see every key, then `^x q` to quit `botui`. chief keeps running in the daemon.

## 2. Hand chief a task

Go to your folder and hand chief some work:

```sh
cd ~/code/my-project
botd run --wait "List the five largest files in this folder and say what each one is for."
```

`botd run` files the work as a task in the folder you are in, and prints the task's id. With `--wait`, it stays and prints each status line chief reports as it works, then the summary when the task is done.

## 3. Read the task

List your tasks, finished ones included:

```sh
botd tasks --all
```

Each task is one line: the start of its id, its phase, its bot, its title and its latest status. Open yours in full with the start of its id:

```sh
botd task 0193b0a1
```

You see the brief chief wrote, its journal of status reports, the outcome, and the threads it started to do the work.

## 4. See every step it took

```sh
botd log
```

The activity log lists the newest steps botd took: the prompt it sent, each wait for the model, each reply and tool call. Nothing botd does is hidden from this log.

## What you did

You talked to a bot in its standing thread, handed it a task with `botd run`, followed the task with `botd tasks` and `botd task`, and read the steps behind it with `botd log`.

## Next

- [Set up your bots](./setup.md): make more bots, and change what chief and the others do.
- [Commands](./commands.md): `botd run`, `botd capture`, `botd decide` and every other command.
- [Architecture](./concepts.md): what bots, tasks, threads and sessions are, and how they relate.
