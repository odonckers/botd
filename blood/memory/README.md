# Scoped memory attachment preview

Run a standalone Blood client with botd offline, then inspect the committed
edit through a real local daemon. The daemon uses its existing Wire curation
API and Rust memory transport. Its configured memory socket belongs to a
read-only Blood adapter that calls the pinned public memlib SDK against
memd. This is an opt-in experiment for synthetic data on Linux.

## Reproduce

Use a non-root account, [Blood 0.0.22](../../.github/workflows/botd-ci.yml),
Clang 16+, Git, jq, Python 3.10+, the repository Rust toolchain and PostgreSQL
16+ server tools on PATH. Use a short local temporary directory for Unix
sockets. From the repository root run

```sh
export PATH="$(pg_config --bindir):$PATH"
bash blood/memory/qualify.sh
```

The script verifies the locked memlib 0.1.0 package at
`15eea5d7e0e118b1c6e65a66495ed8d8cc629109` and builds both memd and the Rust
reference from `odonckers/memd` at
`6177432d261918addc4fb81d694042693af026f4`. Only the build needs network
access. CI checks and builds the Blood package. The live test is opt-in.
To repeat just the test with already built executables, pass their paths in order.

```sh
python3 -B blood/memory/test_attachment.py "$PREVIEW" "$MEMD" "$BOTD_MEM" "$BOTD"
```

## Interface

Set `PREVIEW` to a private absolute output path. Build with `(cd blood/memory && blood pkg fetch &&
git diff --exit-code HEAD -- package.lock && blood pkg fetch --frozen && blood check &&
blood test --engine vm && blood build -o "$PREVIEW")` in a disposable
environment. The executable takes `SOCKET AGENT OPERATION ARGS...` with
`MEMORY_TEST_TOKEN` set to a synthetic grant. The harness generates these
values in private temporary homes and clears inherited service environments.

| Operation | Arguments | Result |
| --- | --- | --- |
| create | text | fact with UUID, mind, kind and content |
| read | UUID | record |
| edit | UUID and text | updated record |
| recall | query | matching records |
| prime | text | SDK projection of Priming layers and decision ID |
| attach | absolute listen socket | serve discovery, list, search and read for one bot |

Standalone operations print SDK JSON on success, exit 2 with the rejection
code on a protocol rejection and exit 1 on other failures. They never open
memory files. The SDK negotiates [Memory 0.1](../../docs/specs/memory.md)
and Priming 0.6-draft before sending scoped requests.

The adapter listens on a mode 0600 same-UID socket. For data requests it
requires the declared Memory-Agent and a separate synthetic bearer from
`MEMORY_TEST_INGRESS`. It calls `Client.exchange` with its own scoped grant
to retain the full response fields required by botd. The daemon gets only
list and read capabilities. memd owns storage, recall and grant checks.
The harness declares an idle bot with a required profile pointing at
`/usr/bin/false`, disables local host autostart and runs no provider turns.

## Evidence and rollback

1. With botd stopped, create a fact and check that two owners using the same
   agent name cannot recall or read each other's data or exchange tokens.
2. Back up the seed and restore it into a separate home. Exercise the same
   SDK calls against Blood and Rust. Compare UUID, mind, Markdown, recall
   before and after editing, and Priming projections. Check each generated
   decision ID as UUIDv7 before excluding it from equality. Revoke access,
   require denials for read, edit, recall and prime, then restart and check
   denial before regranting.
3. Rotate to a reader grant and start `botd serve` with managed PostgreSQL.
   Check `botd memory list scout`, search and short-ID show through the
   adapter. Verify a live revocation and regrant in the SDK status trace.
4. Restore the committed backup into a fresh home and compare the record
   and Priming. The final phase of the same command stops Blood, runs
   `botd-mem serve` on the original fixture and starts a fresh daemon with
   `memory.server` pointed directly at that Rust socket. Compare show output
   including both timestamps, ignoring only fractional trailing zeros
   (for example `.08Z` and `.080Z`). Temporary homes are removed on exit.

For rollback, rerun the command above to exercise direct Rust reattachment.
Omit the preview entirely for normal use. No installed config, store,
daemon binary or release default changes.

## Remaining qualification

- Replace the temporary Rust daemon transport and single-client adapter
  after qualifying native Blood Wire curation, writes, turn-time Priming,
  error and identity handling, bounded waits and concurrent callers.
- Keep production credentials, TLS and database authentication in Rust
  pending separate security and interoperability checks. Local generated
  grants in private directories only test the scoped socket path.
- Rust still supplies offline backup and restore and the reference service.
  Qualify Blood recovery, interrupted writes and broader multi-record and
  multi-owner fixtures before retiring those paths. This test covers one
  edited fact and SDK projections. Full protocol parity remains open.
