# One supervised ACP turn

Use Blood 0.0.22 on POSIX. Pin `supervisor` at `blood/supervisor` with
`caps: [.Process, .Clock]`. Match the engine and ACP pins in package.lock.
Build the gate from that same revision and install it outside projects in
a directory protected from worker writes.

```sh
(cd gate && blood build -o botd-gate)
```

## Daemon contract

1. One daemon owns the store, projection and process ledger. Recover active
   turns before accepting work. For a queued turn commit `state.start(thread)`
   with its effects, apply the fresh envelopes, and claim the matching
   `harness.start_turn` once. Never dispatch duplicates or replay. Use a
   stable claim marker across restarts. On uncertainty reconcile receipts.
2. Take `ready` from `state.ready(thread)` and `start` from that thread's
   committed turn_starting payload. Resolve `Profile { name, root, gate,
   command, args, env, mode }` from trusted host policy. Verify executable
   identity, canonical paths, project access, fixed model and tool constraints
   before launch. Refuse unsupported settings. No default profile or trust.
   Use approval_required with an approval-enforcing modeless agent (empty
   mode) or read-only mode. Allow only necessary nonsecret KEY=VALUE entries.
3. `supervisor.open(thread, ready, start, profile)` starts only the trusted
   gate in the project with BOTD_AGENT=1. The gate waits on a private pipe.
   Under the ledger lock durably register `live.pid()`, `live.pgid()`,
   kernel start identity, server, thread and intended program before
   `live.begin()`. On registration failure close without release. The gate
   receives argv and env, adds BOTD_AGENT=1 and replaces itself with execve.
   PID and group stay fixed. No shell or inherited environment.
4. Budget one `live.poll()` per tick across workers, including idle ticks.
   A bridge read may wait 5 ms. For each Update.rows payload, plan with
   `state.fact(thread, payload)`, commit and apply before the next. Feed
   fresh applied rows to `live.committed(thread, payload)`. Binding precedes
   turn_running, which sends the prompt once. A matching resume binding
   needs no new row. Forward transient delta only with client credit.
5. While waiting, keep polling and serving clients. Authenticate and commit
   answers and interrupts normally. Claim their effects before delivery to
   the same live turn. Never synthesize approvals or transfer pending requests.
6. On stop process final rows first. On any error, timeout or shutdown,
   stop dispatch. Revoke grants, consume `live.close()`, retire the reaped
   ledger entry and commit/apply `state.recover(thread)` to settle. Reap
   verified stale groups at daemon startup. Never retry a claimed prompt.
   Setup allows 30 s, a turn 30 min including approvals, cancellation 250 ms.

## Verify

Run from this directory with Clang 19. Native tests use an in-process
engine with synthetic envelopes and real subprocesses. The daemon supplies
database durability, authorization and registration.

```sh
blood pkg fetch && blood pkg fetch --frozen
blood check && blood test --engine vm && blood test --engine native
blood lint
bash qualify.sh
```

On Linux set HEME_LAB to the absolute
[TestLLM lab](https://github.com/odonckers/heme/blob/baef1625b3b6c22f0d65c4f2a3c4d8d25b55838e/runner/acp/README.md)
through the heme-acp build. For loopback Chat tests set HEME_SOURCE to a clean
[Heme checkout](https://github.com/odonckers/heme/blob/88c3327acb1970b90339f2b7a55e708227a4c246/runner/runtime/README.md)
at that revision with Python 3.11+ and libcurl headers. Rerun `bash qualify.sh`.
