# Offline daemon replay

Reconstruct a small, documented subset of committed botd events in Blood.
The executable reads one synthetic file and writes a JSON projection to
standard output. It has no database, network, clock, process or scheduler
dependency. An approved call and a dispatched worker are separate facts.

## Run the comparison

Use Blood 0.0.22 from the [pinned CI job](../../.github/workflows/botd-ci.yml),
Clang 16+, jq, the repository Rust toolchain and PostgreSQL 16+ programs on
PATH. From the repository root run

```sh
(cd blood/replay && blood check && blood test --engine vm)
bash blood/replay/compare.sh
```

[The Rust test](../../crates/botd-engine/tests/replay.rs) starts two real
engines on independent temporary PostgreSQL databases. Only the harness
is scripted. Each host submits two ordered tasks, waits on a worker gate,
restarts with the same bot configuration, approves once and rejects a
conflicting answer. One worker is interrupted by cancellation. The other
answers a harness request and fails. A second restart exercises a plain
session. Rust counts the actual worker prompt in the harness log and checks
the committed worker ID. No provider, sibling checkout or live database is
needed.

The comparison interleaves streams from both hosts, replays the prefix
ending at an unanswered decision, compares two independent full runs byte
for byte and checks the resulting routes, grants, outcomes and checkpoints
against the capture. To keep a capture for another offline check, use Bash
from the repository root with a private temporary directory.

```sh
set -eo pipefail
work=$(mktemp -d)
cargo test --locked -p botd-engine --test replay replay_history -- --nocapture |
  sed -n 's/^REPLAY //p' > "$work/history.jsonl"
(cd blood/replay && blood run -- "$work/history.jsonl")
```

## File contract

One JSON object per line, with the Rust [schema 4 event payload](../../crates/botd-domain/src/event.rs)
from `Event::encode()` unchanged. For example, a synthetic first row is

```json
{"host":"ridge","log_id":"00000000-0000-4000-8000-000000000001","sequence":1,"stream":"bot:00000000-0000-0000-0000-0000000000a1","version":1,"schema_version":4,"payload":{"type":"bot_registered","name":"alice"}}
```

- `host` identifies one independent fixture. Bind it to exactly one `log_id`.
  Start a new run for a replacement log. Host labels grant no access.
- `sequence` counts all events for that host from 1. `version` counts each
  `project:<uuid>`, `bot:<uuid>` or `thread:<uuid>` stream from 1. Gaps,
  duplicates and unknown event types fail the batch. Wire subscriptions
  can omit events and cannot stand in for this full log.
- Output is an array in first-seen host order. Each entry has the source
  identity, last sequence, stream versions, thread routes and titles,
  tasks, dependency orders, turns and decisions. A harness request is marked `request: true`.
  A `thread_renamed` event replaces only the title for an existing thread.
  It advances both cursors without opening a turn or changing the route.
  A worker gate goes from `pending` to `approved` only on the offered
  `approve` choice. A matching `worker_started` consumes that grant as
  `dispatched` once. Match the bot, parent, task and worker, turn and item IDs from
  [CallKey::mint](../../crates/botd-engine/src/tools/caller.rs). These IDs
  only correlate committed facts. They are never credentials.
- Reject duplicate JSON keys at every depth before interpreting a row.
  Compare UUIDs in canonical form. Only plain worker gates with a named
  task and no preset are supported. Check the displayed question against
  the task title and requested prompt using the reference daemon's wording.
  If approval options are present, they must match Rust's approve and deny
  choices. Check the same prompt in both the start and first queued message.
  Queued prompts and recorded harness output share one item ID space per
  thread, including after cancellation. Other threads may reuse the same ID.
  Temporary prompt comparisons stay out of the output.
- A prefix can end with an open or approved gate. Once it contains a worker
  start it must also contain that worker's creation and first queued turn.
  A truncated dispatch fails closed until the remaining rows arrive.
