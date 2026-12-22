---
title: Admission for work between two daemons
---

This draft specifies the first admission check for a person asking bots to work across a direct link. There is no peer listener yet. [Client wire version 1](./wire/index.md) does not carry these requests. An operator device token, an address in a command and a directory listing grant no peer authority.

## Identity

Keep the human-readable address and bind it to a stable principal. A principal has an issuing authority UUID and either a person UUID or the existing bot UUID. The issuing authority belongs to a logical daemon. Its identity survives an authorized machine move, model switch or harness change. A restored copy gains no link by claiming the same UUID. Bind the current daemon name to its verified pinned key and the enrolled authority. Look up each address against those records. A changed key requires a new owner decision.

## Admission v1

Evaluate each side separately before sending and again before accepting. Use the current local link and bot policy, including the current membership decisions. Authentication, profile eligibility and resource checks are prerequisites. This first check covers only a person and a sequence of bots at the initiating daemon reaching one bot on the other side. Deny third-party relays until their origins can be independently verified. Never reconstruct authority from the shortened chain of a display origin.

Each side keeps a current directory of eligible actors for this route. Require a unique match in both directions between each address and principal. Omit internal recipients from the eligible directory. An absent or ambiguous entry denies the request even if grants still exist.

The sending daemon derives the full path from authenticated records. The receiving daemon resolves it against the authenticated peer and its own grants. The first actor is a person. At least one bot follows, ending with the immediate sender. No principal or address repeats. Count the receiving bot in the maximum chain length. The hop count after delivery equals the number of sending-side bots. Enforce the configured limit independently on each side.

Require an exact, current grant for the person, every intervening bot in order, target bot and action. Each side has independent link and bot grants. No wildcard or fallback to owner. Bind queued work to the local policy revision and invalidate it when that revision changes. Each grant expires at an exclusive deadline. Evaluate against a trusted clock and current policy snapshot. A policy revision is local and never supplied by the other daemon. The checks do not replace restrictions on internal contacts.

Only new messages, handoffs and escalations pass this check. Replies and results require separate correlation to accepted work. Never forward memory, logs, decisions, tokens or configuration. Record each denial locally with its reason. Expose a generic refusal to the sender. An allow is valid only at the current boundary for the evaluated operation. Check it again at commit and before disclosing a replay result. Delivery, audit persistence and idempotency still require server and store integration.
