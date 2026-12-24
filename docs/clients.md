---
title: Use clients
description: "Try the Pulse terminal preview from source, open a conversation with botui, review a request or reach a local daemon from Raycast."
---

The daemon runs tasks. Clients display them and send your decisions. On the same machine, use the daemon's local socket. For another machine, [pair a device or configure a bridge](./server.md#remote-access). A network route alone grants no access.

Using **v0.2.0**? Run `bot` for its bundled terminal UI or `bot --help` for the CLI. The examples below are for current source.

## Try Pulse

Pulse is an opt-in Blood terminal preview. Try the offline fixture first. It shows sample messages and keeps your answers on this machine. You need Linux, Git, [Blood 0.0.22](https://github.com/anomalyco/blood/releases/tag/v0.0.22) and Clang 19.

```sh
git clone https://github.com/odonckers/pulse.git
cd pulse
git switch --detach 9192484e10b50388a19985d01636be475733c848
cd blood
blood pkg fetch
blood check
blood build -o ./pulse
./pulse --fixture
```

Look for **FIXTURE**. Press **Tab** to review the file request, **D** to select denial and **Enter** to confirm. Press **Ctrl-Q** to quit.

For a live trial, use a disposable [source build](./install.md#build-from-source) with synthetic data and its matching `botd` on your `PATH`. Run [`botd bots`](./commands.md#botd-bots). If `chief` is missing, check the daemon’s [model setup](./setup.md#connect-a-model) before continuing.

Once `chief` appears, run `./pulse attach chief` from the same directory. Live requests use numbered options. Follow the [Pulse guide](https://github.com/odonckers/pulse/blob/9192484e10b50388a19985d01636be475733c848/blood/README.md) for access, reconnects and uncertain outcomes. Keep [botui](#botui) installed to switch back.

## botui

The [Pulse repository](https://github.com/odonckers/pulse) builds the Rust terminal client `botui` from the package `botd-tui`. With [botd installed](./install.md#build-from-source) and the pinned Rust toolchain available, install the standalone terminal client from source.

```sh
cargo install --locked --git https://github.com/odonckers/pulse botd-tui
botui
```

To work on another daemon, use `botui --host nas` with a configured host named `nas`. Keep the server name visible when two machines both have a bot named chief. A host alias selects the route and can differ from that server name.

### Open a conversation

1. Press **Ctrl+B** in sessions or **c** from the conversation pane to open contacts.
2. Filter public contacts or type the complete address of a private bot you know, such as `chief@home`. A private bot does not appear in search. Internal bots cannot be opened.
3. **Enter** opens for reading. An operator can press **Tab** to start writing. Wait for **INSERT** before typing. If a request is open, read it first. An observer can read but cannot send.

If the connection drops, reopen the contact after reconnecting. An older daemon may lack the directory. See [contact identity and visibility](./specs/wire/contacts.md).

### Switch conversations in a terminal

Press **Ctrl+X** then **p** to open the Command Center. Search for a session
and press **Ctrl+T** to keep both conversations open. In a standard terminal,
click a title or press **Ctrl+X** then **[** or **]** to switch tabs.
Each thread keeps its own unsent draft. An exclamation mark flags a pending
decision. Press **Ctrl+X** then **c** to close one of several tabs.
The task keeps running on the daemon. Tabs and drafts stay in the current
client process.

### Choose a model for a new session

1. Press **Ctrl+X** then **p** and select **New session** in the project. The draft uses the project default until you choose a model.
2. Before sending the first message, press **Ctrl+X** then uppercase **M**. Type `profile/model`, such as `work/vendor/model`, and press **Enter**. Check the choice above the composer. This step sends no message.
3. Write your prompt and press **Enter**. If the profile is unavailable, correct the choice in the same draft. If the client reports **Send unconfirmed**, check the session list and history before trying again.

**Esc** cancels a change. To restore the project default, open the model picker again and press **Enter** with the field empty. Only an operator can choose a model. A different profile or model starts without the default model’s options. To choose from a shell, use [botd new](./commands.md#botd-new). Check `botd status` on the selected host for registered profiles. The harness determines which models are available.

### Review a request before answering

A long command or proposed file can extend above the visible conversation. With the conversation focused, press **v** or tap **review** to start at the first line. The title shows which rows are visible. Scroll with **j** and **k**, the arrow keys or the mouse wheel. Press **gg** for the beginning or **G** for the end.

Number keys cannot answer while you are in review. Press **Esc** to return to the conversation, check that the same request is still open, then press the number beside your choice or tap its label. Options depend on the harness. An observer can read a request but cannot answer it.

### Approve or deny a bot’s next step

When a bot needs permission to start a worker or hand off a task, open **Tasks** with **Ctrl+X** then **l**. Pending decisions appear above the tasks. Press **gg** for the first row, then **j** or **k** to select a decision. Press **Enter** or tap the row to open the review.

Check the tool name and read the full question. Use **j**, **k** or the mouse wheel to scroll, **gg** to return to the beginning and **G** to reach the end. Check who receives the work and what information it contains.

Press **a** to select approval or **d** to select denial. Check the choice at the bottom of the review. Press **Enter** or tap **confirm** to send it. **Esc** closes the review without sending. Resizing clears the selection. Observers can only read.

A changed request or lost connection closes the review. If the outcome is unconfirmed, check the conversation and run [`botd decide`](./commands.md#botd-decide) before taking further action. Botui keeps that decision locked while it remains open.

### Interrupt a turn or reconnect

Press **Ctrl+C** to interrupt the running turn. Wait for its outcome and check the project before retrying. An interruption can leave work already done in place.

While offline, botui hides cached messages and closes the review view. A reconnect to the same server, log and role keeps unsent drafts in memory. Read the latest messages and decisions before sending anything again. If you see **Input ignored**, check which request is open. A key pressed for an earlier request cannot answer its replacement.

If the server identity or your role changes, botui closes the view. Reopen the client and select the conversation again. Closing the client discards unsent drafts. To open a known session directly, use the ID printed by [botd new](./commands.md#botd-new).

```sh
botui attach --session "$SESSION_ID"
```

### Read tool output

**Ctrl+O** expands the available previews and folds them again. For a body marked **output omitted**, press **o**, select an item with **[** or **]**, then press **Enter** to fetch it. Scrolling alone does not fetch anything. The detail view displays up to 16 KiB of text. The result can be unavailable or refused. **Esc** closes the view.

Press **?** for keys. In `~/.config/botui/config.toml`, the `[tui]` setting `avatars = "animate"` opts into motion on supported Kitty terminals. Use `"text"` for initials. The [Pulse repository](https://github.com/odonckers/pulse) lists the settings and tool shortcuts.

## raybot

The [Raycast extension source](https://github.com/odonckers/raybot) offers **Sessions**, **New Session**, **Decisions** and **botd Status**. Start a local daemon first. If Raycast uses a different environment from your shell, copy the socket path shown by `botd status` into **Socket Path**. Use only a socket you trust.

<a id="botline"></a>

## Oxi

See [Oxi](./architecture.md#oxi) for the existing desktop and iOS clients and the [ecosystem guide](./ecosystem.md#clients) for the planned Blood apps. For a device connecting to a server, read [how pairing works](./specs/wire/tcp.md#pairing).

## Command line

Run `botd status` to check the server and `botd sessions` to list sessions on current source. [Commands](./commands.md) covers task submission, logs and decisions. [Work with bots](./working-with-bots.md) shows how to keep a tab per bot.
