---
title: Open a bot conversation
description: Open a conversation with chief in botui, review a request and reconnect after a lost connection. Try Pulse offline with sample data.
---

Run `botd --help`. If the list lacks `serve`, you have the [bundled release](./install.md). In that case, run `bot` to open the terminal or `bot --help` for commands.

With current source, use [botui](#botui) for daily work. [Try Pulse](#try-pulse) with sample data.

## botui

Use the same toolchain as your [botd installation](./install.md#build-from-source). Install the terminal client from the [Pulse repository](https://github.com/odonckers/pulse).

```sh
cargo install --locked --git https://github.com/odonckers/pulse botd-tui
```

[Connect a model](./setup.md#connect-a-model) if you haven’t already. Run `botd bots` to find a bot, then `botui attach chief` to open chief’s conversation.

### Open a conversation

On a second machine, [set up remote access](./server.md#remote-access) first. For a host named `nas`, run `botui --host nas`. Check the server name before writing. Two servers can each have a bot named chief.

Press **Ctrl+B** in sessions or **c** in the conversation pane. Pick a contact or enter a private address you know, such as `chief@home`. Press **Enter** to read. Operators can press **Tab** and wait for **INSERT** before typing. Observers can only read.

### Switch conversations in a terminal

Press **Ctrl+X**, then **p**. Find a session and press **Ctrl+T** to open another tab. Switch with **Ctrl+X**, then **[** or **]**. Drafts stay in this client until you close it.

### Choose a model for a new session

Choose **New session** from the same menu. Before sending, press **Ctrl+X**, then uppercase **M**. Enter a [profile and model](./harnesses.md), then press **Enter**. Check the choice above the composer.

### Review a request before answering

Press **v** to read a long request. Scroll with the arrow keys. Press **Esc**, check that the same request is still open and press the number beside your choice. Leave it pending if you can’t see enough to decide.

### Approve or deny a bot’s next step

For a handoff or worker request, press **Ctrl+X**, then **l** to open **Tasks**. Select the pending decision and press **Enter**. Check the recipient and the work being shared. Press **a** to approve or **d** to deny. Read the selection and press **Enter** to confirm. **Esc** leaves it pending.

### Interrupt a turn or reconnect

Press **Ctrl+C** to interrupt a turn in botui. Check what already ran before trying again.

After a disconnect, check the server, conversation and latest replies. Reopen the contact if necessary. If an answer is unconfirmed, inspect [pending decisions](./commands.md#botd-decide) on that server. Verify the outcome before sending anything again.

### Read tool output

Press **Ctrl+O** to expand previews. For **output omitted**, press **o**, select with **[** or **]** and press **Enter** to fetch the detail. **Esc** closes it.

## Try Pulse

Pulse is a terminal preview for Apple silicon Macs and Linux. Use sample data and keep your everyday client installed. Follow the [Pulse build guide](https://github.com/odonckers/pulse/blob/44cd288c412c8fa9530479183c2933a58bb1a409/blood/README.md#build). Start offline with `./pulse --fixture` from the build directory.

1. Look for **FIXTURE** and **Allow file access?**
2. Press **Tab**, then **D**. Check **Deny? Enter confirms**.
3. Press **Enter**. Look for **Reviewed**. Press **Ctrl+Q** to quit.

For a live trial, start a disposable botd on the same machine. Run `./pulse attach chief` as the same user. Pulse connects directly to the local socket. You don’t need a bridge or `botd` on Pulse’s `PATH`.

To open a specific thread, set `THREAD_ID` to its full UUID and run `./pulse attach --thread "$THREAD_ID"`.

If `subscribe_management` returns `unknown_method`, the running daemon may be too old even if `botd --help` lists `serve` and `bridge`. Restart the disposable daemon with a current source build and reconnect.

Press **Tab** to review a live request. Choose the number beside your choice and check the label and ID before pressing **Enter**. If Pulse says **Review in botui**, quit with **Ctrl+Q**. Open the same conversation with `botui attach chief` or `botui attach --thread "$THREAD_ID"` on that server.

Pulse tries to reconnect once. If you see **Outcome unknown**, **do not resend**. Save the command ID, thread ID and server name. Ask the operator to verify that command in the server history. A matching message alone can’t confirm it.

## raybot

The [Raycast extension](https://github.com/odonckers/raybot) offers **Sessions**, **New Session**, **Decisions** and **botd Status**. If it can’t find your local daemon, compare **Socket Path** with the socket in `botd status`.

<a id="botline"></a>

## Oxi

Oxi for Mac is in development. Use a terminal client for daily work.

## Command line

To follow work without leaving your shell, [submit a task and check its outcome](./working-with-bots.md).
