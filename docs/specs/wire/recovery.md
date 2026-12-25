---
title: Test Wire client recovery
description: Use a disposable daemon to test how a Wire client handles slow readers, missed events, changed authority and a lost command reply.
---

Subscribe to a thread on a disposable daemon. Record the snapshot and its
sequence together. After a disconnect, check which updates your client
accepts and which state it clears. If you cannot get a snapshot, first
[check the connection](./conformance.md#diagnose-a-failed-exchange).

## Exercise a subscription under load

- Register the subscription id before writing the request. Deliver a
  [snapshot](./frames.md#snapshot) before the reply in one test and after it
  in another. Compare the resulting views. A late reply for an old id
  should leave its replacement alone.
- On a thread, send `{"type":"credit","subscription":1,"frames":2}`
  immediately after subscribing with id 1. Withhold further
  [credit](./frames.md#credit). Starting with zero credit, expect at most two deltas, even if the
  thread produces more. Check the settled item from the durable stream.
  Granting more credit cannot recover dropped output.
- Keep reading while requests are pending. If the reader stalls, botd
  can stop reading requests in turn. After [resync](./frames.md#resync)
  with reason `behind`, retire that subscription and request a fresh
  snapshot without `after`. Extra credit cannot repair a missing event.

## Check a resumed view

Start with a thread view at sequence 42. Apply
[Reconnecting a client](./framing.md#reconnecting-a-client) before sending
another subscription.

| Test case | Expected client behavior |
| --- | --- |
| Same authenticated route, server, log and role, high water 50 | Try `"after": 42` for that thread. If `resumed` is false, replace the view from the snapshot. botd takes a fresh snapshot for the shell. |
| First resumed [event](./frames.md#event) has `previous` 42 and `sequence` 47 | Apply it once and save 47 with the view. The intervening log entries can belong to other threads. |
| Next event has `previous` 46 | Stop applying changes and rebuild from a snapshot. |
| New `log_id` even with high water 50, changed route, server or role | Clear the old view and cursor before showing the connection as live. Do not carry presence or pending commands across the change. |
| High water below 42 or absent | Drop the unusable cursor and its view. Subscribe without `after`. |
| Subscription refused | Remove the cached view and cursor and show the refusal. |

## Check authority separately from the cursor

In a [paired observer](./tcp.md#pairing) test, read `list_devices`, then
try `create_pairing_code`. Expect a response to the read and `forbidden`
under the second request's id. A cached operator view cannot grant access.
Check local-only operations separately even for paired operators.

An issuer UUID belongs to [peer identity](../peer.md#identity).
Wire hello has no issuer field. Test an issuer change separately in
[peer TLS](../peer.md#peer-tls-v1). Keeping the name and key while changing
either issuer should fail authentication against the old enrollment.

## Check an uncertain command outcome

For a retryable project command in an isolated test, record the complete
body and its `command_id`. Drop the first reply after commit. On the same
authorized route, server, log and role, send that exact body with a fresh
request `id`. Compare the returned outcome and count the resulting changes.
For a successful creation, expect the original `through` and `events` values
and only one creation event across both calls.
Treat a changed body as new work. The command id alone cannot prove that the bodies match.

Keep the original command id for reconciliation if authority changes.
Check the method before retrying. For example, a lost
[peer decision](./frames.md#reconciling-a-peer-decision) calls for a status
read. A prior review cannot authorize another connection.
