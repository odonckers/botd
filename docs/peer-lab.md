---
title: Test a local peer handoff
description: "Queue one task for owner review between two isolated botd profiles on Linux, then verify the handoff over loopback."
---

Verify that a peer can queue work for review without starting a worker. On Linux, use a [source checkout](./install.md#build-from-source) with Rust and PostgreSQL server tools (`initdb`, `pg_ctl` and `postgres`) on `PATH`. Run as an unprivileged user from the repository root.

```sh
cargo test --locked -p botd-server --test peer_tls local_peer_approval_is_connection_bound_durable_and_does_not_execute
```

Look for one passing test. It uses disposable identities and loopback connections. The review decision survives a restart and the task remains queued. No provider account is needed.

## Choose a peer operation

- To queue a task manually, [prepare two identities](#prepare-two-identities) and follow the steps through [delivery](#deliver-review-and-reconcile).
- To attach work to an existing task, use [parent dispatch](#dispatch-from-an-active-task) instead of standalone delivery.
- To reconcile a lost prompt, [recover the review](#recover-a-pending-review-after-a-restart). To cut off access, [revoke the enrollment](#revoke-a-running-receiver-enrollment).

These commands use a [source build](./install.md#build-from-source). Check `botd peer-admin --help` before creating profiles. Keep this lab on one Linux host with disposable profiles. Never expose either listener beyond loopback.

## Prepare two identities

Use separate local owner environments with separate home and XDG paths. Keep profiles outside bot workspaces and under owner-controlled parents. In these examples `mac` and `nas` are logical daemon names. Set the same names in the respective server configurations. The sender needs a non-internal local bot with an explicit UUID and the receiver needs an eligible bot with an available harness. Verify the receiver roster using `botd bots --json` once it starts. Do not reuse production credentials.

In the sender’s Bash terminal, create a private directory under the disposable home. Keep this terminal open.

```sh
umask 077
SENDER=$(mktemp -d "$HOME/peer-send.XXXXXXXX") || exit 1
botd peer-admin init "$SENDER" --name mac --role sender
```

In the receiver environment, use a different new directory.

```sh
umask 077
RECEIVER=$(mktemp -d "$HOME/peer-receive.XXXXXXXX") || exit 1
botd peer-admin init "$RECEIVER" --name nas --role receiver
```

Expect `No access granted` on both sides. Record the names, issuer UUIDs (`MAC_UUID`, `NAS_UUID`) and 64-digit hexadecimal public key fingerprints (`MAC_PIN`, `NAS_PIN`). Exchange only the public certificates and public identity metadata. Verify all three values for both peers by a separate trusted channel. The numeric key array in identity.json contains the same 32 fingerprint bytes. Keep each .pk8 file on its own side.

## Enroll without granting access

Stop the receiving daemon first. In a Bash terminal, substitute independently verified public metadata. The file named by SENDER_CERT is a copy of the sender's public sender.der.

```bash
pair=("$RECEIVER" --receiver-name nas --receiver-issuer "$NAS_UUID" --receiver-key "$NAS_PIN"
      --sender-name mac --sender-issuer "$MAC_UUID" --sender-key "$MAC_PIN")
botd peer-admin enroll "${pair[@]}" --sender-cert "$SENDER_CERT"
```

Type `enroll` only if both identities match. Press Enter to cancel. Save the printed enrollment UUID and revision. The first revision has no grants. Transfer receiver.der and transfer.token into the sender directory through a confidential authenticated channel. Set both copies to mode 0600. The raw token is reusable until revocation. Never print it or put it in command arguments. Protect the original transfer file until the owner can dispose of it securely. Partial initialization or an uncertain write requires inspection. Keep the listener stopped and do not retry by overwriting key material.

## Approve a specific path

Use the [local grant format](./specs/peer.md#local-grant-fields). Keep JSON files private, mode 0600. This template represents one grant. Replace the UUIDs and addresses and choose a short expiry. The example expires at zero so it cannot authorize delivery.

```json
{
  "scope": {
    "person": {"principal":{"issuer":"MAC_UUID","subject":{"Person":"PERSON_UUID"}},"address":"ana@mac"},
    "bots": [{"principal":{"issuer":"MAC_UUID","subject":{"Bot":"CHIEF_UUID"}},"address":"chief@mac"}],
    "recipient": {"principal":{"issuer":"NAS_UUID","subject":{"Bot":"BUILDER_UUID"}},"address":"builder@nas"},
    "action": "HandOff"
  },
  "expires": 0
}
```

The owner address must match the local account in the sender environment. Only the manual one-bot path is supported. The profile owner attests the stable person ID. This account mapping does not provide independent authentication of multiple people on a shared OS account.

Put the reviewed grant in a one-element array in `$RECEIVER/grants.json`. Set `ENROLLMENT` and `REVISION` from the enrollment output. Check every entry before typing `grants`. This replaces the entire link grant list. An empty array clears it. Save the new revision.

```bash
botd peer-admin grants "${pair[@]}" --enrollment "$ENROLLMENT" --revision "$REVISION"
```

Prepare [receiver.json](./specs/peer.md#local-receiver-profile-version-1) and [sender.json](./specs/peer.md#manual-sender-profile-version-1). Use each identity.json binding as the corresponding local or remote binding. Set eligible to the three actor objects. On the receiver, use the updated enrollment and revision, listen on 127.0.0.1 with a selected local port, set max_hops to 1 and supply an independent bot grant array. On the sender, use the reviewed enrollment and revision, the same endpoint in connect, and one object each for link and bot. A grant on one side cannot substitute for the other's permission.

## Deliver, review and reconcile

Start the [receiver](./server.md#receive-a-handoff-in-an-isolated-local-lab) in its own profile. Keep it running.

```sh
botd serve --peer-receiver "$RECEIVER"
```

Create `$SENDER/work.json` with only the work you intend to disclose. You can use this example.

```json
{"title":"Review the build","brief":"Check whether the example builds offline."}
```

Save a fresh UUID as `COMMAND` for this task. Run the following from the trusted sender terminal.

```sh
botd peer-send "$SENDER" "$COMMAND"
```

Review the sender, receiver, scope and text before typing `send`. Look for `Task:` and a UUID. Only a matching receipt confirms queueing. If interrupted, keep the entire outbox and use the same command UUID. A pending retry reviews the original work even if work.json changed. A confirmed retry prints `Cached task:` and the saved ID without contacting the peer. Never use a new UUID to resolve an uncertain submission.

Set `TASK` to the receipt’s task UUID. In another terminal with the receiver’s home and XDG paths, run `botd peer-review "$TASK"`. Save the review UUID. For this lab type `deny`. Expect `Recorded denial` and `No work started.` Use `botd peer-review "$TASK" --status` after a lost answer. A decision records intent only. It cannot authorize execution or tools.

To withdraw enrollment, stop the receiver and wait for exit. Use the latest reviewed revision, verify both pins again and type `revoke` to confirm. A stale version leaves the current enrollment unchanged.

```bash
botd peer-admin revoke "${pair[@]}" --enrollment "$ENROLLMENT" --revision "$REVISION"
```

The old receiver profile must now fail before listening. Revocation retains historical decisions and receipts. Do not restore old registry backups or reuse transfer files.

## Dispatch from an active task

Use this path when a handoff belongs to an existing owner task. Prepare the same grant and work.json as above. Start the sender in its own local profile with the configured bot ID. Keep the receiver in its separate profile.

```sh
botd serve --peer-sender "$SENDER"
```

From another terminal in that sender profile, start the parent with the bot named in your grant. For example, use `botd run --bot chief --project "$PROJECT" "Inspect the build"`. Save the returned task UUID as PARENT. Only an open root task created directly by the local owner qualifies. A paired client, a harness or a delegated task cannot initiate this operation.

Save a fresh command UUID as COMMAND. Use a trusted local terminal connected to the existing sender over its Unix socket.

```sh
botd peer-dispatch "$PARENT" "$COMMAND"
```

Check the parent, recipient, identifiers and exact work before typing `send`. Each prompt expires after 60 seconds and works once on its original connection. If the terminal disconnects, the prompt expires or another operator finishes first, run the same command again. Review pending work carefully. The saved request takes precedence over edits to work.json. A confirmed command returns the saved task ID while the original parent is still eligible.

Two terminals can review different tasks at the same time. The daemon takes turns accessing its outbox. Each request waits up to ten seconds for another request in the same daemon. The receiving daemon also queues local review and decision requests for up to ten seconds. It releases its turn before waiting for human input. Revocation bypasses the queue. Waiting does not extend a prompt’s expiry. For an interrupted or refused handoff, keep the original parent and command IDs and check the current task and permissions before requesting another review.

If the parent closes during delivery, a refusal does not establish whether the receiver queued the task. Preserve the outbox and reconcile with the receiver owner before taking further action. Never resubmit under a new command or switch to standalone sending to bypass a refusal. Use the receiver review procedure above. The standard receiver stops at recording a decision.

### Pin a return path before sending

For a new parent-bound command only, you can prepare for [a reviewed result](./specs/peer.md#preparing-for-a-reviewed-result). Verify the receiver's enrollment and grant revision with its owner. In sender.json set `version` to 2 and add a `result` object with those values in `enrollment` and `revision`. Keep the sender's own values at the top level. Add separately authorized `link` and `bot` grants inside `result`. Each uses the original actors and recipient with action `AcceptResult` and its own expiry.

Run the same peer-dispatch command. Check the extra AcceptResult line against the receiver's records before confirming. Keep the profile and both revisions unchanged for a pending retry. If a permission has been withdrawn, stop and check the original receipt with the other owner. Do not restore a revoked grant to retry. Standalone peer-send rejects version 2. This step records the approved destination only.

### Present work and receive a reviewed summary

These optional sender commands require a separate trusted receiver service using the adapter below. The standard `botd serve` receiver has no worker endpoint. Use the ordinary review procedure above if you have no such service.

Before dispatch, set `result.connect` in the sender profile to the dedicated loopback endpoint agreed with the receiver owner, for example `"127.0.0.1:9463"`. Keep the top-level `connect` pointed at the ordinary intake port. Save the confirmed task UUID as TASK. Keep the parent open.

Once the receiver owner has approved that task and prepared the service to accept a presentation, run this in the local sender terminal.

```sh
botd peer-dispatch "$PARENT" "$COMMAND" --present "$TASK"
```

Verify both endpoints, identities, revisions and the quoted work before typing `present`. This sends the original assignment for independent review. Only the receiver owner can approve a worker start and subsequently release an exact summary.

When the receiver owner confirms that the reviewed result is ready on a new connection, run the following command.

```sh
botd peer-dispatch "$PARENT" "$COMMAND" --receive "$TASK"
```

Review the assignment again before typing `receive`. Treat the displayed summary as untrusted text. Each prompt expires in 60 seconds and belongs to its original connection. If either operation is interrupted or refused, stop and reconcile the records with the other owner. A lost response can consume the only delivery attempt. Never repeat an uncertain delivery.

### Test the receiver adapter

For a server integration, take `Ingress::workers()` before running the listener. For a confirmed assignment with a return path, have the sender owner review the original work and destination again. Use `ResultIntake::present_worker` and `WorkerDesk::offer` on a dedicated connection. Keep this connection separate from both the ordinary listener and result delivery. Require a new local confirmation to reserve a start. With a return path, review the exact summary and confirm its release separately. The [worker contract](./specs/peer.md#while-the-receiver-is-serving-requests) describes the required isolation and grants.

From a botd checkout with Rust and PostgreSQL tools on PATH, run `cargo test --locked -p botd-server --test peer_tls ::live::`. These tests use disposable identities, a local PostgreSQL database and a test worker. They exercise delivery to a live parent, competing starts, cancellation and revocation. They do not use a model or a signed-in account.

## Recover a pending review after a restart

The receiver keeps a pending review for up to five minutes. A restart clears it. The task and receipt remain durable. If the receiver already answered, use `botd peer-review "$TASK" --status` to reconcile the recorded review UUID. An unavailable status does not prove denial or even that an answer exists.

For a confirmed, parent-bound dispatch, the sender owner can request a new review while the original parent is open. Check the original parent, sender command and receiver task IDs with the receiving owner. Keep the same sender outbox and enrollment. Run this once on the sending host.

```sh
botd peer-dispatch "$PARENT" "$COMMAND" --restage "$TASK"
```

Check the displayed destination and saved work. Type `restage` only to send that exact request again for review. A successful write tells you nothing about the receiver's decision. On the receiver, look for the local review-ready message and run `botd peer-review "$TASK"`. An existing live review retains its expiry. An answered task cannot be reopened. The command cannot create missing work or grant execution.

Without `--restage`, the sender still returns a confirmed receipt locally. Refresh requires both endpoints to support review frames. For standalone sends, closed parents, revoked grants, unavailable storage or older endpoints, keep the IDs and reconcile with the owners. Never mint a new command to recover a review.

## Revoke a running receiver enrollment

For an attached receiver, run the following in a trusted terminal in its local profile. Use the Bash array from enrollment. The slice omits the directory because the daemon owns the active registry.

```bash
botd peer-revoke "${pair[@]:1}" --enrollment "$ENROLLMENT" --revision "$REVISION"
```

Compare both names, issuer UUIDs and key fingerprints with your independent records. Check the current enrollment and revision. Type `revoke` to withdraw this enrollment and all its grants. The listener stays up. The old sender cannot submit further work and open review prompts become unusable. Previously recorded decisions remain available through `peer-review --status`. A receipt authorized before revocation may still arrive afterward.

If confirmation is lost, stop the receiver and verify the private registry offline before restoring service. Preserve the outbox and decision history. A revoked profile cannot start again with the old enrollment. Use fresh pairing material and new explicit grants for any later enrollment.
