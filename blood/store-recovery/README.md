# Single-writer recovery drill

A writer can lose its connection after PostgreSQL commits but before the caller
receives an answer. Repeating a rename blindly could record the same intent
twice. This opt-in evaluation uses Blood to choose between appending one event,
recovering a receipt and refusing an inconsistent history. The
[Rust integration test](../../crates/botd/tests/store_recovery.rs) checks the
plan against the pinned store and exercises rollback through the daemon.

## Reproduce

Use a clean checkout based on `1065fdfe7819180f5057f168448a0711cd7507e4`.
Run as a non-root user with the repository's Rust toolchain, PostgreSQL 16+
(server, initdb, pg_ctl, pg_dump and pg_restore from one installation on PATH),
Clang 16+ and Blood 0.0.22. The [Linux job](../../.github/workflows/botd-ci.yml)
pins the compiler archive and checksum. Use a short absolute temporary directory
to fit Unix socket paths. From the repository root run

```sh
(
  cd blood/store-recovery
  blood check && blood test --engine vm && blood lint &&
    blood build -o .blood/plan &&
    blood run -- lab-log lab-log 1 thread-a rename 1 '1 thread-a 1 create'
)
cargo test --locked -p botd --test store_recovery -- --ignored --exact recover_store --nocapture
jq -c '[.host,.log_id,.sequence,.stream,.version,.schema_version,.payload.type]' blood/store-recovery/.blood/history.jsonl
```

The example prints `append 2 2`. The test requires a working database and daemon.
It creates two private homes, runs managed PostgreSQL on local sockets with
SCRAM and full commit durability, and drops the temporary tree on exit.
It accepts no database URL. No model calls or agent turns are needed.

The [Blood store recovery workflow](../../.github/workflows/blood-store-recovery.yml)
runs the package checks and native append and retry cases as `store-recovery`
when the package, drill or workflow changes. The PostgreSQL drill stays opt-in.

## Contract

The planner receives positional arguments
`expected_log live_log after stream command high_water [row ...]`.
Each row is one argument containing `sequence stream version command` with single
spaces. The Rust caller supplies typed IDs as strings and canonical decimal
positions from one repeatable-read snapshot. IDs are opaque to Blood. No
credentials, event contents or SQL cross this boundary.

* A cursor pairs a log ID with the last global sequence, zero for an empty log.
  A stream version counts events in one stream. Both counters start at one
  for the first event. A command ID denotes one immutable operation.
* The complete prefix must match the live log and high-water mark. Sequence and
  stream version must advance by one. Each command can appear once in this drill.
* `append S V` predicts the next global sequence and stream version.
  Rust checks the expected position, missing receipt and loaded stream,
  then uses `Store::commit` and verifies the returned range and version.
* `committed S V` recognizes only the same command and stream at the tail
  immediately after the caller's cursor. Rust checks the durable receipt and
  returns without writing. Both successful plans exit zero.
* `reject` exits one. The caller must stop on any error or unexpected output.

The JSON Lines export for replay is published atomically after a successful
drill. Use only the file from a passing run. Each line holds `host` (lab),
`log_id`, `sequence`, `stream` (Rust `StreamId` display), `version`,
`schema_version` (4) and `payload` (the unchanged `Event::encode()` value).
The fixture uses two thread streams. A bot stream would use `bot:<uuid>`.
When the separate replay package is available, run from the repository root

```sh
history="$PWD/blood/store-recovery/.blood/history.jsonl"
(cd blood/replay && blood check && blood test --engine vm && blood run -- "$history")
```

## Faults and rollback

1. Commit a thread creation. A child takes the daemon's instance lock.
   A competing acquisition must fail. This excludes cooperative writers using
   the same data directory. PostgreSQL separately serializes write transactions.
2. Hold a SHARE lock on command_receipts. Observe the child's blocked receipt
   insertion after its event insertion. Kill the writer and terminate that
   backend before releasing the lock. Reopen and verify the original title,
   one event and no receipt for the rename.
3. Retry under the same command ID. Wait for an independent connection to see
   the committed receipt and kill the writer before it acknowledges. Reopen,
   recover the receipt and append the second thread at sequence 3.
4. Stop the cluster. Run the unchanged `botd backup` and `botd restore` into
   an empty home. Start `botd serve`, verify a second daemon exits with code 4,
   rename the original thread over Wire,
   stop the daemon, and reopen the store. Compare the log ID and every
   recorded event in the original prefix, then check sequence 4, version 3
   and the new title.

Rollback of the evaluation requires only omitting this optional test and
package. The daemon, schema and release path are unchanged. A backup covers
commits through its snapshot only. Never restore over a live database.

## Remaining qualification

* Replace the Rust lock and transaction bridge only after independent checks
  of authenticated PostgreSQL, TLS, credential isolation, concurrent writers,
  reconnects, process loss, WAL recovery and power failure.
* Qualify Blood encoding, schema upgrades, multi-event batches, rejected and
  empty receipts, pending effects, read-model rebuilds and delayed retries.
  This bounded argv fixture reads the entire small log and assumes one writer.
* Qualify backup tooling, attachments and restore across supported versions.
  This drill tests one pinned daemon and synthetic threads. Full replay and
  supervision integration are separate checks.
