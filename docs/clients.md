---
title: Open a bot conversation
description: Open a conversation with chief in botui, review a request and reconnect after a lost connection. Try Pulse offline with sample data.
---

Run `botd --help`. If the list lacks `serve`, you have the [bundled release](./install.md). In that case, run `bot` to open the terminal or `bot --help` for commands.

With current source, use [botui](#botui) for daily work. [Try Pulse](#try-pulse) with sample data.

## botui

Use the same toolchain as your [botd installation](./install.md#build-from-source). Install the terminal client from the [Pulse repository](https://github.com/odonckers/pulse).

```sh
cargo install --locked --git https://github.com/odonckers/pulse --rev ad8b8d22669f49038137887c83c86e0c657e5ac5 botd-tui
```

[Connect a model](./setup.md#connect-a-model) if you haven’t already. Run `botd bots` to find a bot, then `botui attach chief` to open chief’s conversation.

### Open a conversation

On a second machine, [set up remote access](./server.md#remote-access) first. For a host named `nas`, run `botui --host nas`. Check the server name before writing. Two servers can each have a bot named chief.

Press **Ctrl+B** in sessions or **c** in the conversation pane. Pick a public contact. For a private bot, type its full address, such as `chief@home` on a server named `home`. Press **Enter** to read. To write as an operator, press **Tab** instead. Wait for **INSERT** before typing. A pending request takes priority.

### Switch conversations in a terminal

Press **Ctrl+X**, then **p**. Find a session and press **Ctrl+T** to open another tab. Switch with **Ctrl+X**, then **[** or **]**. Drafts stay in this client until you close it.

### Choose a model for a new session

Press **Ctrl+X**, then **p** and choose **New session**. Before sending, press **Ctrl+X**, then uppercase **M**. Enter a [profile and model](./harnesses.md) such as `desk/default`, then press **Enter**. Check the choice above the composer.

### Review a request before answering

With the conversation focused, press **v** to read a long request. Scroll with the arrow keys. Press **Esc**, check that the same request is still open and press the number beside your choice. Leave it pending if you can’t see enough to decide.

### Approve or deny a bot’s next step

For a handoff or worker request, press **Ctrl+X**, then **l** to open **Tasks**. Select the pending decision and press **Enter**. Check the recipient and the work being shared. Press **a** to approve or **d** to deny. Read the selection and press **Enter** to confirm. **Esc** leaves it pending.

### Interrupt a turn or reconnect

Press **Ctrl+C** to interrupt a turn in botui. Check what already ran before trying again.

After a disconnect, check the server, conversation and latest replies. Reopen the contact if necessary. If an answer is unconfirmed, inspect [pending decisions](./commands.md#botd-decide) on that server. Verify the outcome before sending anything again.

### Read tool output

With the conversation pane focused, press **Ctrl+O** to expand previews. For **output omitted**, press **o**, select with **[** or **]** and press **Enter** to fetch the detail. **Esc** closes it.

## Try Pulse

Pulse is a terminal preview for Apple silicon Macs and x86-64 Linux. Use sample data and keep your everyday client installed. Follow the [Pulse build guide](https://github.com/odonckers/pulse/blob/ad8b8d22669f49038137887c83c86e0c657e5ac5/blood/README.md#build-and-try-offline). From `blood/`, run `./pulse --fixture` in a terminal at least 34 columns wide and 10 rows tall.

1. Look for **FIXTURE** and **Allow file access?**
2. Press **Tab**, then lowercase **d**. Check **Deny? Enter confirms**.
3. Press **Enter**. Look for **Reviewed**. Press **Ctrl+Q** to quit.

For a live trial, start a disposable botd on the same machine. Use the same user and XDG directories. Run `unset PULSE_LOCAL`, then `./pulse attach chief`. Look for **local / chief**. Pulse connects directly to the socket without needing `botd` on its `PATH`.

Quit with **Ctrl+Q** before switching. To open a specific thread, set `THREAD_ID` to its full UUID and run `./pulse attach --thread "$THREAD_ID"`.

If `subscribe_management` returns `unknown_method`, the running daemon may be too old even if `botd --help` lists `serve` and `bridge`. Restart the disposable daemon with a current source build and reconnect.

As an operator, press **Tab** to review a live request. Press the number beside your choice (**1** or **2**). Check the label and ID under **Confirm**. Press **Enter** to send or **Esc** to cancel. If Pulse says **Review in botui**, quit with **Ctrl+Q**. Open the same conversation with `botui attach chief` or `botui attach --thread "$THREAD_ID"` on that server.

If an open conversation disconnects with no command in doubt, Pulse can retry once. If you see **Outcome unknown**, **do not resend**. Save the command ID, thread ID and server name. Ask the operator to verify that command in the server history. A matching message alone can’t confirm it.

## raybot

The [Raycast extension](https://github.com/odonckers/raybot) offers **Sessions**, **New Session**, **Decisions** and **botd Status**. If it can’t find your local daemon, compare **Socket Path** with the socket in `botd status`.

<a id="botline"></a>

## Oxi

[Build Oxi on an Apple silicon Mac](./oxi.md) to follow a local thread. The browser demo uses a sample request.

## Command line

To follow work without leaving your shell, [submit a task and check its outcome](./working-with-bots.md).
