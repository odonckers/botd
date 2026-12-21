---
title: How a turn runs
description: Follow a turn from botui through the daemon and its harness to PostgreSQL, then check what happened after a disconnect.
---

You send a message, see a command start, then close your terminal. **The daemon still owns the turn.** If it stays up, the command can finish while you are away. If the harness needs approval, the turn can wait for you. When you attach again, you see the state botd recorded.

## Who does the work

```mermaid
flowchart TB
  U["botui or CLI"] <-->|"commands and views"| C["botd-client"]
  subgraph D["botd daemon"]
    S["Server · connection and role checks"] --> E["Engine · thread actor and rules"]
    E -->|"start or resume session"| H["Harness adapter"]
    H -->|"items, requests and outcomes"| E
    E -->|"commit"| W["Store"]
    B["Subscription hub"] --> N["Notification routing"]
  end
  C -->|"wire requests and presence"| S
  S -->|"subscriptions and presence"| B
  B -->|"snapshots, records and live updates"| C
  H <-->|"model requests or agent protocol"| A["Provider or external agent"]
  H -->|"botd harness"| G["Tool checks and required approvals"]
  G -->|"allowed calls"| T["Local tools or tool endpoint"]
  H -.->|"live deltas via engine"| B
  W --> P[("PostgreSQL")]
  W --> F["Large step bodies on disk"]
  P -->|"committed events via engine"| B
```

In botui, input changes the local view or asks the runtime to perform an action. Ratatui draws the screen from that view and the client's copies of the shell and selected thread. A socket connection can start a detached daemon when configured. Several front ends can share it.

The server checks the caller's role. The subscription hub follows committed events in sequence order and tells slow readers to resynchronize if their queues fill. The engine serializes work on each thread, checks what the harness supports and applies the thread's rules. An accepted message can wait in the queue behind another turn. The engine starts the next turn when the thread is ready.

With the **botd harness**, the loop runs inside the daemon. It sends the conversation to the provider, checks tool calls against the available tools and permission mode, asks when required, runs allowed tools and feeds results back to the model. A shell command runs in a child process. The loop also keeps its own conversation file for resuming the model conversation. With an **ACP agent** or another external [harness](./harnesses.md), the agent runs its loop and botd sees what the adapter reports. Approval support varies by harness.

