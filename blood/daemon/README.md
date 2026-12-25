# Local botd qualification

Use Blood 0.0.22, Clang 16 or later, Python 3.9 or later and PostgreSQL 17 with libpq. On macOS, use the Xcode command line tools and put the Homebrew PostgreSQL 17 bin directory first on PATH. From the repository root, run the following in a fresh checkout.

```sh
cd blood/daemon
export LIBRARY_PATH="$(pg_config --libdir)${LIBRARY_PATH:+:$LIBRARY_PATH}"
blood pkg fetch
blood pkg fetch --frozen
blood check
blood test --engine vm
blood test --engine native
blood build -o botd
(
  cd qualification
  blood pkg fetch
  blood pkg fetch --frozen
  blood build -o probe
  blood build probe.fixture.main -o fixture
)
git diff --exit-code -- package.lock qualification/package.lock
```

Fetch first so the compiler can record provenance in a new home. The second fetch checks the lock. Use the initialization script from the exact store revision in the lock.

```sh
store=ad57c23dc70b88ccdd6d53c46efc0a2f8a9efb4e
git fetch origin "$store"
schema=$(mktemp)
git show "$store:blood/store/initialize.sql" > "$schema"
python3 test_wire_isolated.py "$schema"
```

The test uses a fresh temporary cluster, local sockets only and a non-superuser schema owner denied advisory locks. Use a short checkout path to fit the UNIX socket limit. The synthetic launcher starts the fixture under PID 1 to make the ancestry reproducible. It tests rejection of a marked peer, then verifies operator access before testing invalid hellos. A forbidden response in a positive control means peer verification failed. Keep the checks enabled.

For a manual check, set HOME and all XDG roots to private test directories. Set BOTD_DATABASE_URL to a libpq connection string for an isolated initialized test database. Run `./botd serve`, then `./botd status` from the same environment. The socket is `$XDG_RUNTIME_DIR/botd/server.sock`, falling back to `$XDG_STATE_HOME/botd/run/server.sock`. The instance lock is `$XDG_DATA_HOME/botd/server.lock`. Terminate the foreground process with SIGINT or SIGTERM.

## Local contract

Only verified local operators can connect. The daemon rechecks authority before requests and protected writes. It holds the data lock and the separate 0600 `owner.lock` in the private state directory `botd/processes` from before restore through shutdown. The daemon is the only writer. Restart after a store disconnect or unexpected log advance and retry with the same command ID.

Wire v1 returns committed receipts, including rejections and empty ranges. `item_output` reads the committed command or tool result by thread and item. `inspect_turn` returns `turn_observation` with status `unavailable` until live evidence exists. Without host configuration messages stay queued.

## Synthetic dispatch

Linux only. Build the gate from the supervisor revision in package.lock and Heme from odonckers/heme at 88c3327acb1970b90339f2b7a55e708227a4c246 with `bash runner/runtime/build.sh /absolute/path/to/heme`. Configure only a disposable project and a synthetic Chat endpoint.

- Set `BOTD_HEME_ROOT` to a private absolute directory. Set `BOTD_HEME_GATE` and `BOTD_HEME_BIN` to trusted absolute executables outside it.
- Set `BOTD_HEME_PROFILE` and `BOTD_HEME_MODEL` to match the session. Set `BOTD_HEME_PORT` for unauthenticated HTTP on 127.0.0.1. Partial configuration fails startup.
- Trust the project. Use a fresh session with `approval_required`, exactly `["read"]` tools and a text prompt. This path supports one active process, one prompt per binding and up to one read. No resume, provider discovery, credentials or remote listener.

The daemon claims the start, records the gate leader, group and Linux start identity under the ledger lock, then releases the executable. Registration is local to this supervised path. There is no general worker registry or orphan killer. Incomplete records and groups whose exit cannot be verified block restart. Use a reaping init. Recovery settles interrupted work without resending prompts or answers. A queued message or a claim alone does not establish completion.
