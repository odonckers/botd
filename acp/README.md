# ACP subprocess bridge

Use Blood 0.0.22 and a Git dependency on package `acp`, path `blood/acp`,
with `caps: [.Process, .Clock]`. The daemon owns one worker and one session
per live thread. The engine owns decisions. The bridge has no store.

## Drive a session

1. Dispatch only after committing a start and checking the trusted project,
   profile and tool constraints. Resolve the executable and argument vector
   from trusted configuration. Reject profiles whose tool restrictions the
   selected adapter cannot enforce.
2. Call `acp.open(command, args, cwd)` or `acp.open_env(command, args, cwd, env)`.
   The default environment is empty. The latter takes the complete approved
   `KEY=VALUE` vector. Use absolute paths for deterministic lookup. No shell
   parses the arguments. The worker discards stderr and exposes typed errors.
3. Register `worker.pid()` and `worker.pgid()` before authorizing peers. Both
   are u32. Revoke the registration before consuming the worker. Always call
   `worker.close()` on exit, including errors, unless using `interrupt` below.
4. Create `s = acp.session(thread)` with the canonical UUID. Send the result
   of `s.begin(cwd, resume, mode)`. An empty resume ID creates a session.
   Otherwise the bridge prefers ACP v1 resume, then load. Pass the exact
   authorized adapter mode ID, such as `read-only` for codex-acp. The empty
   mode is for approval-required, modeless agents. An unknown or missing
   mode fails before the prompt.
5. For each frame call `s.receive(frame)`. If a scoped HTTP MCP endpoint is
   authorized, call `s.receive_tools(frame, url, token)` for the initialize
   response. Only pass a trusted endpoint. This requires HTTP capability.
   Keep raw frames, environment, arguments and the session private. The
   bridge rejects decoded strings containing the complete endpoint token.
   A provider still controls its output. Apply daemon redaction before
   publishing content. Provision provider authentication through the trusted
   profile. Interactive login is outside this interface.
6. On readiness submit `s.binding(profile)` to `Engine.fact`. Commit and
   apply returned rows. For an explicit model or thinking level call
   `s.configure(model, thinking)` and process the returned step through
   readiness again. Each reply with `configOptions` replaces the full option
   list. An empty success acknowledges the requested change. Both explicit
   targets must match before prompting. Record the running turn and send
   `s.prompt(turn, intro, text)`. The optional intro is a separate text block.

## Optional ACP v1 turn correlation

Use `s.begin_correlated(cwd, resume, mode)` to offer
`params.clientCapabilities._meta["botd.sh/turnCorrelationV1"] = true`.
Only an echo of `true` at the same key under `result.agentCapabilities._meta`
makes `s.correlated()` true. Without an echo this entry point allows one
untagged prompt. Ordinary `s.begin` keeps its existing bytes and behavior.

For each newly committed and claimed prompt pass its canonical non-nil turn
UUID to `s.prompt`. The session rejects reuse. The agent must capture
`params._meta["botd.sh/turnId"]` at prompt admission and echo that string
from the originating work at the same path on every `session/update` and
`session/request_permission`. Never label events from the current prompt
at delivery. Preserve unrelated metadata. Results retain JSON-RPC IDs.

Missing or stale tags discard updates and cancel permission requests.
Malformed frames remain errors. Only a clean `end_turn` without pending
approvals permits another negotiated prompt. The owner must settle the prior
turn and recheck authority. Correlation grants no permissions and cannot
detect a peer deliberately mislabeling events.

## Frames and effects

`worker.send(frame)` accepts one JSON-RPC object without a newline.
`worker.poll()` flushes a partial write and returns at most one frame.
It waits up to 5 ms for pipe input. None means no complete frame yet.
Retry a Busy send after polling. All other worker and codec errors terminate
the session. Enforce overall handshake and turn deadlines in the daemon.
Frames have a 1 MiB limit. Text runs and retained tool output each have an
8 MiB limit. A turn supports 4096 distinct calls and 4096 permission
requests, with 64 requests pending at once.

| Step field | Consumer |
| --- | --- |
| send | Send this private frame when nonempty. |
| ready | Session setup or configuration completed. |
| rows | Submit each ordered schema-4 payload through the engine, committing and applying before the next. |
| delta | Forward a nonempty Wire delta subject to client credit. |
| stop | ACP stop reason. The rows already include turn_finishing. |
| fact | Compatibility copy of request_opened. Skip when processing rows. |
| update | Raw ACP update for local inspection. Never treat it as an engine fact. |

Only send `s.resolve(thread, payload)` for a freshly committed
`request_resolved` answer. Never dispatch replayed or duplicate rows.
Each pending request binds the thread, turn, JSON-RPC ID and offered choices.
The bridge derives request and item UUIDs using the existing botd namespaces.

For cooperative cancellation send `s.cancel()` and continue polling under
a deadline. For teardown, `worker.interrupt(mut s)` consumes the worker,
retries cancellation during a 250 ms grace period and aborts and reaps
the group on every path. It returns true for a matching cancelled reply.
The daemon handles interrupted turn recovery when tearing down.

## Verification

Run from this directory with Clang 16+ and Python 3 on PATH.

```sh
blood check
blood test --engine vm
bash qualify.sh
bash codex.sh
```

The first script stages native tests in a temporary directory. They run
a local echo process and an isolated Python peer. The second fetches only
the pinned codex-acp repository into a temporary directory and reads its
synthetic v1 command-approval recording. It never runs the recorded command.
Both remove their own temporary directory on exit.

For Linux TestLLM, stage the [Heme fixture](https://github.com/odonckers/heme/blob/c0040e4a2bf541f90961f51ff5c56ff1cd401cbe/runner/acp/README.md)
through the worker build at that revision. Use the exact Git pins in its
guide and install OpenCode with frozen dependencies and scripts disabled.
No reference daemon or database is needed for these tests. Set HEME_LAB
to the absolute trusted fixture directory containing heme-acp.

```sh
export HEME_LAB
bash qualify.sh
bash integrate.sh
```

The integration script stages the engine revision pinned in the script
and the local bridge in a disposable Blood workspace. It moves the shared
toolchain declaration to the workspace root. It exercises the engine with
synthetic envelopes, including a duplicate answer. No persistent store or
live provider is used.
