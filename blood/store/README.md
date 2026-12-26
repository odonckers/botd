# botd PostgreSQL store

The `botd_store` package uses Blood 0.0.22 and platform libpq on Linux and
macOS. Use PostgreSQL 16 or later, a UTF8 database, fsync and full page writes.
The daemon owns the data directory's exclusive `server.lock` and one linear
`Store`. The database owner needs access to the store tables. No advisory
lock grant is needed.

## Verify

From this directory with Blood, Clang, Python 3 and PostgreSQL 17 on PATH,
run as an ordinary user. The drill finds the binaries and libraries through
`pg_config`. It clears inherited PostgreSQL settings, creates a temporary
SCRAM cluster on a private Unix socket and uses synthetic fixtures.

```sh
blood check
blood test --engine vm
blood test --engine native
blood lint
(cd admin && blood check && blood lint)
python3 test_store_recovery.py
```

The VM exercises pure checks. The separate native consumer exercises libpq,
blocked and killed writers, receipt recovery, WAL restart, projections,
attachments and restore. The catalog check compares the initialized database
with the pinned [format](../../crates/botd-store/tests/golden/schema.txt).

## Daemon port

Use a Git dependency pinned by full commit, path `blood/store`, with
`allow_ffi: true`. Set `LIBRARY_PATH` to include `pg_config --libdir` when
linking. Wire `provide { botd_store.Pg }` in the root. All operations except
close can fail with `botd_store.Error`. Supply trusted libpq conninfo with
a connection timeout. Keep credentials out of arguments and logs. Use
a private Unix socket or authenticated TLS with server verification.
Initialize only a new empty database with
`psql -Xv ON_ERROR_STOP=1 -f initialize.sql`. Existing stores must already
have durable schema 5 and event metadata 4.

* Call `open(conninfo)`, arrange `defer { s.close() }` and retain the log UUID
  from `s.head()`. High water is zero for an empty log. Read
  `s.replay(log, after, limit)` in ascending pages of 1 to 4096 events.
  Positions are exclusive. Envelopes include log_id, sequence, stream, version,
  command_id, recorded_at, schema_version, origin and payload. Replay presents
  event versions 1 through 4 as version 4 without rewriting stored text.
* The engine validates and folds decisions. Supply one canonical
  `project:<uuid>`, `thread:<uuid>` or `bot:<uuid>` stream per Batch, a UUID
  command_id, expected stream version, UTC recorded_at in milliseconds,
  authenticated origin JSON text, encoded event strings and optional effects.
  A rejection is encoded JSON text with no events or effects.
* `s.commit(log, batch)` locks botd_write_lock before reading counters. It
  commits events, derived rows, effects and the receipt together. Accepted
  ranges are half-open, including empty ranges. A rejection has zero bounds.
  A retry returns the original receipt with duplicate set. Check
  `s.receipt(log, stream, command_id)` before replanning a retry. Taken
  indicates a command collision. On Conflict reload the stream. On Busy
  retry with bounded backoff. On Unknown or lost connection close, reopen,
  verify log identity and recover the same command ID before doing more work.
* For cancellable work use `s.commit_if(log, batch) { still_allowed() }?`.
  The guard runs once after the writer lock and log check, before append.
  Keep it short and return false on any recheck error. False rolls back and
  returns `.None`. True continues the normal commit and returns `.Some(receipt)`.
  Store errors propagate. Cancellation after the guard cannot stop the write.
* Page `s.pending(log, after, limit)` by effect position. A marked claim
  blocks another attempt with that marker. Reconcile the external outcome
  before clearing a marker. Commit the target command with the effect UUID
  to settle it. A receipt alone cannot guarantee external exactly-once delivery.
* `s.rebuild(log)` replaces only the seven derived tables in one transaction.
  Use it for stale version 0 with existing version-6 table layouts. Replay or
  SQL failure rolls back the rebuild. Older durable schemas need separate
  qualification. Peer task submission and activity recording are outside this
  local commit port. PostgreSQL JSON extraction can refuse escaped NUL in
  projected transcript fields. Keep the original log and stop on failure.

## Offline backup and restore

Build the maintenance command in `admin` with `blood build -o .blood/store-admin`.
Use a trusted PostgreSQL toolchain and an explicit libpq environment including
`PGHOST` and `PGDATABASE`. Keep the daemon stopped. The database server must
be running. Use absolute paths and private, operator-owned directories.

```sh
admin/.blood/store-admin backup "$NEW_BACKUP" "$SOURCE_DATA"
# Select a separate empty database and fresh data directory before restoring.
admin/.blood/store-admin restore "$NEW_BACKUP" "$DEST_DATA" "$PWD/admin"
```

The backup directory must be new. Keep `database.dump`, `attachments/` and
the private `manifest` together. Version 2 checks the dump SHA-256 and exact
attachment inventory before decoding SQL. Inside the transaction, restore
compares source metadata, table counts and a deterministic SHA-256 digest
of every command receipt and event envelope. This includes stream ranges,
rejection text and original payload text. Other tables have count checks
only once the dump checksum changes.

Trust the source and protect the original manifest. Anyone who can rewrite
the entire inventory can replace the checksums. Dumps can execute SQL.
Allow temporary tables and room for decoded SQL and sorting. A rollback can
leave verified attachments for retry. Keep the source until verification.

Schema 5 accepts event rows 1–4, including null origins, with event metadata
4 and read model 6 or 0. Rebuild version 0 before writing. For version 1 or
manifestless archives, use the original trusted restore tool in isolation,
verify against the source and make a new backup. Missing empty or rejected
commands cannot be reconstructed from events.
