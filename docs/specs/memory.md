---
title: Memory protocol
description: The HTTP routes a memory server offers to botd and to any front end, the file format it keeps, and how it answers a priming request.
---

Send [`GET /v1/capabilities`](#first-connection) before sending any memory. Expect HTTP 200 with the two protocol versions and the available calls. Check the [operation matrix](#operation-matrix) before choosing a route. To test without an account, [replay the public examples](#reference-checks) on disposable sockets.

This open REST API connects clients such as botd to a memory server. [Priming requests and budgets](./priming.md#the-request) define what to send before a model turn. [Memory REST responses and errors](#errors) tell you how to handle a refusal.

[botd-mem](https://github.com/odonckers/memd) is the installed reference server. The [memlib SDK](https://github.com/odonckers/memlib/blob/main/blood/README.md) is a client package. The [Linux preview](https://github.com/odonckers/memd/blob/main/blood/README.md) runs as `memd serve` on a disposable scoped socket. It supports facts, pins, limited Markdown transfer and standing and cued recall. It cannot record a turn as an episode or read the person's store. An advertised call can still reject a particular form with `501`.

## Words

- **Agent**: a caller with a mind of its own. In botd, each bot is one agent, identified by name or by its [scoped identity](#stable-bot-identities-on-a-scoped-socket).
- **Mind**: a body of memories that is never merged with another. Each agent has its own, and the person has one, named `person`.
- **Memory**: one record in a mind: an episode, a fact, an intent or a trait.
- **Priming**, **channel**, **event**, **layer**, **item**, **ref**: as Priming defines them.

## Transport

The protocol is HTTP/1.1 with JSON bodies (`content-type: application/json`). It has two ways in.

| Way in | Who is calling | Rules |
| --- | --- | --- |
| A Unix socket | The kernel identifies the connecting user. The `Memory-Agent` header names the agent. | The socket must be readable and writable by its owner only. Only peers with the server's effective UID may connect. On an unscoped socket the UID suffices. A [scoped socket](#scoped-unix-credentials-version-1) also requires a bearer token for data calls. |
| TCP | A bearer token in `Authorization`, one per agent. | HTTPS, unless the host is a loopback address (`127.0.0.1`, `::1` or `localhost`). |

An agent name is 1 to 64 characters of lowercase ASCII letters, digits and `-`. The name `person` is reserved for the person's mind.

On an unscoped Unix socket, a data request with no agent or an invalid name gets `400`. On a scoped socket, missing, invalid, expired or revoked credentials and disallowed operations all get `403 forbidden`. Over TCP, a missing or unknown token is answered `401`.

On every accepted Unix connection, check the kernel peer credentials before reading any bytes. Close the connection without an HTTP response if the peer UID is unavailable or differs from the server's effective UID. This applies even to observers requesting capabilities without an agent header.

The UID check identifies the local account. On an unscoped socket, any process running under that account can still choose the `Memory-Agent` header and act as any agent. Separate users and agents that do not trust one another need a stronger authorization boundary.

On shutdown, the reference server stops accepting connections, closes persistent connections and releases the store before removing the socket. Reconnect after a restart. If a write loses its response, check the resulting state before retrying it.

### First connection

Connect to the configured socket path and verify the peer before sending credentials. Send this request with CRLF line endings and a final empty line.

```http
GET /v1/capabilities HTTP/1.1
Host: localhost
Connection: close

```

Check both [capability versions](#capabilities) before sending data. For this profile accept exactly `0.1` and `0.6-draft`. If either is missing or unsupported, report incompatibility and stop. The path prefix `/v1`, server package version, policy version and fixture version are separate identifiers. An advertised call can still be denied by a grant.

Use a fresh verified connection for each call. A server may also support persistent connections. On Unix send exactly one `Memory-Agent` per data request and, on scoped sockets, one `Authorization: Bearer <token>`. For JSON send `Content-Type: application/json` and a `Content-Length` in UTF-8 bytes. The installed listener refuses bodies over 64 MiB with `400`. The preview limits bodies to 1 MiB.

## Operation matrix

Match `calls` in discovery to the operation, then check the separate [scoped grant](#scoped-unix-credentials-version-1) on the server. Send dependent operations in sequence. Wait for the creation ID before reading or editing, then wait for the edit response before checking search or recall. Separate connections give no ordering guarantee.

| Method and path | Call | Scoped grant | Input | Success |
| --- | --- | --- | --- | --- |
| `GET /v1/capabilities` | Discovery | None | None | `200` [capabilities](#capabilities) |
| `POST /v1/prime` | `prime` | `prime_with_person` | [Request](./priming.md#the-request) | `200` [answer](./priming.md#the-answer) |
| `POST /v1/memories` | `remember` | `remember` | [New memory](#post-v1memories) | `201` object with `id` |
| `GET /v1/memories` | `list` | `list` | [Query](#get-v1memories) | `200` page with `memories` and `next` |
| `GET /v1/memories/{id}` | `read` | `read` | None | `200` [memory](#the-memory-object) |
| `PATCH /v1/memories/{id}` | `edit` | `edit` | Changed fields | `200` memory |
| `PUT /v1/memories/{id}/pin` | `pin` | `pin` | None | `200` pinned memory |
| `DELETE /v1/memories/{id}/pin` | `pin` | `pin` | None | `200` unpinned memory |
| `DELETE /v1/memories/{id}` | `forget` | `forget` | None | `204` empty body |
| `GET /v1/export` | `export` | `export` | Optional mind | `200` [files](#get-v1export) |
| `POST /v1/import` | `import` | `import` | Files and optional mind query | `200` [counts and refusals](#post-v1import) |

Scope every lookup to the authorized mind before resolving an ID. On a scoped socket, a request for another mind or `mind=person` gets `403`. Looking up an ID absent from the caller's own mind gets `404`, even if another owner has that ID.

## Errors

Every error answer has this body:

```json
{"error":{"code":"not_found","message":"No memory has that id in this mind."}}
```

| Status | `code` | When |
| --- | --- | --- |
| 400 | `bad_request` | The body or a query parameter breaks the rules on this page. |
| 401 | `unauthorized` | Over TCP, no token or an unknown one. |
| 403 | `forbidden` | The agent may not make this call. |
| 404 | `not_found` | No such memory, mind or route. |
| 409 | `conflict` | An import holds two files with one id, or a forget request targets an id held by more than one file in the same mind. |
| 500 | `internal` | The server failed while handling the request. |
| 501 | `unsupported` | The server omits an unavailable call from discovery. The preview also uses this code for unsupported forms of an advertised call. |

`message` is one sentence for a person. Use status and code for control flow. For authenticated Unix refusals follow the [body discard rule](#stable-bot-identities-on-a-scoped-socket).

### Retry and recovery

- After a disconnect, verify the new peer and repeat discovery. A repeated GET reads current state. A repeated prime creates a new decision. Use only the decision and refs from the answer used for the turn.
- If a write times out, returns an incomplete response or fails with `500`, check state before retrying. Creation assigns a fresh ID each time. List or search before creating again and stop if the outcome is ambiguous. For edits, pins and deletes, read the target first. A missing record cannot tell you who deleted it.
- Check `refused` even on a successful [import](#post-v1import). After a lost response, compare each file with the target mind and its state before the attempt. Skip confirmed successes. Retry only files known to be unapplied and safe to write, preserving the original paths. **Stop if you cannot reconcile a file's identity or any intervening changes.** Resolve conflicts before retrying.
- Correct bad input before retrying `400`. For `401` or `403`, stop and check the configured identity, policy and expiry. Never fall back to a weaker connection. For `501`, disable the unavailable operation or form.

## Capabilities

### `GET /v1/capabilities`

What the server offers. A client calls it first, and hides or refuses what the server lacks. It needs no agent.

```json
{
  "protocol": "0.1",
  "priming": "0.6-draft",
  "server": {"name": "botd-mem", "version": "0.1.0"},
  "calls": ["prime", "remember", "list", "read", "edit", "pin", "forget", "export", "import"]
}
```

| Field | Meaning |
| --- | --- |
| `protocol` | The version of this page the server follows. |
| `priming` | The version of Priming its `prime` follows. |
| `server` | Its name and version, for a person to read. A client must not change what it does by name. |
| `calls` | The calls it offers, from the list below. A call it leaves out answers `501`. `pin` covers pin and unpin. |

## Priming

### `POST /v1/prime`

The body is Priming's request, and the answer is Priming's answer, both exactly as [Priming](./priming.md#the-request) defines them. `channel_id` may be left out. The server keeps every promise Priming makes of a memory server. A priming is only for an agent, so the `person` agent gets `403`.

### `POST /v1/memories`

Priming's `remember`. It stores a memory in the calling agent's mind and answers `201` with the new memory's id:

```json
{"id":"01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `content` | string, 1 to 20,000 characters | The memory's text. |
| `kind` | `episode`, `fact`, `intent` or `trait` | What sort of memory it is. A turn is an `episode`. |
| `channel_id` | UUID, optional | Where it was said. |
| `subject_ids` | up to 50 UUIDs, optional | The people it is about. |
| `valid_to` | ISO 8601 time, optional | When it stops holding. For an `intent`, when it falls due. |
| `source_type` | string, optional | Where it came from. See [Sources](#sources). Default `inferred`. |
| `payload` | object, optional | Free JSON that TOML can hold exactly: no `null` anywhere, and no integer outside the signed 64-bit range. A payload that breaks this is refused with `400`. A server may read an integer too large for 64 bits as a decimal number, as many JSON parsers do. A turn's record puts the priming's `decision_id` in `prime` and the refs its reply cited in `cited`. |

A server may take more fields. A client must not send fields a server did not say it takes.

The `person` agent cannot `remember`. A person's own memory is written by editing or importing.

## Curation

These calls let a person see and fix a mind. They act on the calling agent's mind. Where authorized, the query `mind=person` selects the person's mind. Scoped sockets forbid this override. Ids are UUIDs.

### The memory object

Every curation call that returns a memory returns this object:

```json
{
  "id": "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f",
  "mind": "scout",
  "kind": "fact",
  "content": "Owen keeps the seed list in the shared drive.",
  "pinned": false,
  "channel_id": null,
  "subject_ids": [],
  "valid_to": null,
  "source_type": "user_stated",
  "written_by": "person",
  "recorded_at": "2026-12-17T17:00:00Z",
  "updated_at": "2026-12-17T17:00:00Z",
  "payload": {}
}
```

`mind` is the agent's name, or `person`. `written_by` is `agent` or `person`. `updated_at` changes on every edit, pin and unpin. A server may add fields, and a client ignores those it does not know.

### `GET /v1/memories`

Lists memories, newest `recorded_at` first. Call: `list`.

| Query | Meaning |
| --- | --- |
| `mind` | `person` for the person's mind. Default: the agent's own. |
| `kind` | Only this kind. Repeat it for several. |
| `pinned` | `true` for pinned memories only. |
| `q` | Only memories whose text matches these words, best match first instead of newest first. |
| `limit` | At most this many, 1 to 500. Default 50. |
| `cursor` | The `next` of the page before. |

```json
{"memories": [], "next": null}
```

`next` is an opaque string for the next page, or `null` on the last page. Keep the endpoint, agent, mind and filters fixed. URL-encode the cursor and preserve the returned order. Both implementations break equal recording times by descending UUID and equal search scores by newest first, then descending UUID. Other servers may rank differently. Pages have no snapshot guarantee. Restart the query after a change if completeness matters.

### `GET /v1/memories/{id}`

One memory. Call: `read`.

### `PATCH /v1/memories/{id}`

Changes a memory and answers with it. Call: `edit`. The body holds only the fields to change: `content`, `kind`, `subject_ids` and `valid_to` (`null` clears it). An edit never changes `id`, `mind`, `recorded_at` or `written_by`, and sets `updated_at`.

### `PUT /v1/memories/{id}/pin` and `DELETE /v1/memories/{id}/pin`

Pins a memory, so it stands in every priming of the agent, or lets it go. Answers with the memory. Doing either twice changes nothing. Call: `pin`.

### `DELETE /v1/memories/{id}`

If several active files in the target mind have the requested memory id, botd-mem returns `409 conflict` without moving any file. Resolve the duplicates before retrying. A matching id in a different mind does not cause a conflict.

On success this call forgets a memory. It leaves every layer and every list, and answers `204`. Call: `forget`. Where a forgotten memory goes is the server's choice. botd-mem keeps the file in a `forgotten/` folder.

### `GET /v1/export`

The optional `mind` query selects the folder to export. Both transfer routes use this JSON shape.

```json
{"files":[{"path":"gate.md","content":"+++\nkind = \"fact\"\n+++\nThe violet gate sticks.\n"}]}
```

This minimal archive is valid **import** input. An export includes `id` and `recorded_at` in each file, even when absent on disk, so a round trip preserves identity and recording time. Each file follows [the file format](#the-file-format). Treat `path` as untrusted, relative and separated by `/`. When saving, reject absolute paths, traversal and links that could escape the chosen folder.

### `POST /v1/import`

Adds a folder of Markdown files to a mind, in the body form `export` answers with. Call: `import`. The query takes `mind`.

A matching `id` replaces the existing memory. For a file without an `id`, the server derives one from its `path`, separate from IDs it assigns to files written by hand. Importing the same file again at that path targets the same memory. An identical repeat leaves an unchanged record intact, but replaying an old file can overwrite a later edit. Follow [retry and recovery](#retry-and-recovery) if the result is uncertain.

The server answers with what it did:

```json
{"imported": 12, "refused": [{"path": "notes/draft.md", "message": "The front matter is not TOML."}]}
```

Every file is checked before any is written. Two files with one id answer `409` and write nothing. A file that does not parse, or that the server could write only over another file that does not hold that memory, is listed in `refused`, and the others are imported.

## Replaying the public examples

[Memory exchanges v1](./fixtures/memory/v1/exchanges.json) contains 24 synthetic HTTP exchanges captured from two isolated service instances. The file stands alone. A client can encode each request and decode each expected reply without a store or a running botd. Markdown belongs to [file exchange](#the-file-format) and stays separate from this sequence.

The fixture format is `version: 1`. The frozen pair is `protocol: "0.1"` and `priming: "0.6-draft"`. Keep these vectors available when publishing a new incompatible set in a new directory. Pin the repository commit for byte-for-byte reproduction.

### Running the sequence

1. Use two empty, private service homes and sockets, `a` and `b`. Both grant the same independent `agent` the top-level `calls`. Each has its own [scoped policy](#scoped-unix-credentials-version-1) and disposable token. `owner` selects the endpoint. Never send it as a header or query parameter.
2. Run `steps` in order. Each `name` labels a test. Send `method` and `path` exactly, substituting generated IDs as described below. Use the selected agent and token on data requests. For `omit_token`, leave out Authorization. Before a step with `revoke`, atomically replace that owner's grants with an empty array.
3. Send `body` as UTF-8 JSON, or send the decoded string in `raw` verbatim for malformed JSON. When neither exists, send zero bytes. Compare `expect.status` and the decoded `expect.body`. For `204`, the fixture's `null` means zero response bytes. Object key order is immaterial. Array order and rendered text matter.
4. Bind each `201` example ID to the returned UUID. Substitute it in paths, lists, reads and Priming items, including the other owner's failed read. Bind each UTC timestamp independently by memory ID and field. Identical example timestamps can differ on replay. An edit preserves the ID and recording time and changes the update time. Subsequent reads must return the edited timestamp until the next change. Space writes beyond the clock resolution so newest-first ordering has no ties.
5. Check each new Priming decision separately. Recompute the [refs, block, token counts and hashes](./priming.md#refs) using live IDs and dates. The reference service chooses the shortest allowed unique prefix across the available memories. The example's literal ref can change on replay.

The pinned replay compares full responses, including the reference server's name, error wording and read policy. Independent implementations compare the negotiated versions, supported operations, status, error code and required fields. Allow server-specific metadata, wording and extra response fields. Search scores and selection rules belong to the service. The examples test a single unambiguous match.

### Reference checks

Compare the [public examples](#replaying-the-public-examples) with the following negative cases. For the budget case, send this body to `POST /v1/prime` as an authorized agent.

```json
{"event":{"text":"violet"},"budget":{"cued":20001}}
```

| Case | Expected response |
| --- | --- |
| `invalid-budget` | `400 bad_request`. The cued budget exceeds the maximum. |
| `no-token` | `403 forbidden` on the scoped socket. |
| `other-owner-read` | `404 not_found` for the first owner's ID on the second socket. |
| `revoked-write` | `403 forbidden` after owner A withdraws the grant. Owner B retains access. |

On Linux, run these commands in an empty private directory with Git, Python 3.11 or later, Clang, Blood 0.0.22 and Rust 1.99.1. Keep Python assertions enabled. The runner starts two isolated homes per replay and replaces only their temporary policies. Expect four sequences of 24 results, each ending in `other-owner-still-active 200`. The first client uses HTTP directly. The second uses memlib's raw exchange method.

```sh
set -e
git clone https://github.com/odonckers/botd.git botd
git -C botd checkout --detach 3eefb3f3a98175a7f85b19324947e1a8164025bd
git clone https://github.com/odonckers/memd.git memd
git -C memd checkout --detach 9761596efed86422d43b53c30530c8bc06b42d1d
git clone https://github.com/odonckers/memlib.git memlib
git -C memlib checkout --detach 4ff4489ac4e16b8ec83fda5ff84da327498fbb3b
cargo build --locked --manifest-path memd/Cargo.toml --target-dir target
(cd memd/blood && blood build -o ../../preview)
(cd memlib && blood build example.main -o ../client)
fixture=botd/docs/specs/fixtures/memory/v1/exchanges.json
for server in target/debug/botd-mem ./preview; do
  flag=
  if [ "$server" = ./preview ]; then flag=--preview; fi
  python3 -B memd/blood/replay.py "$fixture" "$server" $flag
  python3 -B memd/blood/replay.py "$fixture" "$server" $flag --client ./client
done
```

The runner verifies the fixture digest. The fixture grants omit pin and file transfer. To check those routes against both servers, run the following commands in the same directory.

```sh
python3 -B memd/blood/pin_test.py target/debug/botd-mem ./preview
python3 -B memd/blood/transfer_test.py target/debug/botd-mem ./preview
```

These checks cover scoped Unix sockets. Test TCP, TLS, MCP and multiple readers separately.

### Qualifying replacements

- **Public client (memlib).** Encode these calls and decode the responses against the reference service. Verify version refusal, scoped credentials, error handling and isolation without reading service files.
- **Service (memd).** Serve the sequence to an independent client. Verify grant withdrawal, edits, ordering, recall, stable IDs and owner isolation. Check persistence, index rebuild and legacy Markdown IDs separately across restarts.
- **Priming and transport.** Reproduce the rendered bytes, budgets, decision semantics and hashes. Verify peer identity, credential handling and revocation independently before replacing the trusted transport.

Keep the protocol pair and data paths unchanged on rollback. Follow the [pending write precautions](#stable-bot-identities-on-a-scoped-socket). Run the examples only against disposable stores.

## The file format

`export` and `import` move memories as Markdown files with TOML front matter between `+++` lines. The body after the closing line is the memory's content, as it is, less the one line feed that ends the file. A server writes that line feed after the content.

```markdown
+++
id = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f"
kind = "fact"
recorded_at = 2026-12-17T17:00:00Z
written_by = "person"
source_type = "user_stated"
pinned = true
subject_ids = []
+++
Owen keeps the seed list in the shared drive.
```

The keys are the memory object's fields except `content` and `mind`. Only `kind` is required. Missing keys take these defaults: a new `id`, `recorded_at` from the file's change time, `written_by = "person"`, `source_type = "user_stated"`, `pinned = false`, no channel, subjects, end or payload. `updated_at` is the file's change time. `payload` is a TOML table. A server keeps keys it does not know as they are.

## Sources

`source_type` says where a memory came from, and sets the trust Priming shows beside it.

| `source_type` | Trust | For |
| --- | --- | --- |
| `user_stated` | `t1_verified_user` | The person said it, or wrote the file. |
| `conversation` | `t2_agent` | A turn's record. |
| `inferred` | `t2_agent` | The agent concluded it. |
| `consolidated` | `t2_agent` | Drawn from episodes. |
| `tool` | `t3_tool_or_doc` | A tool's output or a document. |
| `web`, `other_agent`, `imported` | `t4_untrusted` | Anything an outsider could have written. |

A server may know more source types. One it does not know is refused with `400`.

## How botd uses it

- Before each turn of a bot's thread, botd asks for a priming as the bot and puts its texts ahead of the prompt, as Priming says a harness must.
- After the turn, botd records it with `remember` as an `episode`, `source_type = "conversation"`, with the priming's `decision_id` and the cited refs in `payload`.
- A reply that uses memory should end with a line such as `Memories used: 0193a1b2, 0193a1b304`. Copy each complete ref from the current priming. A ref can be longer than eight characters. Omit the line when no memory informed the answer.
- botd reads this list only at the end of the last assistant message. It also accepts a list after a completed sentence on the final line. The list contains lowercase hexadecimal refs separated by commas or spaces, with an optional final period. Earlier mentions, quoted examples and malformed lists do not count. Only exact matches in this turn's priming count, once each in citation order. Sending an item to the model does not establish that the answer used it.
- `botd memory` sends curation calls through botd, which passes them to the memory server as the named bot. botd never reads a memory server's files.
- botd reads `memory.server` once at start. See [Configuration](../configuration.md).

## Scoped Unix credentials, version 1

For a service with separate agent credentials set `BOTD_MEM_ACCESS_FILE` to an absolute policy file path before binding. Keep this setting in the service definition across restarts. An unset variable retains the existing single-owner protocol. An empty, missing or invalid configured file must fail closed. The local UID check still applies. GET /v1/capabilities remains available without a token and carries no memory.

The private server policy has exactly `version` (1) and `grants` (an array). Each grant contains exactly `agent`, `token_sha256`, `expires` and `calls`. Use a unique non-person agent name and a unique lowercase SHA-256 digest of the exact ASCII bearer string. Generate 32 random bytes for each token and encode them as 64 lowercase hexadecimal characters. Expiry is exclusive Unix time in milliseconds. Grant only the required operations from the [matrix](#operation-matrix). `prime_with_person` explicitly permits priming from both the agent and person stores. This version has no agent-only priming. Direct operations on the person or another agent are always forbidden.

Every data request requires one Memory-Agent and one Authorization header containing Bearer and the matching token. Reject ambiguous credentials. Recheck policy after collecting a request body and before authorizing a store operation, including on persistent connections. A replacement applies to the next authorization. It cannot recall an already authorized operation. Return generic authorization failures without disclosing other agents, records or credentials. Audit authorization decisions without tokens or memory content.

For a client set `BOTD_MEM_SOCKET_CREDENTIALS` to the absolute path of a private JSON document with exactly `version` (1), `socket` (the absolute destination path) and `tokens` (an array of objects with exactly `agent` and `token`). Only send a credential on its configured socket to a matching kernel user ID. Refuse invalid configuration and absent credentials for agent requests. Never forward these tokens over TCP. Keep the client credentials, policy and memory files inaccessible to untrusted processes. Processes with filesystem access to the owner's data remain inside that owner's trust boundary.

Use regular, owner-controlled, single-link mode 0600 files up to 1 MiB. Replace atomically. Duplicate agent names, tokens or operations invalidate the document. An empty grant array withdraws all data permissions.

## Stable bot identities on a scoped socket

When BOTD_MEM_SOCKET_CREDENTIALS is set and memory uses a Unix socket, botd derives the protocol agent and storage mind from the bot UUID. The exact spelling is `bot-` followed by the canonical lowercase hyphenated UUID. Use matching agent strings in the client and server documents. Require an explicitly provisioned RFC UUID version 4 or 7. Name-derived IDs, missing or ambiguous declarations and fallback declarations from broken files cannot authorize scoped memory. The generic memory protocol still accepts independent agents by name.

Curation through botd requires the local owner and a unique, current non-internal bot declaration. The request names that bot by its current display name. Resolve it in the active directory and never interpret a caller-supplied name as a storage key. Priming uses the selected bot's ID. Remembering, including recovery after restart, uses the standing thread's bot ID. A rename preserves the storage mind. A replacement with the same name needs its own credentials and starts in a separate mind. The activity steps retain the resolved UUID even if the name changes during the request.

Never retry using a display name when a UUID grant is absent. Old name-based files and grants remain separate. Before using this mode, review any existing data under the reserved UUID labels and choose a fresh, private service profile. No implicit migration occurs. Unscoped Unix and TCP routing keep their existing agent naming rules.

For an authenticated Unix request, a 401 or 403 status is conclusive even with a missing, truncated or contradictory response body. Discard the body before logging the refusal.

A scoped Unix authorization refusal on an automatic remember ends that attempt. Commit the generic denial to the activity log before settling the effect. If the process stops before that audit commit, recovery reports an unknown outcome. A recovery decision is distinct from the original refusal. Restoring the grant must not replay a settled refusal. This rule also covers unavailable local credentials reported as unauthorized. Before sending, botd marks a scoped write as having an unknown outcome in the pending effect. A reported transport failure clears that marker before retry. Recovery retires a marked write without resending, even if the grant or socket configuration changed. Check the memory store and task history before manually recovering any missing episode. A crash before dispatch can leave the episode absent, and a crash after a successful write can leave it present. Earlier unmarked effects lack this protection. Do not downgrade with pending writes. Grant restoration does not erase an existing conversation or retract an earlier prime.
