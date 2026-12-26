---
title: Run your first task
description: Give chief a short writing task in an empty folder. Save the task ID and use it to follow the same work after you leave the terminal.
---

Ask [chief](./configuration.md#chief), the default bot, to write a ferry notice. Save the [task](./concepts.md#tasks-and-threads) ID so you can return to it from another terminal.

## What you need

Check that `botd --help` lists `serve`. If you have the separate `bot` command, [follow the bundled setup and tutorial](./basics.md#choose-a-version).

Use a shell on the daemon machine with operator access and a [configured model](./setup.md#connect-a-model). Sending the prompt may incur charges.

<a id="1-say-hello-to-chief"></a>

## 1. Find chief

```sh
botd bots
```

Look for `chief`. If it is missing, check the [model setup](./setup.md#connect-a-model) and the [bot files](./configuration.md#bot-files) before continuing.

## 2. Hand chief a task

Run this once. It creates an empty folder for the task.

```sh
work=$(mktemp -d) &&
task=$(botd run --bot chief --project "$work" --title "Ferry notice" \
  "Write a two-line notice. The ferry leaves at nine. Bring a ticket.") &&
printf '%s\n' "$task"
```

Look for `chief took the task` and a task ID. Save the full ID. A reply can take longer.

If the connection breaks before you see an ID, do not submit the task again. [Find the original task](#resume-a-task).

<a id="3-read-the-task"></a>

## Resume a task

On the same server, find **Ferry notice** in the list below. If titles repeat, compare the task details and full IDs. If you cannot identify the original task, stop and check with the operator.

```sh
botd tasks --all
```

In a new terminal, replace `"$task"` with the full ID you saved or found in the list.

```sh
botd task "$task"
```

The detail view shows the full ID and the task state. Run the second command again to see new reports or the outcome.

If the bot asks for permission, [inspect the request](./commands.md#botd-decide). You can [cancel this task](./commands.md#botd-task) if it asks for access you did not expect.

<a id="4-see-every-step-it-took"></a>

<a id="4-check-recent-activity"></a>

## Check recent activity (optional)

The [activity log](./commands.md#botd-log) can show other people’s work. Skip this step on a shared screen. For this task alone, use `botd task "$task"`.

```sh
botd log
```

## What you did

You handed work to the daemon and found it again without sending the prompt twice. The terminal can close while the daemon continues to run.

## Next

To start a conversation in [botui](./clients.md#botui), run `botui attach chief`. Press **i** and wait for **INSERT** before typing.

[Follow tasks across terminals](./working-with-bots.md).
