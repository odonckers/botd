---
title: Admission for work between two daemons
description: "How two botd daemons authenticate a direct connection, authorize a task handoff, record a receipt and recover interrupted work."
---

This draft defines direct work between two daemons. Follow the [local handoff guide](../peer-lab.md) to queue one request for review. Local operators use [Wire review commands](./wire/frames.md#local-peer-task-review). Daemons exchange the work itself over [peer TLS](#peer-tls-v1).

An operator device token, an address in a command and a directory listing grant no peer authority.

| Boundary | Sender | Receiver |
| --- | --- | --- |
| [Admission](#admission-v1) | Derive the actor path from authenticated records. | Resolve the path and check current grants independently. |
| [Request](#handoff-request-v1) | Keep the command UUID and exact bytes. | Reject an invalid envelope before exposing work. |
| [Commit](#receiver-transaction-v1) | Treat a completed write as uncertain. | Commit the task and duplicate protection together. |
| [Acceptance](#acceptance-reply-v1) | Verify the command, task and digest before recording acceptance. | Recheck authority before replying. Acceptance grants no execution rights. |
| [Result](#returning-a-reviewed-summary-over-tls) | Match the reviewed result to its original parent. | Release only the separately authorized summary. |

## Identity

Keep the human-readable address and bind it to a stable principal. A principal has an issuing authority UUID and either a person UUID or the existing bot UUID. The issuing authority belongs to a logical daemon. Its identity survives an authorized machine move, model switch or harness change. A restored copy gains no link by claiming the same UUID. Bind the current daemon name to its verified pinned key and the enrolled authority. Look up each address against those records. A changed key requires a new owner decision.

## Admission v1

Evaluate each side separately before sending and again before accepting. Use the current local link and bot policy, including the current membership decisions. Authentication, profile eligibility and resource checks are prerequisites. This first check covers only a person and a sequence of bots at the initiating daemon reaching one bot on the other side. Deny third-party relays until their origins can be independently verified. Never reconstruct authority from the shortened chain of a display origin.

Each side keeps a current directory of eligible actors for this route. Require a unique match in both directions between each address and principal. Omit internal recipients from the eligible directory. An absent or ambiguous entry denies the request even if grants still exist.

The sending daemon derives the full path from authenticated records. The receiving daemon resolves it against the authenticated peer and its own grants. The first actor is a person. At least one bot follows, ending with the immediate sender. No principal or address repeats. Count the receiving bot in the maximum chain length. The hop count after delivery equals the number of sending-side bots. Enforce the configured limit independently on each side.

Require an exact, current grant for the person, every intervening bot in order, target bot and action. Each side has independent link and bot grants. No wildcard or fallback to owner. Bind queued work to the local policy revision and invalidate it when that revision changes. Each grant expires at an exclusive deadline. Evaluate against a trusted clock and current policy snapshot. A policy revision is local and never supplied by the other daemon. The checks do not replace restrictions on internal contacts.

Only new messages, handoffs and escalations are eligible for delivery. The receiver-only `StartWorker` and `ReturnResult` actions cannot be sent as frames. Replies and results require separate correlation to accepted work. Never forward memory, logs, decisions, tokens or configuration. Record each denial locally with its reason. Expose a generic refusal to the sender. An allow is valid only at the current boundary for the evaluated operation. Check it again at commit and before disclosing a replay result. Apply the [receiver transaction](#receiver-transaction-v1) for durable delivery, audit and duplicate handling.

## Inbound registry v1

The receiver stores inbound credentials separately from paired devices. It requires a stable owner-only directory on local storage. One writer holds the directory lock. The files are local state, never peer input. A missing links.json starts with no peers. Refuse an unreadable, shared, linked, malformed or unknown-version registry and refuse a registry bound to another local authority. Protect the parent directory against replacement. Backup restoration can roll back revocations. Revoke and re-enroll before serving traffic from an old backup.

Only the owner-controlled enrollment path may add or remove a binding. Supply the already verified remote authority and return a fresh random 32-byte token once, over a separate authenticated channel. Store only its SHA-256 digest. Never accept an address, a device credential or an unverified key as a peer. Names, authority IDs and key pins must each be unique. Reject replacement in place. Remove the exact old binding before enrolling a new one. A successful change requires a synced replacement file and a synced directory. An uncertain write disables the current handle.

A session binds the verified remote and local authorities to one enrollment. Restart invalidates in-memory sessions. A valid stored credential can authenticate again after restart. Revoke and re-enroll invalidates both the old token and old sessions. Recheck the session and exact route before every operation while holding the registry guard. Link enrollment conveys zero grants. Bind each local policy snapshot and queued operation to the enrollment UUID as well as its local policy revision. Re-enrollment starts without grants even if the authority and revision number are identical. A failed revocation is not durable. Keep the link offline until a successful revoke is verified after reopening. Enrolling a link starts no listener and dispatches no command.

## Durable inbound grants

Registry format 2 binds an owner-maintained list of exact grants to each enrollment. Records from format 1 can be opened with an empty list at revision 1. Upgrade on the next successful write. A format 1 record cannot contain grants. A format 2 record must include its grant state. Reject unrecognized formats, fields, invalid paths and repeated scopes. The registry remains local. Never decode a peer frame as a grant, policy or validated identity.

Only an owner-authorized caller may replace a peer's entire grant list. Require the expected enrollment UUID and revision, increment the revision without wrapping and sync the replacement before acknowledging. Clearing the list also advances the revision. Removing a link also requires the reviewed enrollment UUID and revision. A stale administrative request must not change a later enrollment. New enrollments always start at revision 1 with no grants. The version identifies the local enrollment and grant snapshot, not the owner or sender.

The stored list sets an upper bound. Check it alongside fresh local link rules, bot grants, membership, current contact restrictions and hop limits. Require the local enrollment and revision on the queued operation and the live policy to match the current record. A stored grant expires at its exclusive deadline even if a live rule lasts longer. A restart with an intact registry retains the grants and revision. Reauthorize every retry. After an uncertain write, keep the link offline until the owner verifies the intended policy on disk.


Use a distinct local policy generation UUID for live membership, bot and contact rules. The service must mint a fresh generation at startup and on every change, including a change back to the same rules. Capture it with each queued operation. Deny a missing or different generation and reconcile the original operation before reauthorizing. A saved grant revision alone cannot prove the live rules are unchanged.

The input and canonical representation of a registry must each fit within 1 MiB. Check the upgraded size before accepting an old file. An oversized upgrade must stay offline until the owner can recover it. It must not authenticate peers while unable to persist removal.

## Peer TLS v1

Use a dedicated pairwise TLS 1.3 connection with mandatory mutual certificate authentication and ALPN `botd-peer/1`. This transport takes an explicitly connected socket and one previously enrolled peer per endpoint. It opens no listener and discovers no hosts. It is separate from the client and device protocol. Use separate peer key pairs and certificates. Both sides must already possess the other side's trusted certificate, authority UUID, logical daemon name and SHA-256 digest of its DER subject public key information. Do not learn these values from the connection.

Use the enrolled certificate as the sole trust anchor for the other side. Verify possession, validity, usage and the leaf public-key pin on both ends. The receiving daemon's certificate must also cover its enrolled daemon name as a DNS subject alternative name. This first transport requires DNS-compatible receiving names. The route address may differ. No early data or session resumption. Reject a missing protocol selection. Bound the entire handshake, including authentication, to ten seconds.

Before sending any credential, exchange fixed identity records inside TLS. Each endpoint writes its own issuer UUID as 16 bytes in network order, one unsigned byte for the daemon name length and 64 bytes for the ASCII name padded on the right with zeroes. Compare all 81 bytes against the expected peer. The receiver must be bound to the registry's local authority. The sender then writes its 32-byte inbound credential for this receiver. Only after the receiver verifies the credential against the authenticated peer does it send a single byte of value 1. Close on failure. Never echo a token or include it in an error. The acknowledgment reports authentication at the instant of credential verification. The receiver rechecks enrollment after flushing it. A concurrent revoke can close an acknowledged connection. Registry contention shares the handshake deadline. A successful handshake establishes a session, granting no access by itself. Check the current session and policy before accepting each operation. After a revoke, refuse new handshakes and reject old sessions at admission.

For listener requirements see [Opt-in receiver lifecycle](#opt-in-receiver-lifecycle).

## Handoff request v1

After successful peer authentication, one connection carries at most one handoff request. Write an unsigned big-endian 32-bit length followed by exactly that many bytes of UTF-8 JSON. Reject zero or more than 131072 bytes before allocating the body. Allow ten seconds for the frame after authentication. The write-only API closes after one request. The acknowledged API permits one acceptance on the same authenticated connection. Close on any error. A completed local write does not prove acceptance. Never automatically generate a new command ID after an uncertain result.

The object has exactly these fields. Reject unknown fields, duplicate fields and unsupported versions. UUIDs are strings. No ID may be nil.

- `version` is the number 1 and `kind` is the string `handoff`.
- `command` is the original command UUID. Namespace it under the authenticated sending authority.
- `person`, each member of the ordered `bots` array and `recipient` each contain only `id` and `address`. The address has the existing name@daemon format. The sender vouches only for its own person and bots. The authenticated connection supplies the two issuing authorities. The recipient resolves the claims against its own eligible directory and exact grants. No wire field supplies an authenticated principal, enrollment, generation, grant, deadline or clock.
- `hops` is the unsigned count after delivery and must equal the number of sending bots. Enforce the direct admission path and hop bounds above.
- `work` contains `title`, `brief` and an optional `parent` task UUID on the sending daemon. Absent or null means no parent. The title and brief must contain non-whitespace text and no NUL. Limits are 120 and 20000 Unicode scalar values respectively. No other task fields are accepted.

The sending service holds current policy through the write, checks the exact destination, and evaluates the original queue context again using local time after authentication. The receiver captures the local live policy generation before the handshake and snapshots its own enrollment and grant revision before reading the frame. Reject admission if any of these values change. Pending data is untrusted and opaque. Evaluate the receiver's current policy and local time immediately under the registry guard before exposing the brief. Never queue a pending frame across a policy reload. A successful check returns an operation key and the locally matched scope. Durable acceptance must still recheck authorization, compare the complete immutable request for duplicates and commit the task and deduplication record together.

## Receiver transaction v1

The PostgreSQL schema 5 migration adds permanent peer receipts. Only the store writer accesses this table. The key is the authenticated sender authority UUID and its command UUID. Derive local command and task UUIDs separately with UUID v5 over those two UUIDs in network byte order. The namespaces are 626f7464-7065-6572-8000-000000000001 for commands and 626f7464-7065-6572-8000-000000000002 for tasks. These IDs provide stable names only. They never convey access.

The caller holds current authorization through commit and rechecks it before disclosing any prior result. The canonical version 1 request was a JSON array of version, resolved scope, optional remote parent task, title and brief. Version 2 writes the same fields with version 2 and appends an object containing sender_key, receiver_key (the two pinned 32-byte fingerprints), enrollment (the receiver's enrollment UUID) and revision (the receiver's nonzero grant revision). Derive every binding field from the authenticated receiver context. Never accept it from the wire. Reject missing or invalid bindings on new writes. Compare all fields on retry. Replacing an enrollment or changing its grant revision, even to restore identical grants, cannot reclaim a prior outcome. Preserve the original namespace to prevent a second submission. Read version 1 only for historical attribution. It cannot authorize replay, disclosure or dispatch. Live generations rotate on restart and are checked separately. The scope includes the full ordered path, source person, receiving bot, qualified identities, addresses and action. The only permitted hop count is the length of that path in bots. Preserve the remote parent in this record only. Do not interpret a remote UUID as a local parent or local return address.

Serialize writers on the existing database write lock. Compare immutable content before taking the normal command receipt shortcut. A different request under the same key is a conflict even if the stream matches. A pre-existing unrelated local command cannot become a peer receipt. A fresh successful submission must commit the peer record, local receipt, task event, read model and supplied effects in one transaction. A retry returns the original outcome and queues no additional work. Failed admission and invalid batches create no peer receipt.

This storage interface records a local receiver daemon acting for the verified remote person and ordered sender bots. The qualified remote origin is retained in the peer receipt. Full link attribution in the event vocabulary, carrying the hop count into subsequent work, policy enforcement at the engine boundary and outcome routing must be integrated before executing incoming tasks.

### Recovering the source of a peer task

An engine recovering peer work supplies the local submission command, bot and task from its durable records. Resolve all three in one store snapshot. Check the canonical request version, derived identifiers, receiving bot, command receipt, submitted task event and recorded acting chain before returning the source. A missing, malformed or contradictory mapping stops recovery. Never fall back to a local handoff.

Recover the original delivery, resolved scope, remote parent and incoming hop count. The remote parent belongs to the sending issuer. The incoming count is the number of bots in the validated path. This evidence conveys no permission to execute or return results. Authenticate the route and apply current policy separately. Keep task content out of the returned routing information.

### Authorization while waiting for a write

Release the initial admission guard before queueing a write. The store takes its PostgreSQL writer lock first. Only then may the writer acquire the current enrollment and policy guard. A busy or unavailable guard must deny the operation without waiting for another store job. Never hold a service guard while waiting for a store job or network I/O.

Under that guard, check the original authenticated request against current grants, actor bindings, policy generation and time before consulting a receipt. Compare the resolved delivery, complete scope and work to the queued request. Repeat the check with fresh time immediately before committing a new task or returning a duplicate. Failure rolls back all staged writes. Keep the guard through transaction completion. Check current authorization again before any external disclosure. Local audit records may distinguish reasons for denial. A peer must not learn whether a refused command already exists.

### Local execution boundary

For each stored bot submission, match the local command to its private receipt when loading the bot stream. Restore the local submission command and the incoming hop count on the task. Keep these tasks out of local inbox delivery, standing thread reconstruction, ordinary worker creation and local task decisions. A receiver daemon acting for remote addresses without a matching receipt is an inconsistent submission. Fail the load instead of treating the work as local.

The private receipt is the source of routing information. A rebuilt task with a command and hop count still needs a verified source and live permissions before execution. Until an authorized peer dispatch path exists, leave these tasks queued. A generic local inbox effect cannot activate them. Do not use a local bot ID to return their outcomes.

A queued turn can survive a stop between inbox delivery and turn start. Before starting it, check the carried task and the worker role against the loaded bot. Cancel a restricted turn and drop its carried item without invoking a harness. During replay a subtask inherits the peer restriction and incoming count. Removing the receiving bot closes every open task tree, including those excluded from local execution, so revival cannot reopen earlier work.

### Ordinary thread subscriptions

Once a thread carries work for a remote actor or refers to a peer task, withhold the whole thread from ordinary subscribers. Apply this rule before publishing the triggering event, shell updates or notifications. Drop existing thread subscriptions using the resync signal and refuse new snapshots and cursor resumes with `forbidden`. Withhold output bodies and live deltas. Refuse ordinary turn inspection and commands for the restricted thread. Keep earlier unrelated subscriptions working. Reconstruct the restriction from the log before serving clients after restart. A later local event does not reset the restriction. This conservative rule stays in force until a separate authorized peer history path exists.

### Local memory and recovered work

The local turn runner must check the complete acting chain even when a queued turn has no task ID. A remote actor anywhere in that chain requires a separately authorized execution path. Cancel the turn before gathering the bot's soul, priming memory or starting a harness.

Before retrying a memory write, check both its stored origin and the original queued turn. Check the carried task and worker role too. A restricted write must leave no episode in local memory. Record the denial without the prompt or reply, settle the pending effect and let unrelated local work continue. These checks do not grant any caller access to a remote mind.

The same restriction applies to plain sessions opened by a bot. A later foreign message makes the entire session unavailable through the list, read, message and stop tools, including to its opener and managers. Check the history in the same database snapshot as the read. Cancellation preserves the original message for the log, so a cancelled turn still counts. Use the existing missing-session refusal and audit path.

### Unknown origin formats

Only an absent database origin (SQL NULL) on a legacy row permits the legacy owner fallback. A present origin that cannot be decoded, including JSON null, is never evidence that the owner requested work. Keep such effects pending without attempting them or counting them as handed on. Identify the affected command in a local warning without copying its payload. Continue processing other effects. Fail closed on unreadable event origins during acting-chain lookup, while allowing historical event replay for inspection. Recovery requires a daemon that understands the recorded origin.

An escaped NUL anywhere in a stored prompt must not hide the queued turn's identity. Match the event's UUID independently of this text and preserve the original event bytes.

A missing source event does not establish legacy authority. Keep recovered memory writes pending if their original queued event is absent or unreadable. A route understood only by a newer daemon and a chain that violates the origin constructor rules are unreadable for execution, even if the event remains readable for inspection.

### Held tool calls

A local tool release must verify the original tool request, the human answer and the queued release before executing the call. The request must come from the current bot on this daemon and carry only local actors. The answer must be attributed to the local owner through a device. The queued effect must represent that owner through the local daemon. A remote daemon, another tool or the harness cannot supply a human approval. Deny an unverifiable approval without delivering its arguments. Record a refusal without including the request or answer text. Check again on recovery and apply the bot's current access and target visibility.

Reject non-owner and non-device answers at command admission before recording a decision. Preserve the existing paired-device role checks at the server. The engine check establishes owner and device provenance only. It does not substitute for live device authorization or permit a peer to approve on behalf of a local user.

When a bot's standing thread is replaced, carry the original tool request origin onto the replacement approval. Never substitute the active turn's actor chain. Only the same local bot with currently sufficient permissions can execute it.

### Authenticated handoff to durable queue

A receiver can submit a single authenticated pending frame to the engine. The caller supplies the live link registry and receiving policy. No public listener, remote acknowledgement or execution authority is implied. The local result is a stable task ID and a duplicate flag. Keep errors local.

Resolve the frame under nonblocking guards, drop them and enqueue the owned request on the engine's database writer. Acquire live guards again after the database writer lock. Hold the directory, registry and policy through commit, rejecting contention or any change to the bot directory snapshot. Confirm a non-internal recipient on this daemon with the configured ID and name. Resolve the original frame under current policy and time at both storage checks. Require the exact delivery, scope, parent, title and brief.

Record a fresh task without local delivery effects. Publish its committed batch once to trusted engine readers from the writer, retaining the original qualified acting chain. The shell and local runner continue to withhold it. Replays return the prior result without a second publication. A cancelled waiter cannot undo a committed submission.

Apply both the live directory's hop limit and the link's limit. Deny ambiguous IDs, ambiguous names and recipients retained only because a configuration file could not be read. A previous private declaration cannot replace current evidence of permission.


### Acceptance reply v1

The acknowledged path keeps the authenticated TLS connection with the original frame through commit. The server may return one 68-byte acceptance after a durable fresh or duplicate submission. Recheck the same live directory, link, policy generation, expiry and exact request immediately before releasing the reply. Drop the guards before waiting for network I/O. Never move a prepared acceptance onto another connection. If authorization fails, close without an application reply. Do not disclose denial reasons, receipt existence, titles, prompts or a duplicate flag.

Use the following byte layout, with UUIDs in network byte order.

| Offset | Size | Value |
| --- | --- | --- |
| 0 | 4 | ASCII `BDA1` |
| 4 | 16 | Original sender command UUID |
| 20 | 16 | Receiver task UUID derived by Receiver transaction v1 |
| 36 | 32 | SHA-256 of the exact JSON request bytes, excluding the length prefix |

Require an exact match, followed by TLS close notification. Authentication is supplied by the existing mutually authenticated TLS session. The digest correlates the payload. Enforce a ten-second deadline for the entire reply including close. An absent, truncated, trailing, malformed or mismatched reply leaves the sender uncertain. The sender must retain the original immutable request and command for reconciliation. Never infer execution or permission to retrieve results from acceptance.

### Sender journal v1

Before dispatch, persist the owner-approved command, both authority bindings, enrollment, policy revision and generation, exact scope, hops and work. Keep link credentials outside the journal. Lock a separate owner-only directory for the handle lifetime. Atomically replace outbox.json and sync file and directory. Reserve room for confirmations within 16 MiB and refuse new entries when full. Keep confirmed entries to prevent command reuse.

Every reopen disables dispatch. An owner must review the original content and explicitly reauthorize pending work under a fresh local generation with the same enrollment, route and actors. Recheck current access and time at dispatch. No automatic retry. Persist the matching task ID before reporting acceptance. On uncertain storage failure or cancellation during replacement, refuse reads and writes until reopen and reconciliation. A cached confirmation is local history and confers no remote access.

### Reviewing queued work

A trusted receiver can compare a fresh authenticated handoff to a previously queued task before presenting it for local owner review. Never create a task on this path. Check the directory, target, hop limit and current grants before lookup. Load the bot and validate the private source, task, original submission, binding, scope, parent, text and hop count. Require queued state with no project, worker or outcome. Refuse legacy attribution without a binding. Check the same live directory, policy generation, registry and engine again after lookup and immediately before showing the review. Record success or refusal locally without logging the prompt or returning a reply.

A review is a snapshot. It authorizes neither dispatch nor release of results. The owner-facing service must authenticate its local operator. A subsequent execution boundary must require a separate explicit decision for the exact work and revalidate live permissions and queue state at the point of use.

### Local operator decisions

The receiving server may attach one owner-private decision journal before serving. Keep the default disabled. A trusted integration stages only freshly verified queued work for at most five minutes, with at most 128 staged tasks. A review challenge belongs to one connection and one staged request. Recheck the local origin, original engine, queue, route, receipt and authority before returning text and before recording a decision. Consume the challenge on an answer attempt. Concurrent answers cannot change an existing decision.

Record one final intent per task in a dedicated private directory. Store the decision, time, operator address, review UUID, receiver binding, sender and task IDs, scope, remote parent and SHA-256 of the compact JSON title and brief array. Keep prompts, tokens and private keys out of the journal. Refuse new decisions beyond 16 MiB. Sync the replacement and directory before confirming. A storage failure requires reopen. The record is a local audit fact. A separately authorized execution path must never treat it as a reusable capability.

Prepare and sync journal bytes before taking the final approval guards. Revalidate live authority and the deadline at atomic replacement. Release the guards before directory sync. A failure during persistence may leave a recorded answer. Treat that outcome as unknown and reconcile locally. Expired staged reviews must release their registry handles even while idle. Before replacing a live registry or policy object, invalidate staged reviews and rotate the generation under the old policy lock. Stop accepting frames under the old authority.

### Historical decision lookup

Retain the original operator's access to their recorded local decision by full task ID. Verify the server-derived local origin and match the recorded owner. Do not consult a live peer, require a staged task, or use the answer as execution authority. A missing, inaccessible or uncertain record must never be translated into a negative decision. Never automatically resend a decision after losing the original reply.

### Matching approved work before a separate local review

A trusted local receiver can compare an authenticated queue review with a specific affirmative decision. Require the original authenticated local owner, the exact task and review IDs, a healthy writable journal, the original receiver binding and the complete sender, command, scope, parent and work digest. Recheck the current directory, enrollment, grants and durable queue against the same engine with a two-second read deadline. Revalidate live authority after matching. Fail closed on any mismatch or uncertainty, including a historical journal. Log the outcome locally without work content.

This comparison consumes the supplied queue review and returns no task content, permission or reply to the peer. It cannot create a task, change an answer or start a worker. A later operation still requires independent authorization and fresh checks at the point of use.

### Staging an acknowledged delivery

When a trusted receiver explicitly asks to stage an incoming handoff, authenticate the registry against the journal's local authority before committing. Use the same authenticated frame to perform a fresh read of the durable queue after the writer completes. Revalidate both the frame and current permissions. The resulting local review does not own a socket and cannot reply. Keep the authenticated reply single-use on the original stream.

Limit the post-commit wait for queue verification to two seconds. Treat a timeout as locally unavailable. A late read cannot stage work. Log early admission refusals locally without task content.

A staging failure cannot undo the committed submission. The local service receives two distinct results. The sender can receive only the ordinary acceptance after the live disclosure check, even if a prior decision prevents staging again. Never transmit the local decision, whether the operator has reviewed the work, or any staging error. A history-only service refuses admission before the writer. No automatic execution or prompting follows staging.

### Opt-in receiver lifecycle

A trusted host may attach one loopback-only listener to one pre-enrolled sender and a live receiver policy. The service starts without a listener. Do not discover or enroll a sender from an incoming request. Require the sender and local authority to match the route, the registry and the journal before binding. Refuse history-only journals. Bind to a specific loopback IP, never a wildcard. This interface must not change ordinary device pairing or give a peer operator privileges.

Limit the listener to 16 concurrent handlers. Report staging locally before attempting a reply. Local diagnostics for connection refusals, admission outcomes, staged task IDs and interrupted replies must exclude peer content. Use a bounded reporting queue. Diagnostics may be dropped under pressure and cannot replace the durable receipt or decision journal. Keep handshakes independent. Accept one authenticated handoff per connection. Revalidate the live authority at receipt and at disclosure, and keep staging failures local. Stop accepting and retire the listener generation on shutdown. A disconnected sender may need to reconcile a committed receipt. Neither shutdown nor a replay authorizes execution.

### Local receiver profile version 1

The operator may start the foreground daemon with `botd serve --peer-receiver DIRECTORY`. This option excludes historical attachment. The receiver profile is an owner-authored startup snapshot. Stop and join the daemon before replacing the profile, enrollment or policy. A file edit alone is not revocation. Do not infer a route, actor or grant from the network.

In a private owner directory, use an existing registry `links.json`, a private `decisions/` directory, a DER receiver leaf `receiver.der`, its PKCS#8 DER key `receiver.pk8`, a DER sender leaf `sender.der` and `receiver.json`. The JSON object has the following required fields.

| Field | Value |
| --- | --- |
| version | Integer 1 |
| listen | Loopback IP and TCP port, with zero selecting an available port |
| local, sender | Each contains issuer UUID, daemon name as name, and key as 32 public key fingerprint bytes |
| enrollment, revision | Exact receiver registry enrollment UUID and positive grant revision for this sender |
| max_hops | Local hop limit |
| eligible | Array of explicitly eligible actors |
| bot | Array of exact bot grants with expiry |

Use the registry's actor and grant encoding. The registry supplies independent link grants. Generate a fresh policy generation at startup. Do not write tokens or keys into the profile JSON. Reject invalid profiles before serving. The listener must stop before engine shutdown. A listener failure must also stop the service.

### Local grant fields

Use these case-sensitive fields in local grant files. [Handoff requests](#handoff-request-v1) use a different actor representation.

| Field | JSON value |
| --- | --- |
| `scope.person` | Actor with a person subject |
| `scope.bots` | Ordered array of bot actors, immediate sender last |
| `scope.recipient` | Receiving bot actor |
| `scope.action` | Case-sensitive action label |
| `expires` | Exclusive expiry in Unix milliseconds |

The policy labels are `Message`, `HandOff`, `Escalate`, `StartWorker`, `ReturnResult` and `AcceptResult`. Use `HandOff` for the local handoff grant and `handoff` for the frame’s `kind`. The original sender needs a separate [result permission](#preparing-for-a-reviewed-result) to accept a summary.

An actor contains `address` (qualified as `name@daemon`) and `principal`. The principal contains `issuer` (daemon UUID) and `subject`, either `{"Person":"<uuid>"}` or `{"Bot":"<uuid>"}`. See the [grant example](../peer-lab.md#approve-a-specific-path).

### Offline peer administration

The local owner may initialize a new identity in an empty private directory with `botd peer-admin init`. Use separate directories on the sender and receiver. Each stores a version-independent identity binding in identity.json, a role-specific DER certificate and PKCS#8 key, and a private outbox or decisions directory. Independently authenticate both complete names, issuer UUIDs and SHA-256 public key pins before enrollment. Never infer identity from a transferred certificate alone.

On the stopped receiver, `peer-admin enroll` requires the reviewed bindings and the pinned sender certificate. A new registry record has zero grants. Deliver only the receiver certificate and one-time transfer.token file to the sender using an independently authenticated confidential channel. The token file contains exactly 32 bytes. The token is a reusable credential until revocation. Never include it in a command line, diagnostic, policy or journal. If credential publication is uncertain, keep the link offline and revoke the exact enrollment before replacing it.

The receiver owner may use `peer-admin grants` with a private grants.json containing a JSON array of exact grants. Show the entire replacement before applying it. An empty list clears all grants. Both replacement and `peer-admin revoke` require current enrollment UUID and revision and explicit terminal confirmation. Reject stale changes. Changing a grant requires updating the receiver profile revision before restart. No administrative operation contacts a peer.

### Manual sender profile version 1

Use a locked 0700 directory with sender identity, sender.der, sender.pk8, receiver.der, transfer.token, a private outbox directory and two 0600 JSON objects. The local owner writes sender.json containing version 1, connect (a specific nonzero loopback socket), local and receiver bindings, enrollment UUID, positive revision, eligible actors, one exact link grant and one matching bot grant. Use the same grant encoding as the receiver. A manual dispatch can represent only the local owner delegating through one explicitly identified local non-internal bot. There is no synthetic parent or forwarded chain. The local operator must review the exact scope, authorities, command and content. Work is a private work.json containing title and brief. The command UUID is supplied separately.

Use `botd peer-send` for one reviewed attempt. Never dial before durable local authorization. A previously confirmed command returns only its local receipt, without dialing. A pending command takes its request from the journal and requires renewed owner approval under current policy. Verify the local bot at approval and resolve the current time at dispatch. No automatic retry, owner execution or transfer of local sessions is permitted.

### Daemon-bound sender

The owner may opt into one sender profile with `botd serve --peer-sender DIRECTORY`. Bind the profile to its local authority. A local operator may review one child handoff from an active root task using `botd peer-dispatch PARENT COMMAND`. Pin the sending bot to the parent's current UUID and address. Require direct durable local owner attribution. Never treat an inbound task, a forwarded origin, an indirect task or an ended task as an eligible parent. Check the live directory and hop limit independently of the file profile. An outbound task retains its parent UUID as correlation only. A sender command cannot be reused for a different parent or for standalone dispatch.

Require an exact match with the reviewed profile and request before persisting the operation. Check the parent again after TLS authentication immediately before the application write. Revocation cannot recall bytes already released. No grant to execute, follow a result, access memory or delegate further is implied.

### Preparing for a reviewed result

Version 1 senders queue work only. For a parent-bound dispatch the owner may instead set version 2 in sender.json and add a required `result` object. It contains the independently verified receiver `enrollment` UUID and positive `revision`, and separate `link` and `bot` grants. Both must authorize `AcceptResult` for exactly the same person, bot chain and recipient as the ordinary `HandOff` grants. Require both pairs to be live. Reject this profile for standalone sends. Neither profile version accepts fields from the other version.

Present both sides' enrollment and revision and the limited result permission in the local review. Bind the entire profile to the one-use confirmation. Record the receiver version on the original outbox entry before connecting. A pending retry must retain the original mode, receiver version and, for a result, sender enrollment and revision. A receipt or refresh request cannot opt into results retroactively. This prepares the outbox only. No worker starts and no result is requested, displayed or stored by dispatch.

## Live receiver revocation

A trusted operator may use `botd peer-revoke` on the receiver's local Unix socket. Require the independently verified names, issuer UUIDs and key fingerprints of both authorities, the exact enrollment UUID and the current grant revision. Confirm on a trusted terminal. The connected daemon must already hold the active receiver profile. Never start a daemon automatically or fall back to offline administration.

Serialize removal with authorization checks on the receiver registry. A successful reply means the enrollment and all its link grants have been durably removed. Later attempts to stage, review, decide or deliver using the old enrollment must fail, including previously issued prompts. An already committed receipt or decision remains history. A reply already authorized before revocation can arrive later. After an uncertain result keep the receiver isolated until verified. To resume delivery, stop the receiver and enroll again with a fresh credential and explicit grants.

## Recovering an expired review

A confirmed sender receipt survives a lost staging opportunity. Ordinary reconciliation remains local. To request another review of the same queued work, the local owner can explicitly run `botd peer-dispatch PARENT COMMAND --restage TASK`. Require a matching confirmed entry in the original outbox, including recipient authority, enrollment, scope, original parent, hop count and receiver task. Require the current revision to be at least the recorded revision. Review the saved text under the same connection, live parent and authority checks as a new dispatch. A fresh explicit confirmation is required for each attempt. The original receipt and outbox must stay unchanged.

Use the existing authenticated TLS channel and bounded v1 handoff frame with the distinct kind `review`. This kind is exclusively for a fresh check against the receiver's durable queue. It must never enter admission or create a submission, even if the receipt is missing. Older receivers reject the unknown kind. Recheck all receiver authority and exact work, verify the existing task within the same two-second review deadline, and apply normal staging capacity, expiry and journal rules. Repeated requests cannot extend a live review or reopen a final decision. The receiver sends no application response. A successful local write proves only that the attempt was sent. Check availability and decisions at the receiver. No automatic retry, execution or result access follows.

## Starting one isolated receiver worker

The server library may hand a verified, parent-bound assignment to one trusted local worker adapter. This is opt-in. The normal listener and the local review command still only queue work and record intent. No remote frame requests a start. A review-only frame cannot enter this path.

1. Require a newly authenticated handoff matching the immutable queued request. Check the original handoff grant and a separate `StartWorker` grant in the inbound registry, local link policy and bot policy. Use the same person, ordered bot chain, recipient, revision, enrollment, generation and hop count for both. Include both grants before submission. Adding a grant later changes the revision and invalidates the original work.
2. Verify the exact affirmative review, task and original local owner. Use only the original running engine and writable decision journal. Present the untrusted title, brief, actors, parent, recipient and a fresh local start UUID for a separate explicit owner confirmation. It expires after five minutes or on journal close. Never use the review UUID as that confirmation.
3. Commit one start reservation before invoking the worker. Extend the existing private decision entry with an optional `start` object containing a unique `id` and Unix millisecond `at`. Older entries omit this field. Older readers that encounter the new field refuse the journal. Revalidate live permissions and expiry at replacement. Sync the directory before releasing the single-use start. A reserved ID means that work might have started. It does not certify success. Never dispatch it again after a crash, lost response or failed start.
4. Refresh the durable queue and check both grants, the original authenticated owner, journal, engine and deadline again immediately before calling the adapter. Require current access before reading the assignment and at each later operation. Keep the remote task, parent, command and original actor chain intact. A worker may not use the receiving bot's local credentials, inbox, project, memory or tools. Each such capability and all result disclosure require independent authorization. Recheck the live grants before returning even a local result. Withhold the result on withdrawal. An already started action cannot be recalled. The adapter must enforce isolation and cancellation at its own operation boundaries. No worker output is sent to the peer by this interface.

### While the receiver is serving requests

A trusted local service can take a worker handle from the receiver before running it. The handle works only while that listener is running. It cannot keep the listener alive. The service supplies a separate, connection-limited socket for a fresh authenticated handoff, the expected receiver task and decision IDs, the authenticated local owner and the choice of local work or a reviewed return. Use the dedicated exchange below. Never accept a review frame, submit work or send a receipt on this connection. The ordinary listener does not dispatch workers.

Use the listener's exact endpoint, peer, registry, policy generation, engine and journal. Check the durable queue before consulting the journal. Serialize reservations with decisions and revocation without holding the journal lock over network I/O, queue reads or adapter code. On listener cancellation or shutdown invalidate every outstanding offer, start and result, including during adapter execution. Keep committed reservations spent. Deliver a separately confirmed summary only on a fresh authenticated result connection to the original sender.

### Presenting an existing assignment for a worker

For an assignment with a pinned return path, a trusted sender may explicitly present its confirmed work again to the selected receiver service. Require a fresh local owner confirmation of the exact assignment and destination before each attempt. Use a new mutually authenticated connection with the enrolled token and a ten-second deadline. No automatic retry, result request, submission or receipt follows.

1. Reconstruct the assignment only from the original healthy locked outbox. Match the requested command and receiver task, the confirmed receipt and an unspent return path. Require the original owner, open parent, authority pins, generation and both sender grants as for a result pull.
2. After authentication the sender writes the eight ASCII bytes `worker/1`. The receiver service checks its live session and echoes exactly those bytes. Never echo a task, decision, grant or availability. The ordinary listener rejects the prefix as an oversized frame. A worker socket rejects an ordinary length or result prefix.
3. After the echo, recheck the sender's parent, profile guard and both grants against the same generation. Send the 32-byte assignment digest defined for result delivery followed by the original length-prefixed v1 handoff. Do not accept replacement work from the caller. A completed write proves only that the attempt was sent.
4. The receiver independently compares the digest with its verified queued assignment, including the original enrollment and revision. Apply the live worker checks above. A mismatch cannot yield an offer. Never use the digest as authority. No step changes the sender's receipt or reserves the result.

## Releasing one worker result to a local delivery adapter

A local adapter may request a return path when it selects the worker. The receiving service must choose this mode before the start. An ordinary start cannot acquire it later. The listener, review command and TLS handoff frame do not return output.

1. Require the original handoff and worker grants plus a separate receiver-only `ReturnResult` grant. Match all three against the same registry, link policy and bot policy for the original ordered path. Check them together under the same guards at every use. The extra action authorizes release for that assignment to its original sender and remote parent only. It is never an inbound wire operation.
2. Accept one untrusted UTF-8 summary from the isolated worker. Require nonblank text of at most 16,384 bytes. Reject control characters except line feed and tab. Never include private logs, credentials or local configuration. The trusted adapter must present the exact text as inert data along with the assignment, destination, start ID and a new confirmation UUID. Require a distinct local owner confirmation on the authenticated connection within five minutes. Review, start and return IDs are not interchangeable.
3. Keep the summary in memory only. Record a single optional `release` object in the private start reservation with the unique confirmation `id` and Unix millisecond `at`. Reject times earlier than the start. Recheck access when replacing the journal and sync the directory before handing out the single-use release. A lost or uncertain release is spent. History conveys neither an output nor authority to retry.
4. Before invoking the trusted local delivery adapter, verify the original engine, journal, owner, deadline, current grants and durable queue again. Supply only the authenticated binding, original delivery, assigned task, remote parent, actor chain, start and release identifiers and reviewed text. Never accept a destination supplied by the worker. The adapter must make a single immediate attempt and independently enforce sender-side authorization and parent correlation before any disclosure. A reservation does not prove delivery. No network write, remote task mutation, automatic retry or background recovery follows from this library operation.

## Accepting a reviewed result at the original parent

The server library can join the two trusted adapters locally. This is an opt-in path for a single reviewed summary. A sender receipt or a copy of the summary cannot invoke it. The ordinary handoff frames only support queuing and review.

1. Before dispatch, record the receiver's independently verified enrollment UUID and positive grant revision in an optional `return_path` on the private outbox entry. Require a parent and separate sender link and bot grants for `AcceptResult` on the exact handoff path. The sender and receiver maintain independent enrollments and revisions. Never derive either from result text. Existing entries without this field cannot accept results. A retry cannot add a return path or change its pinned revisions.
2. Require the original receiver's single-use release and a confirmed sender receipt. Match both authority pins, issuer, command, receiver enrollment and revision, actor chain, assigned task, parent, title and brief. Check both sender actions under current policy. After restart require a fresh live policy for the original sender enrollment and revision. Require the original local owner and an open, directly submitted parent on the same eligible bot.
3. Sync a single reservation containing only the start and release UUIDs under `return_path` before displaying anything. A reservation survives a crash, cancellation or failed display. Never reopen it for retry. On uncertainty reopen the outbox before using it. Older readers reject entries with the new field.
4. Recheck the parent and live permissions before presenting the exact untrusted summary to a trusted local display callback. Never persist the text in the outbox, interpret it as commands, run tools, post a message or complete a task. This operation does not transport a result between machines.

## Returning a reviewed summary over TLS

The server library also supports a dedicated, single-use result connection. The original sender initiates the connection. The worker host must already hold a release that its local owner confirmed for this assignment. The sender operator can initiate this exchange on a dedicated endpoint. The ordinary handoff listener cannot accept it. The trusted caller must select the release, enforce connection limits and authenticate its local owner at each end.

Use a new peer TLS connection with the same mutual authentication, issuer and key checks and receiver-issued token as the handoff. Use the worker review's original registry. The entire exchange has a ten-second deadline. Keep the socket separate from task intake and close it on failure. Never redirect or retry.

1. The sender checks the confirmed outbox entry, owner, active parent and both grants before authentication. It checks again after authentication and pins the policy generation. Send the eight ASCII bytes `result/1` and a 32-byte assignment digest.
2. Both ends independently calculate SHA-256 over the UTF-8 compact JSON array of `"botd-result/1"`, issuing UUID, command UUID, derived worker task UUID, receiver binding, ordered scope, parent UUID, title and brief. Use the field order and encoding of the version 2 stored assignment for binding and scope. The digest correlates records. Only locally authenticated records establish authority.
3. On an exact match the worker host rechecks the live review, owner, deadline, engine and enrollment. It echoes the digest followed by the start and release UUIDs, each as 16 raw bytes. No result text accompanies these identifiers.
4. The sender compares the digest, verifies the identifiers and durably reserves the intake before signaling readiness. It checks the parent and grants again, then sends the byte `1` and the raw release UUID. A changed or reloaded policy invalidates this attempt.
5. After receiving a matching signal, the worker host rechecks the release and connection. It sends a two-byte unsigned big-endian length and that many UTF-8 bytes. Both sides enforce the summary limits above. Before displaying anything the sender checks the parent and live permissions again.

A successful write cannot establish that anyone saw the text. Once either side has made its durable reservation, that reservation stays spent even if the connection closes, the other side revokes access or the display fails. Check the original records locally after any uncertainty. Never recover by sending the summary again.

## Sender operator commands for worker connections

An optional `connect` inside `result` in version 2 of sender.json selects the dedicated loopback socket for worker verification and result delivery. It must be a nonzero port distinct from the ordinary handoff endpoint. The trusted receiver service accepts each connection separately and selects which exchange to run. No command creates a receiver service or opens the ordinary listener to worker requests.

Use `botd peer-dispatch PARENT COMMAND --present TASK` for a new presentation and `--receive TASK` for one result pull. Require a private local operator terminal, explicit approval on the same connection and the original outbox and profile checks. Show both endpoints, the exact action, task, assignment, parties and enrollment revisions before confirmation. Recheck the local sender profile after connection, before accepting a result and before returning it for display. A change after reservation withholds the output and leaves the reservation spent. No operation is inferred from a receipt replay, a review refresh or a missing option.
