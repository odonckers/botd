---
title: Use clients
description: "Open a local or remote conversation with botui, review tool output and decisions, or reach a local botd server from Raycast."
---

The daemon runs tasks. Clients display them and send your decisions. On the same machine, use the daemon's local socket. For another machine, [pair a device or configure a bridge](./server.md#remote-access). A network route alone grants no access.

Using **v0.2.0**? Run `bot` for its bundled terminal UI or `bot --help` for the CLI. The examples below are for current source.

## botui

With [botd installed](./install.md#build-from-source) and the pinned Rust toolchain available, install the standalone terminal client from source.

```sh
cargo install --locked --git https://github.com/odonckers/botd-tui botd-tui
botui
```

To work on another daemon, use `botui --host nas` with a configured host named `nas`. Keep the server name visible when two machines both have a bot named chief. A host alias selects the route and can differ from that server name.

### Open a conversation

1. Press **Ctrl+B** in sessions or **c** from the conversation pane to open contacts.
2. Filter public contacts or type the complete address of a private bot you know, such as `chief@home`. A private bot does not appear in search. Internal bots cannot be opened.
3. **Enter** opens for reading. An operator can press **Tab** to start writing. Wait for **INSERT** before typing. If a request is open, read it first. An observer can read but cannot send.

If the connection drops, reopen the contact after reconnecting. An older daemon may lack the directory. See [contact identity and visibility](./specs/wire/contacts.md).

### Read tool output

**Ctrl+O** expands the available previews and folds them again. For a body marked **output omitted**, press **o**, select an item with **[** or **]**, then press **Enter** to fetch it. Scrolling alone does not fetch anything. The detail view displays up to 16 KiB of text. The result can be unavailable or refused. **Esc** closes the view.

Press **?** for keys. In `~/.config/botui/config.toml`, the `[tui]` setting `avatars = "animate"` opts into motion on supported Kitty terminals. Use `"text"` for initials. The [botui repository](https://github.com/odonckers/botd-tui) lists the settings and tool shortcuts.

## raybot

The [Raycast extension source](https://github.com/odonckers/botd-raycast) offers **Sessions**, **New Session**, **Decisions** and **botd Status**. Start a local daemon first. If Raycast uses a different environment from your shell, copy the socket path shown by `botd status` into **Socket Path**. Use only a socket you trust.

## Botline

[Botline](https://github.com/odonckers/botline) is available as source for macOS 14 and iOS 17 or later. Both apps share the `BotlineUI` Swift package and use `BotdClient` from [botlib](./libraries.md#swift-and-pairing). There is no app release. Use an Apple silicon Mac with Xcode, XcodeGen, Git and SwiftPM. Run each block from the root of a clean Botline checkout unless indicated otherwise.

### macOS and shared UI

```sh
swift test --package-path apps/shared/BotlineUI
swift test --package-path apps/macos --skip testLifecycle
swift build --package-path apps/macos -c release
```

The standalone tests skip `testLifecycle` because it needs a separate runtime prototype with PostgreSQL and botd. The checkout includes preview and debug code. It does not package the runtime, install a service or include the embedded route probe adapter.

### Local socket trust

Connect only to a trusted local server. The Mac app looks for `$XDG_RUNTIME_DIR/botd/server.sock` when the runtime directory is absolute. Otherwise it uses `$XDG_STATE_HOME/botd/run/server.sock`, defaulting to `~/.local/state/botd/run/server.sock` if the state directory is unset or relative.

Use a direct path without symlinks except the standard macOS `/tmp` and `/var` aliases. Before an explicit connection the app checks that you own the socket (0600) and its directory (0700) and checks ancestor ownership and permissions. These checks do not authenticate the peer. Automatic SDK reconnects do not repeat them. Keep the path trusted throughout the session.

### iOS Simulator

Boot a disposable arm64 iPhone simulator. If more than one is running, replace `booted` in the last command with the simulator’s UDID. The first loop builds both configurations without signing. The final script checks contacts, fields and icons.

```sh
(
  set -e
  cd apps/ios
  xcodegen generate
  mkdir -p .build
  export TMPDIR="$(mktemp -d)"
  for config in Release Debug; do
    xcodebuild -project Botd.xcodeproj -scheme Botd -configuration "$config" \
      -destination 'generic/platform=iOS Simulator' -derivedDataPath "$TMPDIR/botd-ios-derived" \
      ARCHS=arm64 CODE_SIGNING_ALLOWED=NO build
  done
  bash Fixture/simulator-checks.sh booted
)
```

### Optional XCUITest replay

Use a fresh simulator and a disposable checkout with Python 3 and OpenSSL. From `apps/ios`, run the following with a matching simulator installed.

```sh
bash Fixture/test.sh 'platform=iOS Simulator,name=iPhone 17 Pro,OS=26.1'
```

The runner uses a synthetic loopback server, writes a temporary test pin and clears it on exit. Keep generated projects, test data and build products out of review.

Leave the optional route probe disabled. Its adapter and the real-daemon test harness are outside the repository. These checks do not validate physical devices, signing, distribution, [live pairing](./specs/wire/tcp.md#pairing) or model provider readiness.

## Command line

Run `botd status` to check the server and `botd sessions` to list sessions on current source. [Commands](./commands.md) covers task submission, logs and decisions. [Work with bots](./working-with-bots.md) shows how to keep a tab per bot.
