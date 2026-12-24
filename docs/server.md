---
title: Run a server
description: "Run botd on your own computer or a NAS, choose a model, connect devices securely, check the event log and back up your data."
---

Put the daemon on the machine that should keep working when you close your client. On a NAS, start with the [versioned Docker guide](./docker.md). For native installs, [check your version](./install.md) first. Commands here follow current source.

## Local service

Install [PostgreSQL and botd](./install.md#what-you-need), then [set up a provider](./setup.md#connect-a-model) or [choose a harness](./harnesses.md). Install the [memory server](./install.md#install-the-memory-server) before installing the service if you use the default memory settings.

Run `botd serve` to watch a foreground server. For a service that starts at login, follow [Run the daemon](./install.md#run-the-daemon). Check `botd status` before starting another server. Look for the socket, the database and whether the memory server answers.

## Local account access

Run botd, its local clients and the memory service under the same dedicated operating system account. Keep their sockets and runtime directories private. The daemon checks the user ID on each accepted Unix connection before the hello exchange. The updated memory server library performs the same check before HTTP. A different user ID can see a closed connection even if filesystem access is possible. For containers, verify the effective user IDs inside the container and the user namespace mappings.

A bridge running as the owner has that account's local access. The default memory mode trusts the agent header from the same account. [Scoped credentials](#scoped-memory-credentials) add per-agent checks. Keep untrusted people and harnesses out of that account. Use separate profiles and separate storage for independent owners.

## Remote access

1. Choose a reachable address on a network you trust and configure [the TCP listener](./configuration.md#server). Keep PostgreSQL and the memory socket private.
2. On the server, [create a pairing invitation](./commands.md#botd-pair). Use `botd pair --role observer` for read-only access. An operator can make changes. Treat the invitation like a secret.
3. On the client, [add the host](./commands.md#botd-host). Verify the server and its certificate before trusting the connection. You can also use a configured [SSH bridge](./commands.md#botd-bridge).
4. [Review or revoke paired devices](./commands.md#botd-devices) when access changes. A tailnet provides connectivity. It does not decide a device's role.

## Sharing a contact directory

Operators and observers have broad access to the owner’s data. Use a [directory guest](./specs/wire/tcp.md#directory-guests) when a second person only needs to find selected bots. This role cannot open conversations, start tasks or use memory.

1. On the server, use `botd bots --json` and check the declarations. Choose a public or private bot with an explicit version 4 or 7 UUID. Verify the recipient independently and assign a distinct stable person UUID.
2. Set `PERSON_ID` and `BOT_ID` in the local operator shell. This example grants one hour of directory access. Repeat `--bot` to grant additional contacts.

```sh
botd pair --role guest --person "$PERSON_ID" --bot "$BOT_ID" \
  --expires-at "$(( ($(date +%s) + 3600) * 1000 ))"
```

3. Deliver the one-time invitation privately. Verify the certificate fingerprint separately. Use `botd host add` on the guest device and run `botd --host nas bots --json` if you named the host `nas`. A private contact requires its exact address through the client library. Public contacts appear in the list.
4. Check `botd devices --json` on the server. Use `botd devices revoke "$DEVICE"` for each device that should lose access. Grants follow bot UUIDs through renames. An internal bot disappears from guest lookups. Revoke the device if it should stay excluded when visibility changes again.

## Requesting one task proposal

Each proposal needs a separate grant. The server keeps the text for local review. Submitting the proposal starts no work. Use only an isolated test profile and synthetic prompts.

On the server, set `DEVICE` to the paired guest name from `botd devices --json`. Reuse the verified person UUID and bot UUID from pairing. Generate a fresh command UUID and save it for review.

```sh
COMMAND=$(uuidgen | tr '[:upper:]' '[:lower:]')
botd devices grant-proposal --command "$COMMAND" --device "$DEVICE" \
  --person "$PERSON_ID" --bot "$BOT_ID"
```

Give the guest the command and bot UUIDs privately. On the paired guest device, set those two variables and substitute the correct host alias for `nas`.

```sh
printf '%s' 'Review the test failure in the sample project' |
  botd --host nas devices propose --command "$COMMAND" --bot "$BOT_ID"
```

A lost reply can be retried with the same command, bot and exact input bytes while authorized. A different prompt needs a new grant. Only the server owner can read the full JSON record and close the slot. To review an answer, complete the optional text workflow below before revoking access. Treat the text as untrusted. Never pipe it to a shell or an agent.

```sh
botd devices read-proposal --command "$COMMAND"
# When finished, close this slot
botd devices revoke-proposal --command "$COMMAND"
```

The registry stores up to 256 slots, including expired and revoked history. Revocation closes access and preserves the original text. Each prompt must be nonblank and at most 4096 UTF-8 bytes. Only newline and tab are permitted control characters. Keep the registry private. Older daemons can discard this history when rewriting the registry. Never downgrade this test profile.

## Reviewing a text answer

This optional path uses a dedicated, stateless model endpoint. It sends one prompt with a fixed system instruction, using the `botd-loop` chat completions format. It has no bot session, project files, API key, shell, tool definitions, memory or remote provider fallback. The bot UUID determines eligibility. It does not select a standing bot’s model or instructions.

Use a trusted local OpenAI-compatible service that accepts nonstreaming HTTP/1.1 POST requests at `/v1/chat/completions` over a Unix socket. Verify the service has no outbound forwarding, independent tools, private context or unwanted logging. The daemon cannot enforce those properties inside the service. Use an isolated account and disposable test data. Keep other harnesses and untrusted processes out of this account.

1. Start the inference service first. Set `SOCKET` to its canonical absolute socket path and `MODEL` to its exact model ID. The daemon user must own the socket and its immediate directory. The directory must have mode 0700 and the socket 0600 or 0700. Configure both values at daemon startup. Omit both to leave execution disabled.

```sh
BOTD_PROPOSAL_SOCKET="$SOCKET" BOTD_PROPOSAL_MODEL="$MODEL" botd serve
```

2. Pair a guest and have them submit a proposal using the steps above. On the server’s local terminal inspect the entire record and model. Confirm only if the prompt is suitable for the service. Enter the requested command UUID with the verb shown. Press Enter alone to cancel.

```sh
botd devices run-proposal --command "$COMMAND" --model "$MODEL"
botd devices read-proposal --command "$COMMAND"
```

3. Review the answer independently. Leave it private or release the exact answer to that guest.

```sh
botd devices release-proposal --command "$COMMAND"
```

4. On the original paired device, use its pinned host. Treat the answer as untrusted text.

```sh
botd --host nas devices proposal-answer --command "$COMMAND" --bot "$BOT_ID"
```

If disconnected, inspect the record on the server. A run with no finish time has an uncertain outcome. A finished run with no answer failed. The daemon makes no automatic retries. Reconcile with the local service before issuing any fresh proposal. The daemon allows four concurrent runs, waits up to 60 seconds per request and accepts at most 8192 UTF-8 bytes of answer text. A changed socket identity requires restarting the daemon after verifying the replacement. The private registry keeps answers after revocation. Revocation cannot recall previously delivered data.

## Memory

The standalone [memd](./architecture.md#memd) program is named `botd-mem`. Run `botd-mem paths` to locate the Markdown files, priming log, search index and socket. Its own `[priming]` settings control ranking and how much context a bot gets. See [Priming](./specs/priming.md) and the [memory server settings](https://github.com/odonckers/memd#configuration).

### Scoped memory credentials

Use a memory server built with [scoped Unix credentials](./specs/memory.md#scoped-unix-credentials-version-1). Verify the exact library build first. An older server can ignore the setting and accept an agent name alone. Work in an isolated test profile until verified.

Give each bot an explicit UUID version 4 or 7 in its declaration. Verify the current IDs with `botd bots --json`. Use the [stable agent name](./specs/memory.md#stable-bot-identities-on-a-scoped-socket) in both private files. For example, a bot with ID `902aec08-443d-4f5a-9ba2-5c83de1b57f3` has agent `bot-902aec08-443d-4f5a-9ba2-5c83de1b57f3`. The CLI still accepts its ordinary name. A local operator can curate these records. Paired clients cannot.

Prepare a private server policy and a separate client file as specified in the protocol. Set each path in its service definition. For a foreground test start each program in a separate trusted terminal with the same XDG settings.

```sh
BOTD_MEM_ACCESS_FILE="$PRIVATE/policy.json" botd-mem serve
```

```sh
BOTD_MEM_SOCKET_CREDENTIALS="$PRIVATE/client.json" botd serve
```

Use `botd memory list chief` from a third terminal. Confirm the expected records. Withdraw the chief grant by atomically replacing the server policy. Check that listing now fails and that another authorized bot retains access. Repeat after restart. Keep the policy setting on every launch. Omitting it starts the single-owner mode.

Keep the ID when renaming a bot. Assign a new ID when replacing one. Never reuse an old ID to grant a replacement access. The daemon leaves historical name-based records untouched. Review any transfer of those records separately.

Keep credentials out of projects, agent environments and logs. Restrict grants to the calls each agent needs. The optional `prime_with_person` grant includes the person's memories in recall. Omit it when the person has not authorized that access. Priming will be denied. A user who can read the client credentials or memory files directly remains trusted.

## Inspect and recover

Follow [one turn through the system](./turn-lifecycle.md) to distinguish an approval wait from a failed tool call. Before upgrading, [back up the database and attachments](./backup.md) and check [what the backup leaves out](./backup.md#what-a-backup-does-not-hold). Back up memories separately with `botd-mem backup` and protect copies as private data.

## Recover a local peer decision

After losing a decision reply, run `botd peer-review <task-uuid> --status` on the receiving host. Compare the returned review UUID with the one shown when you answered. An unavailable status is inconclusive. Do not resend the answer. The record describes operator intent only and cannot start work.

If the receiving service is offline, an operator with the existing private journal can attach it for historical reads when starting the foreground server. Use the same account, profile and daemon name. Use the receiver issuer UUID and 64 hexadecimal digits of the receiver key fingerprint from the trusted enrollment record. Never take identity values from a remote request.

```sh
botd serve --peer-history "$JOURNAL_DIRECTORY" \
  --peer-issuer "$RECEIVER_UUID" --peer-key "$RECEIVER_KEY_SHA256"
```

The directory must have mode 0700 with the original `decisions.json` and no other writer. All three flags are required together. The daemon refuses a missing journal or mismatched authority. This attaches only the decision history. Normal server settings, including any configured listeners and harnesses, still apply. It does not open a peer listener or accept new peer work. The default startup leaves the journal detached.

## Receive a handoff in an isolated local lab

Use `botd serve --peer-receiver "$PROFILE"` only with a private [receiver profile](./specs/peer.md#local-receiver-profile-version-1) and an existing owner-approved enrollment. This experimental switch binds one loopback address and reports its port. It cannot be combined with `--peer-history`. Without it the peer listener stays off. Ordinary device listeners and harness settings still apply.

Before sending, check `botd bots --json` on the receiver. Verify that the recipient name and UUID match the profile and that the bot has an available harness. A bot file alone may not produce a usable bot. Keep the profile and decisions directories at mode 0700 and the JSON, certificate and key files at mode 0600.

The listener accepts one pinned sender. It queues eligible work for local review. It never executes that work. Use the returned task UUID with `botd peer-review` on the receiving host. Stop the process and wait for exit before replacing grants or certificates. To withdraw the entire enrollment while running, follow [live revocation](./peer-lab.md#revoke-a-running-receiver-enrollment). Editing the files while running does not revoke access. Do not expose this lab listener through a proxy or use a production profile. See [offline enrollment and sending](./peer-lab.md). Live policy reload remains outstanding.

## Send from a local task

Opt in with `botd serve --peer-sender DIRECTORY` after [preparing an isolated sender](./peer-lab.md#dispatch-from-an-active-task). The owner can review a handoff from an active root task with `botd peer-dispatch PARENT COMMAND` over the local socket. Keep the sender directory private and retain its outbox across restarts. This loopback lab does not enable remote execution.
