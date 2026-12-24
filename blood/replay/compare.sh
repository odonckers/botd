#!/usr/bin/env bash
# Run from the repository root. All event data is from the synthetic Rust test.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

cargo test --locked -p botd-engine --test replay replay_history -- --nocapture > "$work/test"
sed -n 's/^REPLAY //p' "$work/test" | jq -sc 'sort_by(.sequence, .host)[]' > "$work/events"
(cd blood/replay && blood build -o "$work/replay")

# Reconstruct the first host up to the pending approval, then replay both
# logs from zero twice. A process restart has no volatile state to inherit.
jq -sc '[.[] | select(.host == "ridge")] | .[:(map(.payload.type) | index("decision_raised"))+1][]' \
  "$work/events" > "$work/prefix"
"$work/replay" "$work/prefix" | jq -e '
  length == 1 and (.[0].decisions | length == 1 and .[0].status == "pending" and .[0].worker == "")
' >/dev/null
"$work/replay" "$work/events" > "$work/one"
"$work/replay" "$work/events" > "$work/two"
cmp "$work/one" "$work/two"

# Preserve the cursors but contradict the recorded dispatch.
jq -c 'if .payload.type == "decision_answered" then .payload.answer.option = "deny" else . end' \
  "$work/events" > "$work/denied"
if "$work/replay" "$work/denied" > "$work/output" 2> "$work/error"; then
  echo "accepted a worker after denial" >&2
  exit 1
fi
test ! -s "$work/output"
grep -qx "worker without unused grant" "$work/error"

jq -e --slurpfile events "$work/events" '
  length == 2 and all(.[];
    . as $log |
    [$events[] | select(.host == $log.host)] as $rows |
    [$rows[].payload | select(.type == "worker_started")] as $workers |
    [$log.decisions[] | select(.status == "dispatched")] as $grants |
    $workers[0] as $worker |
    $grants[0] as $grant |
    $log.log_id == $rows[0].log_id and $log.sequence == ($rows | length) and
    ($workers | length) == 1 and ($grants | length) == 1 and
    $grant.thread == ("thread:" + $worker.parent) and
    $grant.worker == $worker.thread and $grant.task == $worker.task and
    $grant.turn == $worker.first.turn and $grant.choice == "approve" and
    $log.routes[$grant.thread] == $log.routes["thread:" + $worker.thread] and
    any($log.orders[]; .after == $grant.task and .kind == "start_after") and
    any($log.turns[]; .id == $grant.turn and .thread == ("thread:" + $worker.thread) and
      .phase == (if $log.host == "ridge" then "interrupted" else "failed" end) and
      .checkpoint == "not_captured") and
    any($log.turns[]; $log.routes[.thread] == "session" and .phase == "failed") and
    any($log.tasks[]; .id == $grant.task and ($log.host != "ridge" or .phase == "cancelled"))
  )
' "$work/one" >/dev/null
echo "Matched two Rust stores, pending and consumed grants, worker routes, outcomes and checkpoints."
