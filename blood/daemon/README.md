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
)
git diff --exit-code -- package.lock qualification/package.lock
```

Fetch first so the compiler can record provenance in a new home. The second fetch checks the lock. Use the initialization script from the exact store revision in the lock.

```sh
store=9b99f906bc443d5b99844756c96aeeaa31d5d351
git fetch origin "$store"
schema=$(mktemp)
git show "$store:blood/store/initialize.sql" > "$schema"
python3 test_wire_isolated.py "$schema"
```

The test uses a fresh temporary cluster, local sockets only and a non-superuser schema owner denied advisory locks. Use a short checkout path to fit the UNIX socket limit. The synthetic launcher starts the fixture under PID 1 to make the ancestry reproducible. It tests rejection of a marked peer, then verifies operator access before testing invalid hellos. A forbidden response in a positive control means peer verification failed. Keep the checks enabled.

For a manual check, set HOME and all XDG roots to private test directories. Set BOTD_DATABASE_URL to a libpq connection string for an isolated initialized test database. Run `./botd serve`, then `./botd status` from the same environment. The socket is `$XDG_RUNTIME_DIR/botd/server.sock`, falling back to `$XDG_STATE_HOME/botd/run/server.sock`. The instance lock is `$XDG_DATA_HOME/botd/server.lock`. Terminate the foreground process with SIGINT or SIGTERM.

The daemon accepts local operators, serves Wire v1 status, snapshots and thread replay, and commits supported commands to PostgreSQL. The probe uses botlib to attach to a session. Queuing a message does not establish that a harness ran. This target has no provider or network listener configured. Keep it separate from an installed service and its data.