For the static dependencies, see [the generated crate map](./architecture.md#the-crates). From the repository root, `AEL_NO_DAEMON=1 ael inspect --mermaid` prints the underlying architecture graph. It describes permitted connections. Use the log below to see which work actually happened.

## What survives a disconnect

```mermaid
sequenceDiagram
    participant V as Viewer
    participant D as Daemon
    participant H as Harness
    participant P as PostgreSQL
    V->>D: Send message
    D->>P: Commit queued turn and subsequent start
    D->>H: Start work
    H->>D: Report command item
    D->>P: Record item and tool.call start
    D-->>V: Committed item
    opt Harness streams output
        H-->>D: Command delta
        D-->>V: Live preview
    end
    Note over V,D: Viewer quits while command is open
    H->>D: Close item with outcome
    D->>P: Commit item close and tool.call end
    H->>D: Reply and finish
    D->>P: Record reply, finish and settlement
    V->>D: Attach again and subscribe
    D-->>V: Thread snapshot, then later records
    opt Reader needs an omitted result
        V->>D: ItemOutput with thread and item IDs
        D-->>V: Result, no result or size error
    end
```

- **Focus** helps route notifications. A background window, a switch to another thread or a closed connection gives no instruction to stop work. A bot task can have several worker threads. Interrupting a turn and cancelling a task are separate actions.
- **Live text** arrives as best-effort deltas when the adapter supplies them. The client groups them by item and channel. A recorded or closed item clears its preview, and settlement clears remaining previews for that turn. The individual chunks cannot be replayed.
- **Reconnect** marks the old view stale until the client catches up. A surviving client can resume a thread after its last sequence on the same log. A fresh client gets a bounded snapshot. A gap can force a new snapshot. The shell gets a fresh snapshot. If a send lost its acknowledgement, check the thread before resending.
- **Results** can travel with an item close. A large record can omit the body, and thread snapshots omit result bodies. An authorized client can request a stored result separately. The server rejects a result too large for one frame. A blank preview alone tells you nothing about the exit code.
- **Daemon shutdown** closes sessions. On recovery, botd settles a lost starting, running or waiting turn as interrupted. A turn already finishing keeps its outcome. The engine can then drain outstanding work. Recovery cannot undo external effects or guarantee a command reruns.

## Which record to read

PostgreSQL holds two kinds of evidence.

| Record | What it tells you |
| --- | --- |
| `events` | The append-only history used to rebuild state. Each event has a global sequence and a version within its stream. The store also tracks command receipts and pending effects in separate tables. |
| `steps` | Activity such as a model wait, a tool call or a refusal. Steps derived from a command travel with its commit. Other steps can arrive later through a bounded queue. Look for `log.dropped` under load. Steps can be pruned independently of events. |
| `activity` | A view combining steps with events named `event.*`. Counting both an item close and a tool end counts two records for one action. |
| `spans` | A view pairing start and end steps by span ID. An open span has no matching end in the visible rows. |

A large step body can live in a content-addressed attachment outside PostgreSQL. SQL sees the reference. An authorized `botd log show` can read the body if available. Treat summaries, bodies, event payloads and attachment contents as sensitive even with redaction.

Operators can query all activity. An agent reads its own session, or the bot's authorized scope for an overseeing standing thread. PostgreSQL row policies enforce the activity scope. An observer can subscribe and request item output but cannot query activity. A direct database connection uses its own grants.

## Check one turn

Start with **`botd log` on one thread**. Use a private terminal. Check that the intended daemon is running before proceeding, since client commands can auto-start a local daemon. Keep the same host throughout. Status can show local paths. The examples use Bash and jq. Keep the filters in place because the original JSON can contain private text.

```bash
botd status
botd sessions --json | jq -r '.[] | .id'
```

A session ID is its thread ID. For a bot's worker threads, set `TASK` to the task ID and read the IDs with `botd task "$TASK" --json | jq -r '.summary.threads[]?'`. Replace the example UUID. Keep the validation before inserting it in SQL.

```bash
THREAD=00000000-0000-4000-8000-000000000001
botd log --json --thread "$THREAD" --kind tool.call --spans |
  jq -c '{turn,span,open,duration_ms}'
botd log --json --thread "$THREAD" --kind tool.call --follow |
  jq --unbuffered -c '{at,turn,span,kind,phase}'
```

Follow prints recent steps first. Ctrl-C in this log reader stops the reader. In botui, Ctrl-C requests a turn interrupt. Group by turn and span to avoid counting the initial rows twice. To check decisions, change the kind to `'decision.*'`. To inspect the recorded outcome without printing output, use these two read-only statements.

```bash
if [[ $THREAD =~ ^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$ ]]; then
  botd log sql "SELECT kind, phase, count(*) AS n
    FROM activity WHERE thread = '$THREAD'
    AND kind IN ('tool.call','event.turn_settled','command.refused')
    GROUP BY kind, phase ORDER BY kind, phase"

  botd log sql "SELECT turn, span, open, end_body #>> '{output,status}' AS state,
    end_body #>> '{output,result,exit_code}' AS exit_code,
    end_body #>> '{output,result,is_error}' AS tool_error,
    end_attachment IS NOT NULL AS spilled
    FROM spans WHERE thread = '$THREAD' AND kind = 'tool.call'
    ORDER BY started DESC LIMIT 10"
fi
```

| Signal | Interpretation |
| --- | --- |
| `completed` and exit code 0 | The harness reported command success. For a generic tool check the error flag. A turn can complete after a tool fails. |
| `failed`, nonzero exit, tool error or `interrupted` | Check the associated decision and item. The botd harness can close a denied call as failed before execution. A decision answer can allow or deny. `command.refused` concerns a refused daemon command. |
| Open span | Check current turn state for execution or a pending decision. The stream may be quiet or the end step may be missing. |
| No row or null fields | Check host, scope, time window, retention and harness coverage. `spilled` points to a separate end body. A missing exit code is unknown. |

### Cross-check with PostgreSQL

Only use an existing, authorized read-only connection to the intended database. Otherwise stay with [botd log](./commands.md#botd-log). With [psql](https://www.postgresql.org/docs/current/app-psql.html) configured, count durable events without selecting payloads.

```bash
psql -X -v ON_ERROR_STOP=1 -v tid="$THREAD" <<'SQL'
BEGIN READ ONLY;
SELECT type, count(*) FROM events
WHERE stream = 'thread:' || :'tid'
GROUP BY type ORDER BY type;
ROLLBACK;
SQL
```

For long tables, pipe the result to [pspg](https://github.com/okbob/pspg) by adding ` | pspg` after `<<'SQL'`. For live database work, [PostgreSQL statistics](https://www.postgresql.org/docs/current/monitoring-stats.html) and [pg_activity](https://github.com/dalibo/pg_activity) show current database sessions and waits. They can expose query text. A quiet database can still mean a harness is waiting on the model.
