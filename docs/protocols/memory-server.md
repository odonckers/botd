---
title: Test a memory server
description: Check an independent memory server with disposable data, then connect a local botd profile to its Unix socket.
---

Use this guide when you have an HTTP server and want to check it against botd. Start with a disposable store and a separate botd profile. The checker writes memories. It can leave data behind when a test fails or the server lacks `forget`.

## 1. Listen where botd can reach you

Start your server under your own account. For this test, use an unscoped, owner-only Unix socket in a private directory. Use an account you trust. Any process with the same user ID can choose an agent on this socket.

Follow the [transport rules](../specs/memory.md#transport) before reading a request. For separate agent permissions, use the [scoped socket tests](../specs/memory.md#running-the-sequence) instead. They exercise token checks and revocation with two isolated stores.

## 2. Say what you offer

Set `SOCKET` to your actual path. Use curl with Unix socket support to verify the listener.

```sh
SOCKET=/run/user/1000/mymemory.sock
curl --noproxy '*' --fail --show-error --silent --unix-socket "$SOCKET" http://localhost/v1/capabilities
```

Compare the response with [capabilities](../specs/memory.md#capabilities). Check both versions and look for `prime` and `remember` in `calls`. Advertise only operations your server implements. Stop here if the versions differ.

## 3. Answer a priming

Implement [Priming](../specs/priming.md#the-request) for `POST /v1/prime`. Check the request against the published schema. Select memories that all channel readers can see. Render the layers and validate [the answer](../specs/priming.md#the-answer).

Try the `invalid-budget` case in the [public exchanges](../specs/memory.md#replaying-the-public-examples). A cued budget of `20001` gives `400 bad_request`. A budget of zero is valid. Compare `no-budget` with `recall` to check the count of omitted items.

## 4. Remember each turn

Implement [episode creation](../specs/memory.md#priming). Store the episode before returning its ID. Test a read or a later priming with the same agent. Check that another owner cannot read it. Follow the [public sequence](../specs/memory.md#running-the-sequence) for the expected IDs, timestamps and ordering.

## 5. Point botd at your server

First point the checker directly at the disposable socket. Use [the source CLI](../install.md#build-from-source) in the same shell.

```sh
botd memory check "$SOCKET"
```

Review each `FAIL` and `skip` against the [check rules](../commands.md#botd-memory-check). A successful exit can include skipped checks. Inspect the cleanup report before reusing the store.

## 6. Check it

Once the checks pass, set the socket in the test profile's `config.toml`. Replace the example value with the same absolute path. Edit an existing `[memory]` table in place.

```toml
[memory]
server = "/run/user/1000/mymemory.sock"
```

Start or restart [botd](../install.md#run-the-daemon) under that profile. Run `botd status` and check the memory socket. If the server offers `list`, run `botd memory list <bot>` with a configured test bot's name. Confirm that your server receives the list request. An empty list is a valid result for a new bot.

For loopback TCP, see [memory login](../commands.md#botd-memory) and the [transport requirements](../specs/memory.md#transport). Keep Unix credentials on their configured socket.

## Build it in Rust

The [versioned server adapter](https://crates.io/crates/botd-memory-server/0.2.0) documents the interface for existing v0.2.0 integrations. Check the negotiated protocol versions independently of the package version.

## Next

Compare [memd](https://github.com/odonckers/memd) with your implementation using the [server and harness checks](../specs/priming.md#checking-a-server).
