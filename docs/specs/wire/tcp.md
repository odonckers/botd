---
title: Wire over TCP
description: "How a device reaches botd over TCP: TLS with a pinned certificate, pairing with a one-time code, device tokens and roles."
---

A front end on another machine, such as a phone, reaches a server over TCP. The [frames](./frames.md) and the [hello](./framing.md#hello) are the same as on the local socket. TCP adds TLS, a device token in the hello, and a way to get that token: pairing.

The server listens on TCP only when `[server] listen` names an address. [Configuration](../../configuration.md#server) lists it.

## TLS

Every TCP connection is TLS 1.3. The server presents a self-signed certificate that it makes the first time it listens and keeps in its data folder, readable by its owner only. It never asks the client for a certificate.

A client does not check the certificate's name, issuer or dates. It checks one thing: the certificate's **fingerprint**, the SHA-256 of its DER bytes, must equal the fingerprint it pinned when it paired. A fingerprint is written as 64 lowercase hexadecimal digits.

When the fingerprints differ, the client closes the connection before it sends its hello, so the token never reaches the other end, and tells the person to pair again.

The server makes its certificate again only when the certificate file is missing: from the key that is there, or from a new key when the key file is missing too. A fingerprint covers the certificate, not the key, so every device must pair again after either.

## The hello on TCP

Ellipses in the examples mark abbreviated values. Each line shows a separate frame payload. The client's hello carries one of two fields. A device that has paired sends `token`:

```json
{"type":"hello","protocol":1,"client":"botd-ios 0.1.0","token":"bdt_0f1e…"}
```

A device that is pairing sends `pair` instead. See [Pairing](#pairing).

The server answers nothing until the hello has authenticated, and then answers as for any connection, with the device's `role` in its hello. A first frame that is not a hello, or a hello with no `token` and no `pair`, with both, or with a token that is unknown or revoked, gets an `unauthenticated` error after a fixed delay of one second, and the connection closes. A hello whose `protocol` the server does not speak gets `version_mismatch` only when its credential is good, without using up a pairing code. Otherwise it is refused as any other. A server ignores `token` and `pair` on the local socket and on a bridge.

Before a connection has authenticated, the server bounds what it costs:

- The TLS handshake and the hello must both arrive within 10 seconds of the connection opening.
- The hello may be at most 4096 bytes. A longer one is not read.
- At most 64 TCP connections may be waiting to authenticate at once. The server closes one past that as soon as it accepts it.

A connection that breaks one of these closes with no answer.

A device token is `bdt_` followed by 64 lowercase hexadecimal digits, 32 random bytes. The server keeps only the SHA-256 of a token, never the token. A client keeps its tokens in a file readable by its owner only, and neither side writes a token to a log.

## Pairing

Pairing turns a one-time code into a device token, without a relay, and without the person comparing fingerprints by hand.

1. An operator asks the server for a code with [`create_pairing_code`](#create_pairing_code), for example with `botd pair` on the server's machine. The code works once, for five minutes.
2. The person carries the code to the new device, typed or as a QR code of the [pairing URI](#pairing-uri).
3. The device opens TLS to the server and reads the certificate's fingerprint. It sends a hello with `pair`, which holds a proof that it knows the code. It never sends the code.
4. The server computes the proof from each of its open codes and its own certificate. When one matches, it uses up that code, records the device and answers its hello with `paired`: the device's name, its token, and the server's own proof.
5. The device checks the server's proof, then saves the fingerprint and the token.

A server in the middle that presented its own certificate fails at step 4, because the device's proof covers the certificate it saw. And it cannot answer with a valid proof of its own at step 5 without the code.

```json
{"type":"hello","protocol":1,"client":"botd-ios 0.1.0","pair":{"proof":"6c1f…","name":"owens-iphone"}}
{"type":"hello","protocol":1,"server":"nas","log_id":"…","high_water":42,"role":"operator","heartbeat_ms":10000,"paired":{"device":"owens-iphone","token":"bdt_0f1e…","proof":"a93d…"}}
```

| Field | Meaning |
| --- | --- |
| `pair.proof` | The client's proof, below. |
| `pair.name` | Optional. The name the device would like, such as its host name. The server tidies it into a device name, and the label the code was made with wins over it. |
| `paired.device` | The device's name, which origins and `revoke_device` use. 1 to 64 lowercase letters, digits and `-`, unique on the server, and never `local`. |
| `paired.token` | The device token. |
| `paired.proof` | The server's proof, below. A client that finds it wrong discards the token and fails the pairing. |

A failed proof gets an `invalid_code` error after a fixed delay of one second, and the connection closes. The server counts failed proofs by source address, an IPv4 address or an IPv6 /64:

- After ten failed proofs from one source, the server refuses that source's pairing hellos, right or wrong, with `invalid_code` and the same delay, until five minutes after its first failure. Other sources, such as the person's own device, still pair.
- After 1000 failed proofs since the last code was made, from any sources, the server voids every open code, so guessing needs a new code from the person.

A code has 80 bits, so 1000 guesses find it with a chance below one in 10<sup>21</sup>.

### Proofs

A code is 16 characters of the alphabet `0123456789ABCDEFGHJKMNPQRSTVWXYZ`, shown in four groups of four joined by `-`, as `7KQ2-M9XD-4TRB-HC0W`. Before it is used, a code is **normalized**: upper-cased, with every `-` and space removed, `O` read as `0`, and `I` and `L` read as `1`. The normalized code's ASCII bytes are the key.

```
client proof = hex( HMAC-SHA256( key = code, message = "botd-pair-client:" ‖ fingerprint ) )
server proof = hex( HMAC-SHA256( key = code, message = "botd-pair-server:" ‖ fingerprint ) )
```

`fingerprint` is the 32 bytes of the SHA-256 of the certificate's DER bytes, not its hexadecimal text, and `hex` is lowercase. The client uses the certificate it saw, and the server its own.

### Pairing URI

A code travels with the server's address and fingerprint as one URI, which a QR code can carry and a person can paste:

```
botd-pair://nas.tailnet.ts.net:7443?code=7KQ2-M9XD-4TRB-HC0W&fp=3b0c…&name=nas
```

| Part | Meaning |
| --- | --- |
| host and port | Where the server listens. |
| `code` | The pairing code. |
| `fp` | Optional. The certificate's fingerprint. A client that has it refuses a server whose certificate differs, before it sends anything. |
| `name` | Optional. The server's name, which a client can offer as the name of the host it adds. |

## Roles

The code fixes the device role at pairing. Ordinary codes grant `operator` or `observer` and default to `[server] default_device_role`. A [guest](#directory-guests) requires a dedicated invitation. Observers may describe the server, subscribe to permitted views, fetch item output, read tasks, list devices, [look up contacts](./contacts.md#choose-a-bot) and send read-only memory calls. The server returns `forbidden` for requests outside their role. [Wire frames](./frames.md) says which role may send each request.

All paired devices receive `forbidden` for `query_activity` and `prune_activity`. Device pairing does not grant access to the database owner’s activity log.

What a device sends, the server records with the origin of the person the device belongs to, `via` `device`, with the device's name: `{"author":"owen@nas","via":{"type":"device","device":"owens-iphone"},"on_behalf_of":[]}`. A device runs turns on the daemon's harness accounts and inference keys, so it is for the use of that person alone.

## Managing devices

These requests travel on any connection, the local socket included.

### create_pairing_code

```json
{"type":"request","id":3,"body":{"method":"create_pairing_code","role":"observer","label":"kitchen tablet"}}
{"type":"response","id":3,"body":{"kind":"pairing_code","code":"7KQ2-M9XD-4TRB-HC0W","fingerprint":"3b0c…","addresses":["100.101.102.103:7443"],"role":"observer","expires_at":1780308301123,"notice":"…"}}
```

Makes a one-time code. `role` is `operator` or `observer`, and defaults to `[server] default_device_role`. `label`, optional, names the device that pairs with the code, tidied into a device name. The answer holds the `code`, the server's certificate `fingerprint`, the `addresses` it listens on as bound, the `role`, `expires_at` in milliseconds since the Unix epoch, and `notice`, text to show the person. For an operator code it says that the device has full control: it can change settings, run work as the daemon's user and pair other devices, on the daemon's accounts and keys, so it is for the person's own use alone, and that an observer code gives read-only access, such as for a child's tablet. For an observer code it says that the device can read and change nothing.

An operator only. It fails with `not_listening` when `[server] listen` is empty.

### list_devices

```json
{"type":"request","id":4,"body":{"method":"list_devices"}}
{"type":"response","id":4,"body":{"kind":"devices","devices":[{"device":"owens-iphone","label":"owens-iphone","member":"owen@nas","role":"operator","paired_at":1780308001123,"last_seen":1780309001123,"connections":1}]}}
```

Each paired device: its `device` name, its `label`, the `member` it belongs to, its `role`, `paired_at`, `last_seen` (absent until it first connects after pairing. The server writes it to disk at most once a minute, so after a crash it can be up to a minute old) and `connections`, how many of its connections are open now. Never a token or its hash.

An operator or an observer.

### revoke_device

```json
{"type":"request","id":5,"body":{"method":"revoke_device","device":"owens-iphone"}}
{"type":"response","id":5,"body":{"kind":"device_revoked","device":"owens-iphone","closed":1}}
```

Forgets a device and closes its open connections at once. `closed` says how many. Its token no longer authenticates, so its next hello gets `unauthenticated`. A device the server does not have fails with `no_such_device`.

An operator only.

## Client errors

A client reports two failures of its own, and stops reconnecting on either until the person pairs again:

- **Certificate changed.** The server's certificate differs from the pinned one. The client sent nothing.
- **Authentication failed.** The server answered `unauthenticated`: the device was revoked, or its token is wrong.

## Directory guests

A guest device is bound to a separate person by a one-time invitation from the local Unix operator. Use a stable, distinct version 4 or 7 person UUID. A label or a caller-supplied name never establishes the person. Deliver the invitation privately after verifying the recipient. Device possession authenticates that invitation's holder. Each device has its own credential and independent revocation.

A `guest` invitation alone permits listing and resolving contacts in the explicit bot UUID allowlist. Only a separately granted proposal permits a submission. A released answer is readable by the original submitting device. It has no observer or operator authority. A guest cannot subscribe, inspect history, send a message, run a task, use tools, access memory, pair another device or inspect the device registry. The hello has no high-water mark and uses an isolated log ID. No standing thread IDs are returned. Do not use an operator or observer invitation to share a restricted directory.

Only the dedicated guest invitation may grant this role. The owner supplies 1 to 64 distinct stable bot UUIDs and an exclusive expiry in Unix milliseconds. Access is checked upon pairing, on each connection and on each lookup. Persist the person, expiry and UUIDs alongside the token digest. Reject malformed records and expired authorizations. Device revocation invalidates active connections. Public bots in scope are listable. A private bot in scope requires an exact qualified address. Internal, missing, ambiguous, broken and name-derived bots are always absent. Renaming a bot preserves its UUID grant. Reusing its name grants no access.

## Single-use task proposals

A directory grant alone never authorizes a task proposal. The local operator may separately reserve one proposal slot for an active guest by device, verified person UUID and one currently eligible bot UUID from that device's scope. Use an independent version 4 or 7 command UUID for each slot. Deliver the UUID privately to that person. The slot expires with the device and can be revoked earlier. Keep the slot and its history after device revocation so reusing a device name or command UUID cannot revive it.

The authenticated guest may submit one bounded, nonempty prompt for that command UUID and bot UUID. Recheck current eligibility and credential on every attempt. Return only an acknowledgement. Identical retries while authorized return the same acknowledgement. Refuse a different prompt, different target, unauthorized caller or inactive slot without disclosing any stored content. Only the local operator can inspect or revoke a slot. Retain the original person, device, bot, deadline, creation, submission and revocation times for review. A revoked slot stays revoked across restart. No proposal may create an executable task, dispatch a tool, enter a standing thread or acquire memory permissions. Prompts are untrusted input.

## Reviewed text runs

An installed local worker may answer a single-use proposal as text. This requires a second, explicit local owner action after submission. The operator inspects the complete proposal and model then confirms the exact record. A grant, submission or retry alone never authorizes a model request. A separate local action releases the exact reviewed answer to the original guest device. The guest may read only the released text for its own command and bot. There is no transcript, project, tool, delegation or memory grant.

The daemon must have a dedicated text worker. Pass only a fixed system instruction, approved model and proposal text to a trusted local inference socket. No profiles, standing history, project instructions, tools, keys or redirects. No automatic retries. Refuse an inactive slot, an ineligible bot, an unexpected model or a different reviewed record. Persist the model, start time and claim before inference. An interrupted claim is never dispatched again. The operator can inspect the record after disconnect or restart. A failed or uncertain run requires a fresh proposal if another attempt is needed.

Recheck authority during processing and before storing or releasing the result. Withdrawal prevents future delivery. It cannot retract bytes already received by the inference server or guest. Retain submitted and reviewed history for the local owner. Treat all output as untrusted. The owner must verify that the inference service itself is isolated, local and suitable for this data.

Before writing a queued answer, the server rechecks the guest connection, command, bot eligibility, active grant and exact released answer. A failed check yields a denial or a closed connection. Revocation cannot recall a write already in progress.

On Unix the registry writer syncs both the replacement file and the directory containing the renamed entry before acknowledging a change or dispatching inference. If the rename succeeded but directory sync failed, retain the replacement in memory and fail closed on uncertain persistence.

While persistence is uncertain the daemon disables registry operations and disconnects enrolled devices. Reopening requires a successful directory sync and registry validation. Inspect the stored state before taking any new action.

The worker requires the response model identifier to match the configured identifier exactly. This consistency check relies on the trusted endpoint to identify its weights truthfully. Debug formatting of a released answer must omit its text.
