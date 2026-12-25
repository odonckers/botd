---
title: Follow a task from start to finish
description: Give chief a task from your project folder, answer a request and check the outcome from another terminal. Save a follow-up for later.
---

Start with a [source installation](./install.md#build-from-source) and a [connected model](./setup.md#connect-a-model). Open a terminal in the folder where you want chief to work. For a first run, choose a scratch folder with a short `README.md` and no private files.

<a id="the-shape-of-a-day"></a>

## Give chief a task

Use `--project .` to select this folder even inside a larger project. Save the task ID so you can come back to it.

```sh
task=$(botd run --project . --bot chief --title "Check setup steps" "Read README.md. List any missing setup steps. Leave files unchanged.")
printf '%s\n' "$task"
```

Look for `chief took the task` and a task ID. That confirms receipt. To see what happened next, run `botd task "$task"`.

## A tab per bot

Keep [botui](./clients.md#botui) open in another tab with `botui attach chief`. You can close the client while the daemon keeps working. Leave the server awake and connected.

## Answer a request

If chief is waiting, run [`botd decide`](./commands.md#botd-decide). Read the full request. Check the folder, the proposed action and who will receive any data.

For example, if a request offers `approve` and `deny` for a handoff you didn’t ask for, copy the request ID from that row. Replace `REQUEST_ID` below with that ID.

```sh
botd decide REQUEST_ID deny
botd decide
```

Use the choices shown for each request. A question may need a written reply. If you see `no decisions are waiting`, check the task again. An empty queue alone tells you nothing about the outcome.

A memory warning marked `needs attention` can stay in the queue after you answer. It takes no reply. Run `botd status` on the server first. Under **memory**, `answers  no` means botd couldn’t connect. Check the [memory installation](./install.md#install-the-memory-server) and the socket or address shown.

**Only use [`botd memory check`](./commands.md#botd-memory-check) with a disposable store.** This conformance test writes data to the store.

## Pick up where you left off

After reopening your shell, find **Check setup steps** in the full list, which includes finished tasks.

```sh
botd tasks --all
```

Replace `TASK_ID` in `botd task TASK_ID` with the ID or a unique prefix from that list. Read the journal and outcome. If the title appears twice, compare the briefs and IDs before acting. If a submission lost its connection, check this list before submitting again.

<a id="your-own-tools"></a>

## Check the result

For this review, compare chief’s list with the README. In a Git project, run `git status --short` and `git diff` to check for unexpected changes. For a closer look at recent actions, run [`botd log`](./commands.md#botd-log) on the server.

<a id="questions-and-thoughts-from-anywhere"></a>

## Save a follow-up

<a id="a-capture-key-in-rex"></a>

For a follow-up you want chief to sort later, send a [capture](./commands.md#botd-capture) from your terminal or launcher.

```sh
botd capture --bot chief "Consider adding a sample setup transcript."
```

Keep the capture ID. Chief may add the idea to existing work. For a quick answer in a separate session, use [`botd ask`](./commands.md#botd-ask).

<a id="next"></a>

[Open the same conversation from another client](./clients.md#open-a-conversation).
