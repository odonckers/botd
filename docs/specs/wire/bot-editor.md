---
title: Editing a bot
description: Review the bot configuration fields, defaults and permissions, apply a single operator edit and handle reloads and conflicting updates safely.
---

Use the [administrative inventory](./contacts.md#administrative-inventory) to select a bot by UUID. An operator can read the [conditional form](#conditional-form-v1) to discover editable fields. A local file schema alone cannot establish remote write access.

## First conversation

Offer “Connect to your server” with an invitation or a saved host. Verify the server and pair with consent. When [the authenticated directory](./contacts.md) lists chief, offer “Open Chief” on that server. Otherwise show listed bots and “Add by address”. A private Chief needs an address the person supplies. Never guess it, publish it on setup, or use management inventory to fill the picker. Show the server when names repeat. Open the verified standing thread and wait for it to connect. Never send automatically. Show observers a read-only conversation.

## Coverage

Generate the matching build's [configuration](../../configuration.md) schema with `botd config schema --file bot --format json`. The CLI reads its own build's schema. A remote server may differ. Disable unfamiliar edits until support is known. These 21 keys are machine scoped and marked live. The file name supplies the bot name. Omission restores the default or inheritance. Only instructions is required.

| Key | Type and constraints | When omitted |
| --- | --- | --- |
| `id` | Unique UUID string. Treat as identity and keep read-only in a normal editor | Derived from name |
| `contact` | String, private, public or internal | private |
| `avatar` | String, orbit, blink or bounce | No animation |
| `avatar_still` | Write-only local [PNG path](./contacts.md#contact-icons), avatars/ plus 1–64 lowercase ASCII letters, digits or hyphens and .png | No still |
| `internal_senders` | Owner-only list of explicit local sender UUIDs for an internal bot. Each sender must literally name the recipient in talk_to | Empty list |
| `description` | String | Empty |
| `instructions` | String | Required |
| `model` | String, profile/model or empty | threads.default_model |
| `model_options` | Map of option IDs to strings, numbers or booleans | threads.default_model_options |
| `permission_mode` | String, approval_required, auto_accept_edits, auto or full_access | threads.permission_mode |
| `soul` | Relative file under the config directory, no parent traversal. A named file must exist. Empty disables | bots/&lt;name&gt;.soul.md if present |
| `access.reports_to` | Existing bot name, no cycles. Empty means owner | Empty |
| `access.talk_to` | List of bot names or manager, reports, team, peers, all | Empty list |
| `access.delegate_to` | Same list syntax as talk_to | Empty list |
| `access.escalate` | Boolean | true |
| `access.oversee` | String, none, reports or team | none |
| `access.sessions` | String, none, start or manage | none |
| `access.create_bots` | String, no, ask or yes | no |
| `access.configure` | Same list syntax as talk_to plus self and settings | Empty list |
| `access.soul` | String, locked, ask or tell | ask |
| `access.ask_before` | List of message_bot, hand_off_task, start_worker, start_session, read_session, message_session, stop_session, create_bot or configure | Empty list |

Names in access lists use lowercase ASCII letters, digits and hyphens. The server resolves references and checks the graph at load. Treat instructions, soul text, access lists and change diffs as private. Never prefill a redaction, echo it on save, or retain secret values in previews or analytics. No provider credential belongs in a bot file. For other file kinds respect `writeOnly`, `x-botd-secret-values` and `x-botd-names-credential`. A credential reference takes only its designated name or path.

## Management inventory and legacy configure

| Operation | Current capability |
| --- | --- |
| Read | Operator management subscription gives summaries. A contact can include an animation ID. Neither returns a complete editable file or a revision. No remote full-form reads |
| Create, rename or delete | No direct client request. Provision files on the owner machine. An agent's gated create_bot tool is separate |
| Edit an existing bot | Authenticated operator, one set or unset per configure request. Observers receive forbidden. No multi-key transaction |
| Preview | Local botd_config preview only. The wire returns a diff after a change |
| Restore defaults | Unset an optional key. Removing instructions fails validation |
| Soul content | Separate whole-text replacement on a bot with a soul path. Distinct from changing the path or its access policy |

The daemon identifies the caller. Agent configuration follows separate grants and approvals. Agents cannot change identity, contact visibility, internal senders or icons. Permission and access edits by agents require approval. Keep management controls separate from contact search.

Example request body for a known supporting server and an existing bot:

```json
{"method":"configure","change":{"change":"set","file":"bot","name":"chief","key":"avatar","value":"orbit"}}
```

Use `unset` without value to remove the animation. Keys use TOML dotted syntax, up to 200 characters. The value is a string up to 8,000 characters. Use literal text or a quoted TOML string for strings, TOML arrays or comma-separated items for lists and TOML for other types. A soul replacement uses `{"change":"soul","bot":"chief","text":"..."}` in place of the inner change object, up to 16,000 characters.

A configured response carries an outcome with result changed and diff, or unchanged. A waiting decision for an agent is still pending. A successful write does not prove the bot reloaded. The daemon checks bot files periodically (about two seconds). Refresh the authorized view. A profile change can replace the standing thread. Recheck identity and thread before sending. Invalid edits can leave an older persona running.

## Conflicts and missing capabilities

For legacy configure, send only the explicit change. The editor preserves unrelated text and validates the result. Unsupported keys can prevent a write. Leave the original intact and surface the error. The daemon compares file contents under lock against its own plan. This catches changes during the request. It cannot catch another save between opening the form and submitting it. Never silently retry or reconstruct an entire file from a partial view.

## Conditional form v1

Use only on an authenticated management connection with the same identified operator authority as configure. Observers and agents get forbidden before lookup. Never populate this form from contact results. Probe the installed server with `read_bot_settings` and the managed bot UUID in `bot`. Only a successful `bot_settings` response with the matching bot enables the description field. A null description means inherited and an empty string means explicitly empty. Keep id read-only, avatar_still write-only and unavailable, and all other keys disabled unless the server offers the extension below. There is no file, path, credential, instructions, access list or diff in this projection.

Keep the opaque revision in memory. Only the most recent successful read on the connection is usable. Submit `save_bot_settings` with the same bot, expected_revision and an edits array. The base form accepts exactly one explicit set_description with literal value or clear_description. Never send a replacement file. Future fields require explicit support and a single validation and commit of all edits. Unknown operations and unsupported batches fail as a whole. The existing 8,000 character limit applies after TOML quoting.

The daemon consumes the revision on a save attempt and compares the entire file, including comments, under its normal writer lock. Reconnect, wrong identity, missing revision state or stale text require a fresh read after config_conflict. Unknown server-side syntax or validation failure leaves the file untouched. On invalid_config or unavailable disable saving until refreshed. On unknown_method keep the form read-only without retrying through configure. A bot_settings_saved response confirms persistence only. Read again before another edit and verify reload separately. Never automatically reapply a stale draft.

## Optional animation control

A newer operator form adds an optional `settings.avatar` object. Its presence enables editing a built-in animation. Absence means unsupported, including on description-only servers. Within that object, `value` is the saved identifier or null for no animation. The server derives `choices` from the bot configuration schema. Offer only choices the client understands. Preserve an unfamiliar value until the owner explicitly replaces it. Do not infer support from a contact icon or from a local schema.

Send one `set_avatar` edit with a literal identifier from choices or one `clear_avatar` edit without a value. The same revision, connection, role, conflict and reload rules apply. An unknown identifier, path, URL or empty string cannot change the file. Mixed batches require the explicit capability below. Clearing removes only the animation. The poster remains local and write-only. Changing an animation never changes contact visibility. The directory projects an icon only where the contact is already visible.

This extension enables two independent controls out of 21. Without atomic save support, submit only a single-field draft and reload before another. The accompanying coverage fixture derives field metadata from the bot schema for client tests. It contains no installed values and grants no access.

## Saving description and animation together

Only a successful owner snapshot offering both the avatar control and `atomic_description_avatar: true` permits a combined save. Missing or false means unsupported. Keep the draft and explain that this server cannot save both together. Never split it into two requests. Single-field editing remains available according to the capabilities above.

Submit one `save_bot_settings` with the original revision and exactly one description and one avatar operation in either order. Each can independently set or clear. Repeated fields, unknown operations, mixed unsupported controls and invalid values fail the entire request. A submitted save consumes the revision. Refresh after an error or an ambiguous response. A competing edit, including a change outside the projection, invalidates the entire draft. Successful writes replace one bot file once and record one change. Running state still needs to reload.

The server retains settings the client cannot see, including local poster paths. An unknown server-side schema key prevents editing and leaves the original intact.

### Remaining controls

| Keys | Next gate |
| --- | --- |
| model, model_options | Resolve installed profile and option constraints, distinguish inherited from explicit values, and warn when a standing thread would be replaced. Do not offer arbitrary option values from a static schema. |
| instructions | Required private prompt. Decide whether the owner form may reveal it and define a replacement preview before enabling it. |
| id | Identity remains read-only. |
| avatar_still, soul | Keep local paths and file contents outside this projection. |
| contact, internal_senders, permission_mode, all ten access keys | Require separate authorization, graph and disclosure review. Never extend this two-field capability to these controls. |

## Model validation before editing

Keep `model` and `model_options` disabled in the conditional form. A running thread describes its current selection. It cannot reconstruct the original bot file. In particular, option values in a running selection are strings, so their original TOML types are lost.

| Saved setting | Interpretation when the daemon declares the bot |
| --- | --- |
| Model absent or empty | Use the default profile and model |
| Explicit profile/model | Require that profile on this server. A slash inside the model name is allowed |
| Options absent | Inherit the full default option map, even with an explicit model |
| Explicit options | Replace the entire map. An empty map clears inherited options |
| Malformed values or unregistered profile | Refuse the new declaration. A previously running bot can still show the older selection |

A profile listed by `describe_server` tells the editor which harness is registered. The list does not validate arbitrary model names or provider option combinations. A model change within a profile can update the existing standing thread. Changing the profile archives the old thread and creates a new standing thread for the same bot. Warn before committing, then resolve the bot UUID on the same authenticated server after reload. Wait for the new thread and its expected profile before resuming. Never send to the cached thread or replay a pending message automatically. Never test support by changing a real bot or invoking a provider. Keep permission, tool and access settings separate.

### What the editor can verify offline

Use the connected daemon's registered profiles. A disabled profile or a profile whose required key file is missing can appear in configuration but be absent from that list. Do not request credentials, enumerate key files or probe a provider. A registered profile can accept an unfamiliar model name and option into a declaration even when the provider cannot run them. Label this state **Profile available. Model and options unverified.** If the current profile is missing, keep the saved choice and show **Profile unavailable on this server.** Never substitute the first profile.

An option can be a string, Boolean, signed 64-bit integer or float. Preserve unknown keys and their original types. For example, the string `"2"`, integer `2` and float `2.0` can all appear as `"2"` on the running thread. A client must never serialize that view back as the saved map. An explicit value equal to today's default is still an override. The offline cases in `crates/botd-server/tests/fixtures/editor-model-validation.json` distinguish these states.

### Explaining a future change

Determine the effective destination after inheritance, including when clearing a model. If saved and active settings disagree or the destination cannot be established, keep the draft and withhold confirmation. Otherwise preview the effect before offering a save.

- For a different profile, show **Changing profiles starts a new conversation. Your current conversation will be archived. Its messages won’t move to the new conversation.** Offer Cancel and Change profile. Never send a draft on confirmation.
- For a model or options change on the same profile, show **This changes how the bot handles future turns in the current conversation.** Recheck the active settings after reload.
- When resetting options, distinguish **Use server defaults** from **Clear all options**. The latter overrides defaults with an empty map.

These requirements apply to editors that offer model changes. The conditional form supports preview only. It cannot save a model or verify a provider.

## Previewing a model change

Only an identified configure operator with a fresh owner form may send
`preview_bot_model`. Send the bot UUID, the form's `expected_revision` and
one `choice`. Use `{"action":"select","model":"profile/model"}` for a proposed
model, `{"action":"inherit"}` to follow the daemon default or
`{"action":"options_only"}` to check the effect of changing options alone.
Never send option values, prompts, keys or a replacement file. A selection
must have a registered profile and a nonempty model name, at most 8,000
characters together with no control characters.

A successful response contains only `kind: bot_model_impact`, the same `bot`
and `replace_thread`. Match the request ID and bot. Discard replies for a
previous draft, revision or connection. If true, show **Changing profiles
archives this conversation and starts a new one. Its messages won’t move.**
Otherwise show **This choice keeps the current conversation. Future turns
may behave differently.** Always label the model and options unverified.
This predicts thread impact at read time only. It grants no save capability,
calls no provider, and does not consume the revision. Keep model editing
disabled even after a successful preview.

An observer, agent or unidentified caller cannot preview. A mismatched or
outdated form, changed file or defaults, or an active model inconsistent with
the saved selection requires a refresh. A missing standing thread or profile
makes preview unavailable. An invalid choice is refused. On any error discard
the prediction. On disconnect or `unknown_method`, keep this feature disabled.
Never fall back to a write, a provider probe or an inferred prediction.
