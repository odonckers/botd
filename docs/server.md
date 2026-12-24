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

## Sharing a contact directory

Observers can read broadly. Operators can also make changes. Use a [directory guest](./specs/wire/tcp.md#directory-guests) to share selected contacts without conversation or memory access.

Verify the person independently. Set `PERSON_ID` to their stable UUID. Set `BOT_ID` to the explicit UUID of a public or private bot from `botd bots --json`. This invitation grants one hour of access.

```sh
botd pair --role guest --person "$PERSON_ID" --bot "$BOT_ID" \
  --expires-at "$(( ($(date +%s) + 3600) * 1000 ))"
```

Follow the pairing and revocation steps above. Public contacts appear in the list. Private contacts require an exact address lookup. Grants follow IDs through renames. Revoke access when sharing ends.

## Requesting one task proposal

Use an isolated test account and synthetic text. A proposal waits for review. It starts no work. On the server, set `DEVICE` to the guest device name. Reuse the person and bot IDs from pairing.

```sh
COMMAND=$(uuidgen | tr '[:upper:]' '[:lower:]')
botd devices grant-proposal --command "$COMMAND" --device "$DEVICE" \
  --person "$PERSON_ID" --bot "$BOT_ID"
```

Give the guest the command and bot IDs privately. On the paired device, set both variables and use its host alias.

```sh
printf '%s' 'Review the sample test failure' |
  botd --host nas devices propose --command "$COMMAND" --bot "$BOT_ID"
```

On the server, run `botd devices read-proposal --command "$COMMAND"`. Treat the text as untrusted. Review an answer below or close the grant with `botd devices revoke-proposal --command "$COMMAND"`. Revocation retains history. Keep this registry away from older builds.

## Reviewing a text answer

Use a trusted local Chat Completions service with no forwarding, tools or private context. Set `SOCKET` to its absolute Unix socket path and `MODEL` to the model ID. The daemon owner must own both the private directory and socket. Use modes `0700` and `0600` respectively. Start the foreground daemon with these settings before the test.

```sh
BOTD_PROPOSAL_SOCKET="$SOCKET" BOTD_PROPOSAL_MODEL="$MODEL" botd serve
```

Review the entire prompt before approving a run. Press Enter alone to cancel.

```sh
botd devices run-proposal --command "$COMMAND" --model "$MODEL"
botd devices read-proposal --command "$COMMAND"
```

If the result is uncertain, check the local service before trying again. To share the reviewed answer, run `botd devices release-proposal --command "$COMMAND"`. The original guest can then run `botd --host nas devices proposal-answer --command "$COMMAND" --bot "$BOT_ID"`. Close the grant after delivery. Revocation cannot recall delivered text.

## Memory

Run `botd-mem paths` to locate [memd](./architecture.md#memd) data and settings. Keep bot IDs through renames. Assign a fresh ID to a replacement bot.

### Scoped memory credentials

For per-bot restrictions, prepare the [server policy and client credentials](./specs/memory.md#scoped-unix-credentials-version-1) using [stable agent names](./specs/memory.md#stable-bot-identities-on-a-scoped-socket). Keep both files outside projects. Set `PRIVATE` to their private directory in each terminal.

Start memory with `BOTD_MEM_ACCESS_FILE="$PRIVATE/policy.json" botd-mem serve`. Start botd separately with `BOTD_MEM_SOCKET_CREDENTIALS="$PRIVATE/client.json" botd serve`.

In an isolated account, check `botd memory list chief`. Remove its grant by replacing the policy atomically. Require the read to fail while another authorized bot still succeeds. Repeat after restart. Keep the policy configured on every launch. Without it the default service trusts the local account.

## Inspect and recover

For stalled work, [trace the turn](./turn-lifecycle.md) before retrying. For lost data, [restore into an empty destination](./backup.md). Keep the original files intact.

## Recover a local peer decision

In the [peer lab](./peer-lab.md), run `botd peer-review <task-uuid> --status` on the receiver. Compare the review ID with your original decision. Missing status is inconclusive. Avoid sending the answer again.

For offline history, use the original private journal and trusted receiver identity. Stop other writers first.

```sh
botd serve --peer-history "$JOURNAL_DIRECTORY" \
  --peer-issuer "$RECEIVER_UUID" --peer-key "$RECEIVER_KEY_SHA256"
```

This opens history without a peer listener. Ordinary daemon settings still apply.

## Receive a handoff in an isolated local lab

Use a private [receiver profile](./specs/peer.md#local-receiver-profile-version-1) with approved enrollment. Start `botd serve --peer-receiver "$PROFILE"` on loopback. Verify the recipient name and ID with `botd bots --json`. Review the returned task ID with `botd peer-review`. The receiver queues work for review without executing it.

Keep the listener private. Use [live revocation](./peer-lab.md#revoke-a-running-receiver-enrollment) to withdraw access. Editing files alone does not revoke a running enrollment.

## Send from a local task

After [preparing the sender](./peer-lab.md#dispatch-from-an-active-task), run `botd serve --peer-sender DIRECTORY`. Keep its outbox across restarts. Review the handoff with `botd peer-dispatch PARENT COMMAND` on the local socket.
