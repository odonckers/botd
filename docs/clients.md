---
title: Use clients
description: "Open a local or remote conversation with botui, review tool output and decisions, or reach a local botd server from Raycast."
---

The daemon runs tasks. Clients display them and send your decisions. On the same machine, use the daemon's local socket. For another machine, [pair a device or configure a bridge](./server.md#remote-access). A network route alone grants no access.

Using **v0.2.0**? Run `bot` for its bundled terminal UI or `bot --help` for the CLI. The examples below are for current source.

## botui

With [botd installed](./install.md#build-from-source) and the pinned Rust toolchain available, install the standalone terminal client from source.

```sh
cargo install --locked --git https://github.com/odonckers/botui botd-tui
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

### Read tool output

**Ctrl+O** expands the available previews and folds them again. For a body marked **output omitted**, press **o**, select an item with **[** or **]**, then press **Enter** to fetch it. Scrolling alone does not fetch anything. The detail view displays up to 16 KiB of text. The result can be unavailable or refused. **Esc** closes the view.

Press **?** for keys. In `~/.config/botui/config.toml`, the `[tui]` setting `avatars = "animate"` opts into motion on supported Kitty terminals. Use `"text"` for initials. The [botui repository](https://github.com/odonckers/botui) lists the settings and tool shortcuts.

## raybot

The [Raycast extension source](https://github.com/odonckers/raybot) offers **Sessions**, **New Session**, **Decisions** and **botd Status**. Start a local daemon first. If Raycast uses a different environment from your shell, copy the socket path shown by `botd status` into **Socket Path**. Use only a socket you trust.

## Botline

See [Botline availability](./architecture.md#botline) for the macOS and iOS project. For a device connecting to a server, read [how pairing works](./specs/wire/tcp.md#pairing).

## Command line

Run `botd status` to check the server and `botd sessions` to list sessions on current source. [Commands](./commands.md) covers task submission, logs and decisions. [Work with bots](./working-with-bots.md) shows how to keep a tab per bot.
