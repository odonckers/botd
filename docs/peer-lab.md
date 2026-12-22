---
title: Test a local peer handoff
---

# Test a local peer handoff

This Linux lab queues one task for review between two isolated botd profiles on the same host. Neither profile needs access to the other's sessions, provider account or private key. Use only disposable profiles and loopback. Do not use this procedure to expose a listener to a LAN, NAS, tailnet or the internet. The receiver does not execute the task.

## Prepare two identities

Use separate local owner environments with separate home and XDG paths. Keep profiles outside bot workspaces and under owner-controlled parents. In these examples `mac` and `nas` are logical daemon names. Set the same names in the respective server configurations. The sender needs a non-internal local bot with an explicit UUID and the receiver needs an eligible bot with an available harness. Verify the receiver roster using `botd bots --json` once it starts. Do not reuse production credentials.

Run the following in the sender environment with a new absolute directory path.

```sh
umask 077
mkdir -m 700 "$SENDER"
botd peer-admin init "$SENDER" --name mac --role sender
```

In the receiver environment, use a different new directory.

```sh
umask 077
mkdir -m 700 "$RECEIVER"
botd peer-admin init "$RECEIVER" --name nas --role receiver
```

Each owner records their daemon name, issuer UUID and 64-digit public key fingerprint. Exchange only the public certificates and public identity metadata. Verify all three values for both peers by a separate trusted channel. The numeric key array in identity.json contains the same 32 fingerprint bytes. Keep each .pk8 file on its own side.

## Enroll without granting access

Stop the receiving daemon first. In a Bash terminal, substitute independently verified public metadata. The file named by SENDER_CERT is a copy of the sender's public sender.der.

```bash
pair=("$RECEIVER" --receiver-name nas --receiver-issuer "$NAS_UUID" --receiver-key "$NAS_PIN"
      --sender-name mac --sender-issuer "$MAC_UUID" --sender-key "$MAC_PIN")
botd peer-admin enroll "${pair[@]}" --sender-cert "$SENDER_CERT"
```

Confirm only if both identities match. Save the printed enrollment UUID and revision. The first revision has no grants. Transfer receiver.der and transfer.token into the sender directory through a confidential authenticated channel. Set both copies to mode 0600. The raw token is reusable until revocation. Never print it or put it in command arguments. Protect the original transfer file until the owner can dispose of it securely. Partial initialization or an uncertain write requires inspection. Keep the listener stopped and do not retry by overwriting key material.

## Approve a specific path

Use [the peer profile formats](./specs/peer.md#local-receiver-profile-version-1). All JSON files are private, mode 0600. A grant contains a scope and an exclusive expiry in Unix milliseconds. Each actor binds a stable subject UUID and qualified address to the issuer's UUID. This example illustrates one grant. Replace the placeholders, including the expiry of zero, which deliberately permits nothing.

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

Put the reviewed grant in a one-element array in receiver grants.json. Run the following with the saved enrollment and current revision, then record the new revision. This replaces the entire link grant list. An empty array clears it.

```bash
botd peer-admin grants "${pair[@]}" --enrollment "$ENROLLMENT" --revision "$REVISION"
```

Prepare receiver.json and sender.json using the version 1 formats. Use each identity.json binding as the corresponding local or remote binding. Set eligible to the three actor objects. On the receiver, use the updated enrollment and revision, listen on 127.0.0.1 with a selected local port, set max_hops to 1 and supply an independent bot grant array. On the sender, use the reviewed enrollment and revision, the same endpoint in connect, and one object each for link and bot. A grant on one side cannot substitute for the other's permission.

## Deliver, review and reconcile

Start the [receiver](./server.md#receive-a-handoff-in-an-isolated-local-lab). In the sender directory prepare work.json with only title and brief. Pick and save a fresh UUID as COMMAND for this task. Run the following from a trusted sender terminal.

```sh
botd peer-send "$SENDER" "$COMMAND"
```

Review the sender, receiver, scope and text before typing `send`. Only a matching receipt confirms queueing. If interrupted, keep the entire outbox and use the same command UUID. A pending retry reviews the original work even if work.json changed. A confirmed retry reads the saved task ID without contacting the peer. Never use a new UUID to resolve an uncertain submission.

On the receiving host run `botd peer-review "$TASK"`. Preserve the review UUID. Use `botd peer-review "$TASK" --status` after a lost answer. A decision records intent only. It cannot authorize execution or tools.

To withdraw enrollment, stop the receiver and wait for exit. Use the latest reviewed revision, verify both pins again and confirm the operation. A stale version leaves the current enrollment unchanged.

```bash
botd peer-admin revoke "${pair[@]}" --enrollment "$ENROLLMENT" --revision "$REVISION"
```

The old receiver profile must now fail before listening. Revocation retains historical decisions and receipts. Do not restore old registry backups or reuse transfer files.