- Invalid input exits nonzero without a partial projection. This is a
  trusted synthetic fixture format, with linear searches and whole-file
  memory use. It is neither a store import API nor a validator for arbitrary
  client commands. The reducer ignores transcript content.

## Reference ACP and Wire check

Use the Rust binary built with `cargo build --locked -p botd --bins` and
a standalone synthetic ACP v1 executable. Start from an empty environment
with PATH set to the required binaries, a fresh HOME, private XDG folders
and no provider credentials. In `$XDG_CONFIG_HOME/botd/config.toml` set

```toml
[memory]
server = "off"

[threads]
permission_mode = "approval_required"

[profiles.heme]
harness = "acp"
binary = "/absolute/path/to/agent"
```

Run `botd serve` in the foreground. In another shell with the same
environment, from a disposable project run
`botd new --project "$PWD" --model heme/default "probe"`. The explicit
permission mode matters. A generic agent with no modes cannot enforce
the default `auto_accept_edits`. The model `default` avoids an extra
`session/set_config_option` call.

The [adapter](../../crates/botd-harness-acp/src/session.rs) uses one
JSON-RPC object per line on stdio. Handle a discovery process with
`initialize` and `session/new`, then the real process. During
`session/prompt`, issue `session/request_permission` with a tool call
and options. Wait for a selected option, stream a text block through
`session/update`, then return `stopReason: "end_turn"`. On cancellation,
a pending permission can receive a cancelled outcome before
`session/cancel`. Stop the work and finish the prompt once with
`stopReason: "cancelled"`. Task workers require HTTP MCP support.
Never log the headers sent in `session/new`.

Connect to `$XDG_RUNTIME_DIR/botd/server.sock` using [Wire v1 framing](../../docs/specs/wire/framing.md).
Each line below is a separate length-prefixed frame. Wait for an operator
hello. A snapshot may precede its response.

```jsonl
{"type":"hello","protocol":1,"client":"replay-check"}
{"type":"request","id":1,"body":{"method":"subscribe_management","subscription":1}}
```

Select `chief` from `body.bots` by name and use its `standing_thread` for
the bot view. For the independent plain session, find the thread ID printed
by `botd new` in `body.threads`, then match `body.decisions[].thread` to
it. Replace the placeholders below using that entry and a fresh command
UUID. Use an option ID the request actually offers.

```jsonl
{"type":"request","id":2,"body":{"method":"subscribe","subscription":2,"target":{"kind":"thread","thread":"<thread>"}}}
{"type":"request","id":3,"body":{"method":"thread_command","thread":"<thread>","command_id":"<uuid>","command":{"type":"answer_request","request":"<request>","answer":{"kind":"choose","option":"allow_once"}}}}
```

A second conflicting answer with a fresh command ID returns
`request_not_open`. An agent gate in `agent_decisions` instead takes
`answer_decision`. See [Wire commands](../../docs/specs/wire/frames.md).
A plain ACP session verifies the adapter and Wire path only.

## Qualification and rollback

- **Scheduling (#205).** Flat task order, gated worker starts, queued
  cancellation, interrupts, approval choices and checkpoint metadata are
  in scope. The fixture uses `not_captured`. The VM also checks a captured
  commit. Still qualify nested tasks, ungated starts, full policy and
  model selection, real checkpoint restoration, timers and effect delivery
  across crashes. The current domain has no timer-fired event.
- **Persistence (#206).** Keep the Rust writer, PostgreSQL authentication,
  credentials and TLS until replacements independently pass single-writer
  exclusion, commit crash injection, cursor recovery, backup restore and
  previous-daemon resume. This reader changes no persistence code.
- **Integration (#207).** Qualify the actual Heme worker, remote authenticated
  attach and revocation, memory and client parity, and one durable decision
  and effect through crash recovery before switching authority. Rehearse
  stopping the old writer and verifying its lock is released first.

To roll back this evaluation, stop the reader and discard its temporary
files. Rust botd remains the only writer. No live switch, store migration,
release or legacy command change is involved.
