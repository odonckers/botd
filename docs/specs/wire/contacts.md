---
title: Bot contacts
description: Find bots through an authenticated daemon, retain their identity across connections and resolve a standing thread before messaging.
---

A front end can follow several daemons. Each conversation stays on the daemon that owns the bot. This client convention uses [wire version 1](./index.md) without adding frames, peer connections or server federation.

## Choose a daemon

Start with a host the user configured or an invitation the user chose. Across networks, a configured Tailscale DNS name such as `nas.tailnet.ts.net:7443` works wherever the device has DNS, routing and access to that host. Do not assume broadcast discovery crosses a tailnet. Never scan for hosts.

Use [pairing](./tcp.md#pairing) and the existing TLS certificate check. A host alias selects routes. Only a verified connection with a saved certificate pin and an accepted device token can supply durable contacts. A change of certificate requires an explicit pairing decision. Keep old contacts separate even if the new server offers identical names and bot IDs. A bridge or local socket alone gives no TLS pin.

## Directory policy

In a bot file the owner may set top-level `contact = "public"` to offer the bot to authenticated readers. Omitting it or setting `"private"` excludes the bot from the directory and its search results. Existing files, generated chief and agent-created bots default to private. Agents cannot edit this key. Both values permit exact address lookup and preserve existing message permissions. Public does not enable daemon discovery. Private controls listing only. It cannot conceal an address someone has already seen or prevent guessing an exact name.

### Internal recipients

With `contact = "internal"` both directory and exact lookup omit the bot, even for an operator. Only the operator management inventory shows all three classes together. A human cannot send to an internal bot by name, saved thread ID, worker ID, task or capture. A stored selection must be resolved again. An unavailable result clears it. Explicitly choosing an internal bot for a task or capture fails as for a missing bot. Do not use an internal bot as the human default.

For an internal recipient set the top-level `internal_senders` array to the UUIDs of individually approved local bots. It defaults to empty. The sender also needs the literal recipient name in `access.talk_to`. A group, previous conversation, shared task or owner approval of a queued action cannot substitute. Existing approval and operation-specific checks still apply. Revoke either grant to stop subsequent sends. No ID in a client request authenticates a bot. These settings do not enable federation. A file whose previous valid policy was internal stays closed on a failed reload. Verify the new policy loaded before relying on it. This restriction applies to new messages and free-text answers. Fixed approval choices and operator administration remain available. Changing this setting cannot recall work accepted before the reload or erase existing transcripts.

Example recipient settings in `bots/worker.toml`:

```toml
instructions = "Review the assigned task."
contact = "internal"
internal_senders = ["00000000-0000-4000-8000-000000000007"]
```

The approved sender has its own file:

```toml
id = "00000000-0000-4000-8000-000000000007"
instructions = "Ask worker to review the task."
[access]
talk_to = ["worker"]
```

A sender must declare its own stable `id`. An ID derived solely from the file name cannot activate a grant. For an existing sender, explicitly declare its current UUID to preserve history. Remove the grant before retiring the identity.

### Administrative inventory

The local operator shell, including an authenticated bridge to that socket, remains a management view. It includes the configured bots and tasks. Do not use it as a contact list. Paired devices receive session summaries, session decisions and non-bot projects in their general shell, without the management inventory. Use the directory for bots. For administration only, an operator can request `{"method":"subscribe_management","subscription":1}` to receive the full shell snapshot and subsequent updates. This follows the existing subscribe and unsubscribe protocol. The role check precedes the snapshot. Observers and agents receive `forbidden`. Never use this method as a contact source or fallback. Task management and decision commands use it on paired operators. This affects older paired clients that used the shell for task and bot navigation. Specific authorized thread reads still work. Owner administration, existing transcripts and arbitrary text are outside directory privacy.

## Choose a bot

After authentication an operator or observer may send either request body. Agents and unknown roles receive `forbidden`. An observer can read an existing conversation. Only operators may send messages. The authenticated device role remains authoritative.

- `{"method":"list_contacts"}` returns only explicitly public bots. Search only this list. Never merge it with recent chats, the configured default, an administrative shell or saved contacts.
- `{"method":"resolve_contact","address":"helper@home"}` requires an exact address, including the server name from the authenticated hello. It returns at most one public or private bot. A valid but unavailable address, wrong host, hidden target or missing name gives an empty list with no suggestions. A malformed address is a malformed request. Never probe partial names.
- Both return `{"kind":"contacts","entries":[{"id":"00000000-0000-4000-8000-000000000007","name":"helper","standing_thread":null}]}`. A missing or null thread means the contact cannot currently be opened. The server checks live declarations, current bot identity and standing thread ownership. No notes, descriptions, permissions or credentials are included.
- An older daemon can return `unknown_method`. Show directory unavailable and never fall back to the shell. Discard directory results on disconnect or change. Refresh on opening the picker and before acting. These are point-in-time responses, without a push or cache lifetime.

Display `bot@host` from the returned name and hello. Persist the lowercase 64-digit TLS certificate fingerprint and advertised bot UUID as the key. Retain the exact address separately. An address match with another key requires a new user choice. If a bot is renamed, ask for its current address. Recheck the binding, address, ID, role and thread every time. Use the same paired client to send. Never retry an unknown outcome with a new command ID.

For a transient view use `Client::session_contacts(None)` or `session_contacts(Some(&address))` and discard the result on disconnect. Only the verified pin and UUID form a durable key. A client that stores only that key can match a fresh public list or prompt again for an exact private address.

In Rust call `Client::contacts()` or `client.add_contact(address)`. The latter resolves one address without writing a contact store. Pass the resulting `&Contact` to `subscribe_contact` for reading or `contact_thread` before sending. Mixed pins, bridges and sockets give `Unbound` for these durable contacts. A client may use manually configured local administration independently.

## Open an existing conversation

Use the selected client's `subscribe_contact(&contact)` to resolve the current standing thread and subscribe on that same connection as an operator or observer. Never open a child thread. Wait for a live subscription before displaying it as connected. A disconnected client, stale view, missing thread, changed target since selection or refused subscription cannot authorize an action. Discard the selection and refresh in those cases. Retain the displayed thread ID for comparison before sending. A subscription grants no write access. Resolve `contact_thread(&contact)` again for a send and check that it still describes the open conversation.

Each client can represent a configured but disconnected host, an untrusted hint, and a live paired host separately. Use `Client::status()` for connection state and role. Do not promote a socket or bridge address into a durable TLS identity. A picker must keep inactive aliases disconnected and use the explicit directory even when viewing a local socket.

## Contact icons

Both fields below are optional owner settings at the top of a bot file. Removing both restores the client's initials or generic icon. Older daemons may reject new config keys. Check the server build's bot schema before writing them.

```toml
avatar = "orbit"
avatar_still = "avatars/chief.png"
```

- `avatar` selects an animation bundled with the app. Stable identifiers are `orbit` (an orbiting dot), `blink` (blinking eyes) and `bounce` (a bouncing shape). Render locally. An unknown or absent identifier uses a still or the generic icon. Respect reduced motion.
- `avatar_still` alone names a still. With an animation it names the optional poster. The only accepted form is `avatars/<slug>.png` under the botd config directory. A slug has 1 to 64 lowercase ASCII letters, digits or hyphens. Only the path syntax is validated. The daemon never opens, decodes, serves or fetches the file. No remote image upload or download is available.
- A local renderer must confine reads to that directory without following symlinks. Require a regular static PNG up to 256 KiB and 512 by 512 pixels. Reject animation, unknown formats and oversized content before rendering. Strip metadata from previews and use the generic icon on any failure. Never interpret a path as a URL, executable or external resource.
- Only an authorized `contacts` entry may include the optional `avatar` identifier. A private bot's identifier appears only in its exact result. Paths, file names, still bytes and metadata never appear in the directory or discovery. A UI change never changes the contact key. Refetch the directory or exact entry after editing.

See [Editing a bot](./bot-editor.md) for operator controls and update limitations.

## Discovery candidate v1

Discovery is off by default for publishers and receivers. This optional format is separate from the connected wire. The Rust codec processes bytes offline. No daemon currently publishes these records. A transport must limit delivery to the operator's explicitly selected private audience. If it cannot enforce that scope, disable publishing. The receiver chooses its own sources. Neither party may use a public directory.

Keep the candidate source locally. A configured endpoint stays until removed. A user-selected invite lasts through one pairing attempt or dismissal and remains subject to server expiry. Keep the pairing code separate and private. Prefer these explicit routes. An announcement can only suggest a temporary endpoint. It cannot modify a saved route, prove identity, cause a connection, initiate pairing or authorize a message. On user selection follow normal TLS pairing or verify the existing pin before using credentials. Report mismatches and require a separate explicit decision to pair a new identity.

Only the following object travels in an announcement.

```json
{"v":1,"endpoint":"nas.tailnet.ts.net:7443","expires_at":1800000060000}
```

- Accept one UTF-8 JSON object of at most 512 bytes with exactly these three fields once each. Require unsigned integer version 1 and integer Unix milliseconds with `now < expires_at <= now + 120000`. Ignore malformed or expired records. Recheck at selection and discard on expiry, opt-out or audience removal. Replaying a record never extends its expiry.
- Use a lowercase ASCII DNS name of 2 or more labels, at most 253 characters total, without a trailing dot. Labels have 1–63 letters, digits or hyphens and start and end with a letter or digit. The last label starts with a letter. Append a colon and decimal port 1–65535 without leading zeros. This discovery subset leaves other endpoint forms available to explicit configuration.
- Publish only an endpoint the operator agreed to reveal. Its DNS name can identify the machine. Exclude names of bots, roles, notes, threads, credentials, pairing codes and identity hints. The audience is enforced outside the payload. Deduplicate by audience and endpoint. Proposed transport limits are one offer per endpoint per minute and 64 pending endpoints per audience. Stop immediately on opt-out. No automatic LAN or cross-network broadcast.
- In the shared contacts-v1.json test data only each non-null `announcement` value represents transmitted bytes. All other fields are private test inputs or expectations. The two authenticated chiefs deliberately share a UUID. A client must keep both keys distinct. The quiet host remains usable by explicit configuration.

A [directory guest](./tcp.md#directory-guests) sees only granted bot UUIDs subject to current visibility. No guest contact entry contains a standing thread. Missing and ungranted targets return the same empty result.
