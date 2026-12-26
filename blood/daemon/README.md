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
store=a015c8f005d2f2d2fe20e5c79ce2e932e8151468
git fetch origin "$store"
schema=$(mktemp)
git show "$store:blood/store/initialize.sql" > "$schema"
python3 test_wire_isolated.py "$schema"
python3 test_tasks.py "$schema"
```

The test uses a fresh temporary cluster, local sockets only and a non-superuser schema owner denied advisory locks. Use a short checkout path to fit the UNIX socket limit. The synthetic launcher starts the fixture under PID 1 to make the ancestry reproducible. It tests rejection of a marked peer, then verifies operator access before testing invalid hellos. A forbidden response in a positive control means peer verification failed. Keep the checks enabled.

For a manual check, set HOME and all XDG roots to private test directories. Set BOTD_DATABASE_URL to a libpq connection string for an isolated initialized test database. Run `./botd serve`, then `./botd status` from the same environment. The socket is `$XDG_RUNTIME_DIR/botd/server.sock`, falling back to `$XDG_STATE_HOME/botd/run/server.sock`. The instance lock is `$XDG_DATA_HOME/botd/server.lock`. Terminate the foreground process with SIGINT or SIGTERM.

## Local contract

Only verified local operators can connect. The daemon rechecks authority before requests and protected writes. It holds the data lock and the separate 0600 `owner.lock` in the private state directory `botd/processes` from before restore through shutdown. The daemon is the only writer. Restart after a store disconnect or unexpected log advance and retry with the same command ID.

`read_task` returns the shell summary and committed [task detail](../../docs/specs/wire/frames.md#tasks) for a local operator. Each read scans the event log in pages.

Wire v1 returns committed receipts, including rejections and empty ranges. `item_output` reads the committed command or tool result by thread and item. `inspect_turn` returns `turn_observation` with status `unavailable` until live evidence exists. Without host configuration messages stay queued.

## Synthetic dispatch

Run `python3 -B test_dispatch.py` with Blood 0.0.22, PostgreSQL 17 tools, Clang and libcurl 7.83+ headers. On macOS set `PATH="$(brew --prefix postgresql@17)/bin:$PATH"` and export `LIBRARY_PATH="$(pg_config --libdir)"`. The check builds the pinned gate, Heme 4516754 and daemon. It uses disposable SQL, local Wire and synthetic Chat. Run the separate follow-up check below for correlated prompts.

- Set `BOTD_HEME_ROOT` to a private absolute directory. Set `BOTD_HEME_GATE` and `BOTD_HEME_BIN` to trusted absolute executables outside it.
- Set `BOTD_HEME_PROFILE` and `BOTD_HEME_MODEL` to match the session. Set `BOTD_HEME_PORT` for unauthenticated HTTP on 127.0.0.1. Partial configuration fails startup.
- Trust the project. Use a fresh session with `approval_required`, exactly `["read"]` tools and a text prompt. The default supports one active process, one prompt per binding and up to one read. No resume, provider discovery, credentials or remote listener.

The daemon claims the start and syncs the gate leader, group and kernel start identity before release. Registration covers only this supervised path. Before binding Wire, restart checks the pending claim, configured program, owner, group and Linux or Darwin start identity before stopping a surviving group. Incomplete records or unverifiable exits block restart. Use a reaping init. Recovery settles claimed work without resending prompts or answers.

### Synthetic follow-up

Run `python3 -B test_daemon_followup.py` from this directory. It builds the locked daemon and gate with Heme 4516754, then checks two prompts, separate approvals, cancellation, recovery, revocation and the 30-second idle timeout in disposable clusters.

Only `BOTD_HEME_FOLLOWUP=1` opts in. The same worker can take one additional prompt after a successful settled answer if both peers negotiated turn correlation. The launch reserves two inbox messages, four assistant messages and two permission IDs total. Each read needs its own decision. A different thread waits while the single worker is parked.

Settlement retires the first claim before reuse. The daemon checks the original scope and process identity, claims the new start, syncs the registration for that turn and commits running before sending. Without a pending claim, restart waits for the parked worker to exit on EOF and refuses an uncertain exit. Closed bindings stay queued on later prompts. There is no process resume.
