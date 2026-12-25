# botd scheduling and approvals

The `engine` package folds one ordered store log. The daemon serializes planning,
commit and projection updates. A plan alone grants no authority.

## Commit a command

1. Restore from committed envelopes with `engine.restore(rows)`. Each JSON row
   contains `sequence`, `stream`, `version`, `schema_version: 4` and `payload`.
   Supply the same log ID and host throughout. Store timestamps use milliseconds.
2. Authenticate the caller and check the durable receipt before planning a retry.
   Call `state.plan(body)` with a Wire request body. The returned stream,
   expected stream version, payload rows and rejection map to a single store batch.
   Preserve the client command ID. Internal work can supply its own derived ID.
3. Map `plan.effects()` to the same batch, adding the authenticated origin.
   On conflict reload and replan. On uncertain commit read the receipt. Build
   the final accepted cursor from the receipt. Never dispatch on a rejection,
   duplicate, empty batch or replay.
4. Apply committed envelopes with `state.apply(rows)`. For shell subscriptions
   apply one envelope and immediately call `state.event(row)`. Use
   `state.snapshot("")` for the shell or pass a thread UUID for its transcript.
   The replay cursor and every stream version must advance without gaps.

`send_message` requires string `text`. Optional `attachments` must be an array of
objects with string `name`, `media_type` and `hash` (`sha256:` plus 64 lowercase
hex digits). Blank text requires an attachment. Retries compare decoded text
and ordered attachments. Omission and an empty array are equivalent.

## Work and recovery

Recover in-flight turns from `state.runnable()` with `state.recover(thread)`
before accepting new work. Commit each nonempty batch before checking for the
next. Drain `state.follow_up()` one batch at a time. Bound unattended retries
and back off on failed deliveries. Check current bot access independently
before calling `state.worker(parent, decision)` for an approved worker.

Use `state.start(thread)` for the queue head. After committing and applying that
start, `state.ready(thread)` returns the prompt, profile, project root, trust
flag and a profile-matched resume ID. Claim the effect before invoking the
adapter. Only feed supervised facts to `state.fact(thread, payload)`. Resolve
a permission against the live thread, turn and request ID. A crash after a
claim cannot establish whether an external action ran. Recover the interrupted
turn without resending the old prompt or permission to another process.

## Verification

Run in this directory with Blood 0.0.22 and Clang 16 or newer.

```sh
blood check
blood test --engine vm
blood test --engine native
bash verify/compare.sh
git fetch origin 637ce5c19d2b8d156d00114a9a3625bf673864f6
python3 verify/test_postgres.py
```

The comparison needs the repository test toolchain, Python 3 and local
PostgreSQL binaries. Leave BOTD_TEST_DATABASE_URL unset for a disposable
cluster. The native store test requires libpq and uses its own local socket
and disposable databases. No provider is needed.

Coverage includes task submission to a named bot, task ordering and cancellation,
session turns, choice and question requests and the approved start_worker path
without preset or project overrides. Other gated tools, provider execution,
host policy, transcript windowing and the complete set of historical event
families are outside this package's verified coverage. Keep existing serving
paths available until the composed daemon is qualified.
