---
title: Run a server
description: Run botd under a private account, check the database and memory service, start at login and control which devices can reach your bots.
---

Use the [source install](./install.md#build-from-source) for these commands. For the bundled release, use the [release start guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/install.md#start). For a NAS, follow [Run botd in Docker](./docker.md).

## Local service

Start under the account that will own the bots. Check the configuration before starting anything.

```sh
botd config check
botd status
```

If the daemon already runs, skip to the checks below. Otherwise, start [local memory](./install.md#install-the-memory-server) with `botd-mem serve` in one terminal. Skip that step for external or disabled memory. Run `botd serve` in another terminal. Keep both open.

From a third terminal with the same account and paths, run `botd status` again.

| Check | What to look for |
| --- | --- |
| botd | `running  yes` and the expected socket |
| Database | `running  yes` and the expected storage location |
| Local memory | `answers  yes` |

Wait for the services you use before running `botd bots --json`. With a [model profile](./setup.md#connect-a-model) on a new server, look for `chief` and its standing thread. If you see a missing profile warning, configure a model before asking for a reply.

### Start at login

Wait for work to finish. Stop the foreground daemon with Ctrl+C, then stop local memory the same way. Verify both are stopped with `botd status`.

For default memory, check `command -v botd-mem` first. Run `botd service install` and follow the printed start commands, memory first. The installer can write the daemon definition before a missing memory command stops installation. Fix the path and rerun it if needed.

- **Linux** uses systemd user services. They can stop at logout. Check your host's logout policy before relying on unattended work.
- **macOS** uses launchd agents in your login session. Keep the account signed in.

Repeat the status checks. After changing startup settings, run `botd config check`, wait for active work to finish and run `botd service restart`.

### Stop for maintenance

Close clients first. A local command that needs a daemon can start one again. On Linux run `systemctl --user stop botd.service` followed by `systemctl --user stop botd-mem.service` for local memory.

On macOS run `launchctl bootout "gui/$(id -u)/sh.botd.botd"`. For local memory, repeat with the label from its plist. Find the plist path with `botd status`. Confirm shutdown with `botd status`. Use `botd service restart` to bring installed services back.

## Local account access

Keep sockets, configuration and data private. Anyone who can run commands as the owner can act as that owner. Use separate accounts and storage for independent owners. An [SSH bridge](./commands.md#botd-bridge) has the remote account's access.

## Remote access

Leave TCP disabled for local use. To pair a read-only device, choose a private address assigned to the server. Restrict the firewall to intended clients. Leave PostgreSQL and memory private.

1. Add the address under [`[server]`](./configuration.md#server). Replace the example IP with your own.

```toml
[server]
listen = ["100.64.0.12:7443"]
```

2. Validate and restart the daemon. Run [`botd pair --role observer`](./commands.md#botd-pair) on the server. If it reports no listener, check the address and restart before retrying.
3. Share the invitation privately. Verify the certificate fingerprint separately. Run the printed [`botd host add` command](./commands.md#botd-host) on the device. For a host named `nas`, check `botd --host nas bots`.
4. Check [`botd devices`](./commands.md#botd-devices) on the server. To remove access, run `botd devices revoke "$DEVICE"` with the listed device name. Confirm the device can no longer connect.

## Memory

Run `botd-mem paths` to locate [memd](./architecture.md#memd) data and settings. Keep bot IDs through renames. Assign a fresh ID to a replacement bot.

## Inspect and recover

For stalled work, [trace the turn](./turn-lifecycle.md) before retrying. For lost data, [restore into an empty destination](./backup.md). Keep the original files intact.

## Specialist references

### Sharing a contact directory

[Directory guests](./specs/wire/tcp.md#directory-guests) can discover selected contacts. See `botd pair --help` for guest access.

### Requesting one task proposal

[Single-use proposals](./specs/wire/tcp.md#single-use-task-proposals) require a separate grant. See `botd devices --help` for submission, review and revocation.

### Reviewing a text answer

[Reviewed text runs](./specs/wire/tcp.md#reviewed-text-runs) require separate approval to run and to share the answer.

### Scoped memory credentials

See the [memory access policy](./specs/memory.md#scoped-unix-credentials-version-1) and [stable agent names](./specs/memory.md#stable-bot-identities-on-a-scoped-socket).

### Recover a local peer decision

See [recovery after a restart](./peer-lab.md#recover-a-pending-review-after-a-restart) before retrying a decision.

### Receive a handoff in an isolated local lab

The [peer lab](./peer-lab.md) uses `botd serve --peer-receiver "$PROFILE"` with an enrolled [receiver profile](./specs/peer.md#local-receiver-profile-version-1). See [live revocation](./peer-lab.md#revoke-a-running-receiver-enrollment) to withdraw access.

### Send from a local task

See [dispatch from an active task](./peer-lab.md#dispatch-from-an-active-task).
