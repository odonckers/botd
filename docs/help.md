---
title: Troubleshoot botd
description: Find a missing command, check a connection or access problem and recover safely after a lost reply or failed restore.
---

If you lost a reply after sending a message or approving a request, [check the outcome](#outcome-unknown) first.

## Outcome unknown

**Do not resend.** The server may already have accepted the command. Save the server name, thread UUID and command ID privately. If an ID is missing, keep the time of the attempt.

Reconnect to the same authenticated daemon for inspection only. Read the existing thread and ask an operator to verify the command against the server's records. Silence in the thread doesn't prove the command failed. Stop if uncertain.

## Missing command

Run `command -v botd` on the device you want to connect.

- **No path appears.** [Install the CLI from source](./install.md#build-from-source). For a client device, stop after adding the binary to your `PATH`. You don’t need a local server.
- **A path appears.** Run `botd --help` and [identify your installation](./install.md#start). If `botd host add --help` lacks `NAME` or `URI`, [install the source CLI](./install.md#build-from-source) in a fresh directory.

Check that `botd host add --help` lists both arguments. If it does, [return to pairing](./join.md#check-the-invitation). Otherwise stop and check the selected path with the operator.

## Connection

If the connection times out or is refused, check the selected host and whether you're on the expected private network. Stop if the host is unfamiliar. Ask the operator to [check the listener](./server.md#remote-access). For a local server, [check service status](./server.md#local-service).

If the certificate changed, stop. Verify the server and fingerprint independently with the operator. Keep the saved fingerprint in place. If pairing failed, the server may already have registered your device. Ask the operator to check before you [join again](./join.md). If access was revoked, stop and contact the operator.

## Read-only access

If you can read but can't send or approve, check the role in your pairing confirmation. An observer can read but can't act. Directory guests see only selected contacts. If you see `forbidden` or expected different access, stop and ask the operator to check your device and role. Never borrow another device’s credentials.

## Unknown method

Check the method named in the `unknown_method` error. The connected daemon doesn't recognize that request. For example, `subscribe_management` requests an operator's task and decision view. You may still be able to list contacts.

Leave the feature unused. Ask the operator to compare the running daemon with the installed client and [plan a compatible upgrade](./upgrading.md). If the error is `forbidden`, [check your access](#read-only-access).

## Restore

If a restore stops, check the destination account and paths before retrying. A failed restore can leave files behind. Keep the original and backup intact. Have the operator [restore into a fresh destination](./backup.md#restore). If saved thread IDs or memories don't match, keep clients off the restored server until the operator resolves the difference.

## Safe reports

Describe what you expected and what happened. Include the time and time zone, whether you connected locally or remotely, your role, the command name and the error code. Add the client and daemon builds if known. Use invented names in a public example.

Keep identifiers private. Omit invitations, QR images, credentials, tokens, private addresses, configuration files, raw logs, screenshots and conversation text.
