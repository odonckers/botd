---
title: Run a server
description: "Run botd on your own computer or a NAS, choose a model, connect devices securely, check the event log and back up your data."
---

Put the daemon on the machine that should keep working when you close your client. On a NAS, start with the [versioned Docker guide](./docker.md). For native installs, [check your version](./install.md) first. Commands here follow current source.

## Local service

Install [PostgreSQL and botd](./install.md#what-you-need), then [set up a provider](./setup.md#connect-a-model) or [choose a harness](./harnesses.md). Install the [memory server](./install.md#install-the-memory-server) before installing the service if you use the default memory settings.

Run `botd serve` to watch a foreground server. For a service that starts at login, follow [Run the daemon](./install.md#run-the-daemon). Check `botd status` before starting another server. Look for the socket, the database and whether the memory server answers.

## Remote access

1. Choose a reachable address on a network you trust and configure [the TCP listener](./configuration.md#server). Keep PostgreSQL and the memory socket private.
2. On the server, [create a pairing invitation](./commands.md#botd-pair). Use `botd pair --role observer` for read-only access. An operator can make changes. Treat the invitation like a secret.
3. On the client, [add the host](./commands.md#botd-host). Verify the server and its certificate before trusting the connection. You can also use a configured [SSH bridge](./commands.md#botd-bridge).
4. [Review or revoke paired devices](./commands.md#botd-devices) when access changes. A tailnet provides connectivity. It does not decide a device's role.

## Memory

The standalone [memd](./architecture.md#memd) program is named `botd-mem`. Run `botd-mem paths` to locate the Markdown files, priming log, search index and socket. Its own `[priming]` settings control ranking and how much context a bot gets. See [Priming](./specs/priming.md) and the [memory server settings](https://github.com/odonckers/botd-mem#configuration).

## Inspect and recover

Follow [one turn through the system](./turn-lifecycle.md) to distinguish an approval wait from a failed tool call. Before upgrading, [back up the database and attachments](./backup.md) and check [what the backup leaves out](./backup.md#what-a-backup-does-not-hold). Back up memories separately with `botd-mem backup` and protect copies as private data.
