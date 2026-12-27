---
name: verify
description: End-to-end verification driver for the pure-Blood botd workspace across typechecking, VM tests, native daemon builds, and live Wire v1 checks against a disposable PostgreSQL cluster.
---

# Verify botd

Use this skill to verify `botd` from the repository root using the pinned Blood `0.0.22` toolchain and a disposable PostgreSQL 17 cluster. Every run builds binaries into a temporary directory under `/private/tmp` (macOS) or `/tmp` (Linux), initializes an isolated PostgreSQL cluster on a private Unix socket, runs Wire v1 and task checks, and cleans up on exit without leaving build artifacts in the repository.

## Prerequisites

- Blood `0.0.22` on `PATH` (typically `$HOME/.local/bin`).
- PostgreSQL 17 (`initdb`, `pg_ctl`, `psql`, `pg_config`, and `libpq`) on `PATH`.
- On macOS, export `LIBRARY_PATH="$(pg_config --libdir)${LIBRARY_PATH:+:$LIBRARY_PATH}"` when running `blood build` directly. `tests/verify.sh` sets this automatically.

## Full Suite

Run the repository verification script from the root:

```sh
bash tests/verify.sh
```

This executes:

1. `blood pkg fetch --frozen` (verifies pinned external dependencies `botlib` and `memlib` against `package.lock`).
2. `blood check` (typechecks the entire workspace including `daemon/qualification`).
3. `blood test --engine vm` (runs all workspace VM tests).
4. Builds `daemon.main`, `probe.main`, and `probe.fixture` into a temporary directory.
5. Runs `daemon/test_wire_isolated.py store/initialize.sql` against a disposable PostgreSQL cluster with `BOTD_BIN` pointing at the temporary build.
6. Runs `daemon/test_tasks.py store/initialize.sql` against a disposable PostgreSQL cluster with `BOTD_BIN` pointing at the temporary build.

## Targeted Checks

Check locked dependencies and VM tests only:

```sh
blood pkg fetch --frozen
blood check
blood test --engine vm
```

Build the daemon binary without running live PostgreSQL checks:

```sh
LIBRARY_PATH="$(pg_config --libdir)${LIBRARY_PATH:+:$LIBRARY_PATH}" \
  blood build daemon.main -o /private/tmp/botd
```

## Store Recovery Drill

When verifying PostgreSQL store backup/restore and catalog parity directly against `tests/golden/schema.txt` and `tests/golden/events-v4.json`:

```sh
LIBRARY_PATH="$(pg_config --libdir)${LIBRARY_PATH:+:$LIBRARY_PATH}" \
  python3 -B store/test_store_recovery.py
```

## Proof Standards

- Always verify from the real compiled `daemon.main` binary against a freshly initialized PostgreSQL cluster.
- Keep `git status --short` free of untracked build binaries or temporary socket directories.
- Never run live checks against a shared or production database.
