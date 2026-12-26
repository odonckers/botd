---
title: Test Wire client recovery
description: Use a disposable daemon to test how a Wire client handles slow readers, missed events, changed authority and a lost command reply.
---

Use the [local probe](./conformance.md#one-connection-two-requests) to
check the daemon first. Test credit and command replay on a disposable
daemon. Use a scripted server for late replies and cursor gaps so you
can control exactly what the client receives.

## Exercise a subscription under load

- Subscribe to a streaming test thread with subscription id 1. Wait for
  the matching `subscribed` response before sending
  `{"type":"credit","subscription":1,"frames":2}`. The bundled release
  can process early [credit](./frames.md#credit) before the subscription
  exists and lose it. The source build used for the probe preserves that
  order. With no other grants, expect at most two deltas. Check the
  settled item even if output was dropped.
- Keep reading while requests are pending. If the reader stalls, botd
  can stop reading requests in turn. After [resync](./frames.md#resync)
  with reason `behind`, retire that subscription and request a fresh
  snapshot without `after`. Extra credit cannot repair a missing event.

## Check a resumed view

Point the client at a temporary Unix listener with autostart disabled.
Answer its [hello](./framing.md#hello) as an operator server. Record the
request and subscription ids from each subscribe. Use the
[pinned schemas](./conformance.md) to construct complete frames.

- Send a [snapshot](./frames.md#snapshot) before the subscribe reply,
  then reverse the order in a fresh run. Expect identical views.
- Withhold a shell subscribe reply. Send `resync` for that subscription
  and wait for the replacement request. Answer the old request with
  `forbidden` or a late success. The replacement should still be syncing.
- For [reconnect tests](./framing.md#reconnecting-a-client), seed a thread
  snapshot at 42, close the stream and accept a new hello. Change one
  field per run. For the gap case, resume successfully and inject the two
  events below in sequence with consecutive thread versions.

| Test case | Expected client behavior |
| --- | --- |
| Same authenticated route, server, log and role, high water 50 | Try `"after": 42` for that thread. If `resumed` is false, replace the view from the snapshot. botd takes a fresh snapshot for the shell. |
| First resumed [event](./frames.md#event) has `previous` 42 and `sequence` 47 | Apply it once and save 47 with the view. The intervening log entries can belong to other threads. |
| Next event has `previous` 46 | Stop applying changes and rebuild from a snapshot. |
| New `log_id` even with high water 50, changed route, server or role | Clear the old view and cursor before showing the connection as live. Do not carry presence or pending commands across the change. |
| High water below 42 or absent | Drop the unusable cursor and its view. Subscribe without `after`. |
| Subscription refused | Remove the cached view and cursor and show the refusal. |

## Check authority separately from the cursor

On a disposable daemon, connect as a [paired observer](./tcp.md#pairing). Read `list_devices`, then
try `create_pairing_code`. Expect a response to the read and `forbidden`
under the second request's id. A cached operator view cannot grant access.
Check local-only operations separately even for paired operators.

An issuer UUID belongs to [peer identity](../peer.md#identity).
Wire hello has no issuer field. Test an issuer change separately in
[peer TLS](../peer.md#peer-tls-v1). Keeping the name and key while changing
either issuer should fail authentication against the old enrollment.

## Check an uncertain command outcome

On a disposable daemon, subscribe to the shell and wait for its snapshot.
Send a [project command](./frames.md#request) to create a project in an
empty absolute directory. Record the complete body and its `command_id`.
Have the test harness save the reply but hide it from the caller. On the same
authorized route, server, log and role, send that exact body with a fresh
request `id`. Compare the returned outcome and count the resulting changes.
For a successful creation, expect the original `through` and `events` values
and only one creation event across both calls.
Use a fresh `command_id` for changed work. Reusing the original id on the
same project can return the original outcome without applying the change.

Keep the original command id for reconciliation if authority changes.
Check the method before retrying. For example, a lost
[peer decision](./frames.md#reconciling-a-peer-decision) calls for a status
read. A prior review cannot authorize another connection.
