---
title: Join an existing server
description: Verify the server address, certificate fingerprint and role before pairing your device as an observer. Check which contacts you can see.
---

Contact the operator through a channel you already trust. Confirm the server name, host and port, full certificate fingerprint and intended role. This guide uses **observer** access so you can read without sending anything.

## Check the invitation

Compare the address after `botd-pair://` and the entire `fp` value with what the operator confirmed. Look for `observer` on the `role` line in the pairing instructions. The link alone doesn't tell you the role.

**Stop if anything is missing or different.** Ask the operator to [check remote access](./server.md#remote-access). Keep the single-use link, code and QR image private.

## Pair your device

On your device, run `botd host add --help`. Look for `NAME` and `URI`. If the command is missing, [check your installation](./help.md#missing-command).

Choose a new local name for the server, such as `nas`. If you already have a host called `nas`, choose another name in both commands below.

Run this block in Bash on a private machine. At the prompt, paste only the verified link without quotes and press Enter. The input stays hidden and out of shell history. The link can briefly appear in process arguments.

```bash
(
  IFS= read -rs -p 'Pairing link: ' invitation || exit 1
  printf '\n'
  botd host add nas "$invitation"
)
```

Look for `Paired with`, the expected server name, your device and `an observer`. If the name or role differs, stop using the connection and ask the operator to [revoke the device](./server.md#remote-access). If pairing failed, [check the connection](./help.md#connection) before trying another invitation.

## Check what you can see

```sh
botd --host nas bots --json
```

A successful response lists the contacts visible to your device. An empty list (`[]`) means no contacts are visible. Ask the operator which ones to expect. For help opening a conversation, [choose a client](./clients.md).
