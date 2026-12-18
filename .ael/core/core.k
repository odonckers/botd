import ael
import ael.ref

# ---------------------------------------------------------------------------
# Core: the event store (R4 durable format), the orchestration engine (R3)
# and git checkpoints (R3).
# ---------------------------------------------------------------------------

# ---- Store ------------------------------------------------------------------

ael.Interface("event_log_format") {
    title = "Event log format"
    statement = "The PostgreSQL schema and the JSON encoding of stored events: an append-only event table ordered by one global sequence, read-model tables, command receipts, pending effects, the steps table, the `activity` and `spans` views, the role per bot with its row-level security policies, and attachment files beside the database."
    mechanism = "format"
    compatibility = "Forward-only migrations. A stored event is never rewritten or deleted by an upgrade. A newer binary reads every event an older one wrote, by upcasting old shapes when it decodes them."
    preserves = [ref.invariant("log_is_append_only"), ref.invariant("read_models_are_rebuildable")]
}

ael.Invariant("log_is_append_only") {
    title = "The event log is append-only"
    statement = "Committed events are never updated or deleted, and sequence numbers are assigned once, in commit order, with no gaps visible to readers."
    rationale = "Clients resume from a sequence number. A rewritten or reordered event would leave a resumed client permanently wrong with no way to detect it."
    category = "consistency"
    scope = [ref.component("store")]
}

ael.Invariant("read_models_are_rebuildable") {
    title = "Read models are rebuildable from the log"
    statement = "Every read-model row is a function of the event log. Dropping all read-model tables and replaying the log reproduces them exactly."
    rationale = "The log is the only source of truth. A row that cannot be replayed is hidden state that a migration or a bug can corrupt for good."
    category = "consistency"
    scope = [ref.component("store")]
}

ael.Invariant("effects_survive_crashes") {
    title = "Owed effects survive crashes"
    statement = "A consequence of committed events that reaches outside their stream is recorded as a pending effect in the same transaction, and is carried out at least once, by a command whose id is derived from the source event so that carrying it out twice changes nothing. An effect whose purpose recovery has already settled is completed without being carried out."
    rationale = "A command that touches a decision, a worker thread and a bot cannot be one transaction on one stream. Without a durable record of what is still owed, a crash between the steps leaves an answer recorded and never delivered."
    category = "liveness"
    scope = [ref.component("store"), ref.component("engine")]
}

ael.Invariant("events_and_read_models_commit_together") {
    title = "Events and read models commit together"
    statement = "A command's receipt, its events, the read-model changes they cause and the pending effects they owe commit in one PostgreSQL transaction, and subscribers are notified only after it commits."
    rationale = "A crash between two transactions would leave a read model ahead of or behind the log, and a subscriber told before commit could show state that was rolled back."
    category = "consistency"
    scope = [ref.component("store"), ref.component("engine")]
}

ael.State(ref.component("store"), "event_log") {
    title = "Event log"
    statement = "Append-only table of domain events, each with a global sequence, a stream (project, thread, bot or routine) id, a per-stream version, a type, a schema version, the origin (the author's address, how it came in, and the chain of addresses it acts for, as `origins_are_set_by_the_daemon` defines) and a JSON payload."
    form = "log"
    persistence = "disk"
    access = "owner_only"
    concurrency = "append_only"
    consistency = "Readers see committed events in sequence order."
    preserves = [ref.invariant("log_is_append_only")]
}

ael.State(ref.component("store"), "read_models") {
    title = "Read models"
    statement = "Tables holding the current state of projects, threads, turns, transcript items, requests, checkpoints, subagents, workflows and scheduled tasks, shaped for snapshot queries."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    consistency = "Read-after-commit: a snapshot at sequence N reflects exactly the events up to N."
    preserves = [ref.invariant("read_models_are_rebuildable"), ref.invariant("events_and_read_models_commit_together")]
}

ael.State(ref.component("store"), "command_receipts") {
    title = "Command receipts"
    statement = "One row per decided command id with its first outcome, an acceptance or a rejection, kept so a retried command returns the first outcome instead of running twice."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("commands_are_idempotent")]
}

ael.State(ref.component("store"), "pending_effects") {
    title = "Pending effects"
    statement = "Work that committed events still owe: a follow-up command for another stream, a delivery into a thread's inbox, a provider call or a checkpoint capture. Each row is written in the same transaction as the events that caused it, carries a command id derived from its source event, and is removed when that command's receipt exists."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("effects_survive_crashes")]
}

ael.State(ref.component("store"), "attachments") {
    title = "Attachment files"
    statement = "User-attached images and files, stored by content hash under the data directory and referenced from events by hash."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "immutable"
}

ael.Operation(ref.component("store"), "commit") {
    title = "Commit a batch"
    statement = "Appends a batch of events for one stream, applies them to the read models and records the command receipt, in one transaction."
    interface = ref.interface("event_log_format")
    reads = [ref.component("store").state("command_receipts")]
    writes = [
        ref.component("store").state("event_log")
        ref.component("store").state("read_models")
        ref.component("store").state("task_index")
        ref.component("store").state("command_receipts")
        ref.component("store").state("pending_effects")
    ]
    effects = ["io", "blocking"]
    pre = ["The caller holds the single-writer role for the stream and passes the stream version it decided against."]
    post = [
        "All events of the batch are durable with consecutive sequence numbers, or none are."
        "The read models and the task index reflect the batch."
        "A command id that already has a receipt writes nothing and returns the stored first outcome as a success, whether that outcome was an acceptance or a rejection."
    ]
    errors = {
        VersionConflict = "The stream version moved since the caller read it. Nothing is written. The caller must reload and decide again."
        IgnoredEvent = "The reducer did not apply one of the batch's events to the state the caller decided against. Nothing is written. This is a bug in the caller, not a retryable condition."
        CommandIdTaken = "The command id already has a receipt on another stream. Nothing is written. A client reused an id, and telling it the command was accepted would be false."
        Unencodable = "An event of the batch has no stored form, for example a payload with no type, or text that PostgreSQL cannot keep in a column, which is a NUL. Nothing is written. This is a bug in the caller."
        UnencodableEffect = "A pending effect of the batch holds text that PostgreSQL cannot keep in a column, which is a NUL. Nothing is written. This is a bug in the caller."
        EffectIdTaken = "A pending effect in the batch uses a command id that is already pending, already has a receipt, or is the batch's own command. Nothing is written."
        StorageFailure = "PostgreSQL reported an error or could not be reached. The outcome is unknown, because a commit that fails late can still be found committed after a restart. The caller retries with the same command id, which returns the stored outcome if the batch did commit, and never decides the command again under a new id."
    }
    preserves = [
        ref.invariant("log_is_append_only")
        ref.invariant("events_and_read_models_commit_together")
        ref.invariant("commands_are_idempotent")
        ref.invariant("effects_survive_crashes")
    ]
}

ael.Operation(ref.component("store"), "read") {
    title = "Read snapshots and event ranges"
    statement = "Returns a read-model snapshot with the sequence it reflects, a bounded page of transcript history, the events after a given sequence, or the ranked results of a task search."
    reads = [ref.component("store").state("event_log"), ref.component("store").state("read_models"), ref.component("store").state("task_index")]
    effects = ["io", "blocking"]
    post = [
        "A snapshot and its sequence number come from one read transaction."
        "A transcript snapshot is a bounded window. Older items are fetched by page."
    ]
}

ael.Operation(ref.component("store"), "migrate_and_rebuild") {
    title = "Migrate and rebuild"
    statement = "Applies pending schema migrations at open, and rebuilds read models from the log when their schema version is behind or on request."
    writes = [ref.component("store").state("read_models")]
    reads = [ref.component("store").state("event_log")]
    effects = ["io", "blocking"]
    pre = ["The process holds the exclusive server lock, which lives beside the database."]
    post = ["Read models match a full replay of the log."]
    errors = {
        NewerDatabase = "The database was written by a newer botd. The server refuses to open it and changes nothing."
    }
    preserves = [ref.invariant("read_models_are_rebuildable"), ref.invariant("log_is_append_only")]
}

ael.Config(ref.component("store"), "durability") {
    title = "store.durability"
    statement = "Whether each commit is flushed to disk before it is acknowledged (`full`, the default, PostgreSQL's `synchronous_commit = on`, which survives power loss) or not (`normal`, `synchronous_commit = off`, which survives a crash of botd but can lose the last commits when PostgreSQL or the machine stops suddenly)."
    set_at = "boot"
    values = ["normal", "full"]
    default = "full"
}

ael.Decision("event_log_is_the_truth") {
    title = "The event log is the source of truth"
    statement = "botd keeps every domain event forever in its own log in PostgreSQL and derives all read models from it. Streaming text and live command output are not events."
    rationale = "A full log gives exact client resume from any sequence, a rebuild path when a read-model bug ships, and an audit trail of what agents did. Keeping high-volume streaming out of the log keeps it small enough to retain."
    rejected_alternatives = {
        read_models_as_truth_with_pruned_log = "Pruning events after about a day only works when events are whole-row upserts, and then a read-model bug cannot be repaired by replay and a client past the prune boundary must reload everything."
        non_sql_embedded_store = "Read models need indexed queries and the user should be able to inspect the data with standard SQL tools."
        store_streaming_deltas_as_events = "Token-level deltas would dominate the log and make full retention impractical."
    }
    motivated_by = [ref.requirement("durable_threads"), ref.requirement("multi_client_attach")]
    governs = [ref.component("store"), ref.interface("event_log_format")]
}

ael.Tradeoff("full_log_versus_disk_use") {
    title = "Full history against disk use"
    statement = "Keeping every event forever costs disk space that grows with use."
    rationale = "Exact resume and rebuild are worth the space for a single-user tool. Large bodies (attachments, checkpoint contents) live outside the log, in files and in git."
    via = [ref.component("store").state("event_log")]
    sides = [
        ael.TradeoffSide {
            item = ref.requirement("durable_threads")
            direction = "improves"
            explanation = "Any state can be rebuilt and any client can resume exactly."
        }
        ael.TradeoffSide {
            item = ref.requirement("xdg_config_and_storage")
            direction = "degrades"
            explanation = "The data directory grows without bound. A thread can be archived but not deleted, because the log is append-only. Real deletion is a later decision."
        }
    ]
}

# ---- Engine -----------------------------------------------------------------

ael.Invariant("single_writer_per_stream") {
    title = "One writer per stream"
    statement = "At most one task decides and commits events for a given stream (a project, a thread, a bot or a routine) at a time, and it decides against that stream's latest committed state."
    rationale = "Client commands, provider events and scheduled work all change a thread. Serializing them per stream removes lost updates without a global lock. State that several streams feed, such as a task's open decisions, is a read model folded from the log in sequence order and is never decided by two writers."
    category = "consistency"
    scope = [ref.component("engine")]
}

ael.Invariant("commands_are_idempotent") {
    title = "Commands are idempotent by id"
    statement = "Every command carries a caller-chosen id. Dispatching the same id again returns the first outcome and appends no events. A client chooses its ids at random. The ids the engine derives for its own commands are of a kind a client may not use, and each is derived from the thread it is for, so the same turn id on two threads gives two ids. An id already used on another thread is refused and writes nothing."
    rationale = "A client that loses its connection after sending cannot know whether the command arrived. Retrying must be safe."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("store"), ref.interface("wire_protocol")]
}

ael.Invariant("every_turn_settles") {
    title = "Every turn settles"
    statement = "Every started turn reaches a settled state, and its open tool calls, requests and subagents reach a terminal state with it, including when the provider process dies, an interrupt times out or the server restarts. The one exception is a thread whose commands the store refuses, and refuses again within a minute of the thread starting again, which is a defect in the engine. That thread stops, is reported, and takes no commands until the server restarts. Its log is left untouched, so a corrected engine settles it."
    rationale = "A turn stuck in running blocks the thread forever and shows a spinner that never ends."
    category = "liveness"
    scope = [ref.component("engine"), ref.component("provider_api")]
}

ael.State(ref.component("engine"), "thread_run") {
    title = "Turn lifecycle"
    statement = "The lifecycle of one turn of a thread. A turn is settled only after the provider has finished and the turn-end checkpoint is recorded. A turn ends when it settles or is cancelled, and anything that waits on a turn waits for it to end, not to settle."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    phases = ["queued", "starting", "running", "waiting_on_user", "finishing", "completed", "interrupted", "failed", "cancelled"]
    transitions = [
        ael.Transition {
            from = "queued"
            to = "starting"
            via = [ref.component("engine").operation("dispatch")]
            condition = "No other turn of the thread is unsettled."
        }
        ael.Transition {
            from = "queued"
            to = "cancelled"
            via = [ref.component("engine").operation("dispatch")]
            condition = "A client cancelled the queued message before the turn started. The provider never saw it, so there is nothing to settle. A queued turn that delivers an inbox item cannot be cancelled, because the item would have no way back to pending. It can be interrupted once it runs."
        }
        ael.Transition {
            from = "starting"
            to = "running"
            via = [ref.component("engine").operation("ingest_provider_event")]
            condition = "The provider confirmed it started the turn."
        }
        ael.Transition {
            from = "running"
            to = "waiting_on_user"
            via = [ref.component("engine").operation("ingest_provider_event")]
            condition = "The provider raised an approval or a question."
        }
        ael.Transition {
            from = "waiting_on_user"
            to = "running"
            via = [ref.component("engine").operation("dispatch"), ref.component("engine").operation("ingest_provider_event")]
            condition = "No request of the turn is open any more, because a client answered or the provider withdrew it."
        }
        ael.Transition {
            from = "running"
            to = "finishing"
            via = [ref.component("engine").operation("ingest_provider_event"), ref.component("engine").operation("recover")]
            condition = "The provider reported the turn's terminal status, or the server restarted and the turn is recorded as interrupted."
        }
        ael.Transition {
            from = "waiting_on_user"
            to = "finishing"
            via = [
                ref.component("engine").operation("ingest_provider_event")
                ref.component("engine").operation("dispatch")
                ref.component("engine").operation("recover")
            ]
            condition = "The turn was interrupted, the provider ended it, or the server restarted. Open requests expire."
        }
        ael.Transition {
            from = "starting"
            to = "finishing"
            via = [ref.component("engine").operation("ingest_provider_event"), ref.component("engine").operation("recover")]
            condition = "The provider failed to start the turn or the session died."
        }
        ael.Transition {
            from = "finishing"
            to = "completed"
            via = [ref.component("engine").operation("settle_turn"), ref.component("engine").operation("recover")]
        }
        ael.Transition {
            from = "finishing"
            to = "interrupted"
            via = [ref.component("engine").operation("settle_turn"), ref.component("engine").operation("recover")]
        }
        ael.Transition {
            from = "finishing"
            to = "failed"
            via = [ref.component("engine").operation("settle_turn"), ref.component("engine").operation("recover")]
        }
    ]
    preserves = [ref.invariant("every_turn_settles")]
}

ael.State(ref.component("engine"), "live_sessions") {
    title = "Live provider sessions"
    statement = "The provider sessions currently open, keyed by provider instance, with the threads each one hosts and its idle deadline."
    form = "pool"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
}

ael.State(ref.component("engine"), "ephemeral_streams") {
    title = "Ephemeral streams"
    statement = "Streaming assistant text, reasoning text and live command output for running turns, held in bounded buffers and published to subscribers without being stored."
    form = "stream"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    consistency = "Best effort. The settled item in the event log is authoritative and replaces anything streamed."
}

ael.Operation(ref.component("engine"), "dispatch") {
    title = "Dispatch a command"
    statement = "Validates a command against the stream's current state and declared provider capabilities, decides events, commits them, and starts any side effects they call for."
    calls = [ref.component("store").operation("commit"), ref.component("provider_api").operation("drive_session")]
    writes = [ref.component("engine").state("thread_run"), ref.component("engine").state("live_sessions")]
    pre = ["The command carries a unique command id."]
    post = [
        "On success the events are durable and published, and the outcome is recorded against the command id."
        "A command the current state or the provider's capabilities do not allow is rejected with a reason and changes nothing."
        "An interrupt is never rejected for a missing capability. When the provider cannot stop a turn on request, the engine closes its session, which ends the turn as interrupted."
    ]
    errors = {
        Rejected = "The command is not valid in the current state, or needs a capability the provider does not declare. No events are written."
        NotFound = "The target project, thread or request does not exist."
        Unavailable = "The server is starting or shutting down, the thread is starting again after a failure, or storage failed and the outcome is unknown. The caller may retry with the same command id."
        CommandIdTaken = "The command id was already used on another thread. Nothing is written. The caller sends the command again under a new id."
        ReservedCommandId = "The command id is of the kind the engine derives for its own commands. Nothing is decided or written. The caller sends the command again under a random id."
        Refused = "The store refused what the engine decided for this command, which is a defect in the engine. The thread starts again. The caller may retry with the same command id."
        ThreadStopped = "The store refused the thread's commands again within a minute of the thread starting again after a refusal. The thread takes no commands until the server restarts."
    }
    preserves = [
        ref.invariant("single_writer_per_stream")
        ref.invariant("commands_are_idempotent")
        ref.invariant("engine_is_provider_blind")
        ref.invariant("requests_are_never_auto_answered")
        ref.invariant("project_commands_need_approval")
    ]
}

ael.Operation(ref.component("engine"), "ingest_provider_event") {
    title = "Ingest a provider event"
    statement = "Turns one normalized provider event into domain events on the owning thread, or into an ephemeral stream update when it is streaming text or command output."
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("thread_run"), ref.component("engine").state("ephemeral_streams")]
    post = [
        "Settled facts (messages, tool calls, requests, usage, terminal status) are committed as events."
        "Streaming deltas are published and not committed."
    ]
    preserves = [ref.invariant("single_writer_per_stream"), ref.invariant("every_turn_settles")]
}

ael.Operation(ref.component("engine"), "settle_turn") {
    title = "Settle a turn"
    statement = "After the provider ends a turn, closes its open items, captures the turn-end checkpoint and commits the turn's settled status, then starts the next queued message if there is one."
    calls = [ref.component("vcs").operation("capture_checkpoint"), ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("thread_run")]
    post = [
        "The turn is completed, interrupted or failed, and no item of it is still open."
        "A failed checkpoint capture is recorded on the turn and does not stop it from settling."
    ]
    preserves = [ref.invariant("every_turn_settles")]
}

ael.Operation(ref.component("engine"), "recover") {
    title = "Recover after restart"
    statement = "At boot, settles every turn that was not settled when the server stopped, expires its open provider requests, marks its provider session closed, and then carries out every pending effect that still applies. A thread whose actor stops on a failure is recovered in the same way when its next actor starts."
    calls = [ref.component("store").operation("read"), ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("thread_run")]
    pre = ["Provider processes left by the previous server have been terminated."]
    post = [
        "No turn is in a non-settled phase before the server accepts client connections, except on a thread whose recovery failed. Such a thread is reported at boot, answers Unavailable, and is recovered again in the background. After a storage failure that repeats until storage works. After a refusal it is tried once more, and a second refusal within a minute of that try stops the thread."
        "A turn the provider had already ended keeps the status the provider reported and is recorded as having no turn-end checkpoint. Every other unsettled turn settles as interrupted. A turn whose prompt may not have reached the provider is recorded as prompt not delivered and is never sent again on its own. The user resends it."
        "Each forced settle of a worker is reported to the thread that started it, and each bot with open tasks gets an inbox item saying the server restarted and its turn was interrupted."
        "Queued turns stay queued and start normally."
    ]
    preserves = [ref.invariant("every_turn_settles"), ref.invariant("effects_survive_crashes")]
}

ael.Operation(ref.component("engine"), "run_schedule") {
    title = "Run scheduled tasks"
    statement = "Fires each due scheduled task once per fire time by dispatching a start-turn command whose id is derived from the task and the fire time, and each routine with a schedule trigger through `fire_routine`."
    calls = [ref.component("engine").operation("dispatch"), ref.component("engine").operation("fire_routine")]
    post = [
        "A fire time that was missed while the server was down runs at most once after restart."
        "A task with a run still in flight does not start a second one."
    ]
    preserves = [ref.invariant("commands_are_idempotent")]
    satisfies = [ref.requirement("orchestration_beyond_chat")]
}

ael.Flow("turn_pipeline") {
    title = "One turn, end to end"
    statement = "How a user message becomes a settled turn."
    mode = "pipeline"
    trigger = ref.component("engine").operation("dispatch")
    steps = [
        ael.Step(ref.component("engine").operation("dispatch")) { action = "Commit the user message and the queued turn." }
        ael.Step(ref.component("vcs").operation("capture_checkpoint")) { action = "Capture the baseline checkpoint before the provider runs, within a short time budget. A failure is recorded and the turn proceeds." }
        ael.Step(ref.component("provider_api").operation("drive_session")) { action = "Open or reuse the provider session, ensure the native thread and start the turn." }
        ael.Step(ref.component("engine").operation("ingest_provider_event")) { action = "Fold provider events into the thread until the provider reports a terminal status." }
        ael.Step(ref.component("engine").operation("settle_turn")) { action = "Capture the turn-end checkpoint and settle." }
    ]
    satisfies = [
        ref.requirement("drive_installed_agents")
        ref.requirement("workspace_safety_net")
        ref.requirement("ordinary_threads_stay_first_class")
    ]
    preserves = [ref.invariant("every_turn_settles")]
}

ael.Flow("boot_recovery") {
    title = "Boot and crash recovery"
    statement = "What the server does between starting and accepting clients."
    mode = "recovery"
    trigger = "Server process start"
    recovers = [ref.component("engine").state("thread_run"), ref.component("store").state("read_models")]
    steps = [
        "Take the exclusive server lock beside the database, or exit with a distinct code if another server holds it."
        ael.Step(ref.component("store").operation("migrate_and_rebuild")) { action = "Migrate the schema and rebuild read models if they are behind." }
        "Terminate provider process groups left by the previous server, taken from its process ledger and checked by process id and start time, so no orphan still edits files or holds a native thread."
        ael.Step(ref.component("engine").operation("recover")) { action = "Settle every turn left unsettled and carry out pending effects." }
        ael.Step(ref.component("engine").operation("run_schedule")) { action = "Resume the schedule." }
        "Open the listeners."
    ]
    preserves = [
        ref.invariant("every_turn_settles")
        ref.invariant("read_models_are_rebuildable")
        ref.invariant("effects_survive_crashes")
    ]
}

ael.Decision("thread_actor_model") {
    title = "One task per active thread"
    statement = "Each active thread is owned by one asynchronous task that receives commands and provider events on a queue and is the only writer of that thread's stream."
    rationale = "A queue per thread gives the single-writer guarantee by construction and lets unrelated threads make progress in parallel."
    rejected_alternatives = {
        global_write_lock = "One slow checkpoint capture would stall every other thread."
        optimistic_retry_only = "Provider events arrive in a fixed order and cannot be re-decided after a version conflict without reordering them."
    }
    motivated_by = [ref.invariant("single_writer_per_stream")]
    governs = [ref.component("engine")]
}

ael.Decision("declarative_workflows") {
    title = "Workflows are data, not user code"
    statement = "A workflow is a declarative file of steps (agent prompts, profile choices, fan-out, joins and user questions) that the engine interprets and journals as events."
    description = "Workflows are deferred. Nothing else in this spec defines them yet, and this decision records only the form they will take when they are designed."
    rationale = "Workflows written as JavaScript programs run unsandboxed user code on a durable execution engine. A Rust server cannot run them without embedding a JavaScript runtime, which botd does not ship."
    rejected_alternatives = {
        embedded_javascript_runtime = "Brings a JavaScript engine back into the binary and runs unsandboxed user code inside the server."
    }
    motivated_by = [ref.constraint("rust_only"), ref.requirement("orchestration_beyond_chat")]
    governs = [ref.component("engine")]
}

# ---- Git and checkpoints ------------------------------------------------------

ael.Invariant("checkpoints_never_touch_user_git_state") {
    title = "Checkpoints never touch the user's git state"
    statement = "Capturing a checkpoint never changes the user's index, branches, HEAD, stash or working tree. Checkpoints are commits reachable only from refs under `refs/botd/`."
    rationale = "The user works in the same repository. A snapshot mechanism that staged files or moved a branch would corrupt work in progress."
    category = "safety"
    scope = [ref.component("vcs")]
}

ael.Invariant("revert_is_guarded_and_undoable") {
    title = "Revert is guarded and undoable"
    statement = "Restoring files to a checkpoint first records the current tree under a safety ref, runs only when no other thread is active in that worktree or changed it after the target checkpoint, and leaves files ignored by git untouched."
    rationale = "Revert deletes work. It must never destroy another thread's changes, the user's secrets files, or its own undo path."
    category = "safety"
    scope = [ref.component("vcs"), ref.component("engine")]
}

ael.Invariant("botd_git_runs_no_repository_code") {
    title = "botd's git commands run no repository code"
    statement = "Every git command botd itself runs has repository hooks disabled and uses no external diff, text conversion or pager program from the repository's configuration."
    rationale = "An agent limited to editing files can write a hook. If botd's own worktree or checkpoint command then ran it, the agent would have executed code as the user with no approval."
    category = "security"
    scope = [ref.component("vcs")]
}

ael.Operation(ref.component("vcs"), "capture_checkpoint") {
    title = "Capture a checkpoint"
    statement = "Snapshots a worktree's tracked and untracked, non-ignored files as a commit built with a private index, and points a hidden ref at it."
    effects = ["io", "blocking"]
    post = [
        "The ref names a commit whose tree equals the worktree at capture time."
        "A worktree unchanged since the previous checkpoint reuses that commit."
    ]
    errors = {
        Timeout = "Capture exceeded its budget. No ref is written and the caller records the turn as having no checkpoint."
        NotARepository = "The folder is not inside a git repository. The thread has no checkpoints."
    }
    preserves = [ref.invariant("checkpoints_never_touch_user_git_state"), ref.invariant("botd_git_runs_no_repository_code")]
}

ael.Operation(ref.component("vcs"), "restore_checkpoint") {
    title = "Restore a checkpoint"
    statement = "Makes a worktree's tracked and untracked files equal to a checkpoint's tree after saving the current tree under a safety ref."
    effects = ["io", "blocking"]
    pre = ["The engine has confirmed that no other thread is active in the worktree and that no other thread has a checkpoint in it later than the target."]
    post = [
        "The worktree matches the checkpoint, except files ignored by git, which are unchanged."
        "If restoring any folder fails, folders already restored are put back from their safety refs."
    ]
    errors = {
        WorktreeShared = "Another thread is active in the worktree, or changed it after the target checkpoint. Nothing is changed."
        CheckpointMissing = "The ref or its commit no longer exists. Nothing is changed."
    }
    preserves = [
        ref.invariant("revert_is_guarded_and_undoable")
        ref.invariant("checkpoints_never_touch_user_git_state")
        ref.invariant("botd_git_runs_no_repository_code")
    ]
}

ael.Operation(ref.component("engine"), "revert_turn") {
    title = "Revert to a turn"
    statement = "Rewinds a thread to the end of an earlier turn: rolls the provider's conversation back, restores the files to that turn's checkpoint, and records the rewind."
    calls = [
        ref.component("provider_api").operation("drive_session")
        ref.component("vcs").operation("restore_checkpoint")
        ref.component("store").operation("commit")
    ]
    writes = [ref.component("engine").state("thread_run")]
    pre = ["No turn of the thread is unsettled."]
    post = [
        "Every check (provider rollback capability, worktree not shared, checkpoint present) passes before any file or conversation changes."
        "The user may ask for the conversation only, which touches no files, or the files only, which is offered when the provider cannot roll back."
        "If the file restore fails after the conversation rolled back, the thread is marked as needing attention and the safety ref is kept."
    ]
    errors = {
        Rejected = "A check failed. Nothing changed and the reason is returned."
    }
    preserves = [ref.invariant("revert_is_guarded_and_undoable"), ref.invariant("capabilities_are_honest")]
    satisfies = [ref.requirement("workspace_safety_net")]
}

ael.Operation(ref.component("vcs"), "manage_worktrees") {
    title = "Worktrees, branches and status"
    statement = "Creates and removes per-thread worktrees and branches, and reports status, diffs between checkpoints, and branch and remote state."
    effects = ["io", "blocking"]
    post = [
        "A removed worktree's checkpoint refs are deleted with it."
        "A worktree with uncommitted changes is never removed automatically."
    ]
    preserves = [ref.invariant("botd_git_runs_no_repository_code")]
}

ael.Decision("checkpoints_are_hidden_git_commits") {
    title = "Checkpoints are hidden git commits"
    statement = "A checkpoint is a commit under `refs/botd/checkpoints/` in the project's own repository, built through a private index file and the git executable."
    rationale = "Git already stores and diffs trees efficiently and survives a botd reinstall. A private index keeps the snapshot invisible to the user's staging area."
    rejected_alternatives = {
        copy_files_to_data_dir = "Duplicates every changed file outside git and needs its own diff and dedupe."
        stash_or_real_commits = "Both change state the user sees and works with."
        linked_git_library = "A git library reimplements repository edge cases (sparse checkout, LFS, hooks, config) that the user's own git executable already handles the way they expect."
    }
    motivated_by = [ref.requirement("workspace_safety_net")]
    governs = [ref.component("vcs")]
}

# ---- Activity log -------------------------------------------------------------
# Every step botd takes, with a timestamp, in the same PostgreSQL database as
# the event log, readable by each bot only for itself and the bots it oversees.

ael.Requirement("everything_is_on_the_record") {
    title = "Everything is on the record"
    statement = "Every prompt sent, reply received, tool call, wait for a model, decision, message, memory call, script run, routine run, webhook, setting change and refusal is recorded with a timestamp and the bot, session, thread, task and turn it belongs to, and can be queried by the user and, for its own history, by the bot."
    rationale = "The user wants to see exactly what a bot did and when, and a bot should be able to check what it actually did instead of trusting its memory."
}

ael.State(ref.component("store"), "steps") {
    title = "Steps"
    statement = "Append-only table of the finer steps that are not domain events: one row per step with a UUIDv7 id, the time it happened, the bot (none for plain sessions and the daemon), the session, thread, task and turn, a kind such as `prompt.sent`, `tool.call` or `config.changed`, the origin, as on an event, a one-line summary and a JSON body. A step that takes time is a `start` row and an `end` row sharing a span id. A body over `store.inline_limit` is stored as an attachment and linked. The `activity` view joins steps with domain events as `event.<type>` rows, and the `spans` view pairs starts with ends."
    form = "log"
    persistence = "disk"
    access = "owner_only"
    concurrency = "append_only"
    consistency = "Steps are written in batches after they happen, so a reader can see a step a moment late. A step that belongs to a command commits with that command."
    preserves = [ref.invariant("activity_reads_are_scoped"), ref.invariant("secrets_stay_out_of_the_record")]
}

ael.Invariant("activity_reads_are_scoped") {
    title = "A bot reads only its own record"
    statement = "A query from a bot's agent runs on a connection logged in as that bot's own database role, in a read-only transaction with a statement timeout and a row limit, and row-level security on the event and step tables shows it only rows of its own bot and of the bots its `oversee` reaches. A plain session's agent sees only its own session's rows. Only the user reads everything."
    rationale = "Bots must not stumble into each other's history. Enforcing it in the database, rather than in botd's query code, keeps it true for any query, including raw SQL. It is protection against mistakes and the `bot` path; an agent with unrestricted file access runs as the user and needs the provider's sandbox to keep it out of botd's data directory."
    category = "security"
    scope = [ref.component("store"), ref.component("server")]
}

ael.Invariant("recording_never_blocks_a_turn") {
    title = "Recording never blocks a turn"
    statement = "Recording a step returns at once. Steps wait in a bounded queue for one writer that inserts them in batches, and an insert that is retried changes nothing. When the queue is full the oldest unwritten steps are dropped and a `log.dropped` step records how many."
    rationale = "The record exists to explain the work. It must never be the reason the work slows or stops."
    category = "liveness"
    scope = [ref.component("store"), ref.component("engine")]
}

ael.Invariant("secrets_stay_out_of_the_record") {
    title = "Secrets stay out of the record"
    statement = "No thread token, device token, database password or value of a config key marked secret is written to a step or an event. Adapters redact them from prompts, tool input and tool output before recording."
    rationale = "The record is kept forever and bots can read it. A secret in it would leak to every reader for good."
    category = "security"
    scope = [ref.component("store"), ref.component("engine"), ref.component("provider_claude"), ref.component("provider_codex"), ref.component("provider_acp"), ref.component("provider_pi"), ref.component("provider_api_loop")]
}

ael.Operation(ref.component("store"), "record_step") {
    title = "Record a step"
    statement = "Queues one step for the writer, minting its id and time. Called by the engine, the server, the provider adapters through the engine, and the memory client."
    writes = [ref.component("store").state("steps")]
    effects = ["io"]
    post = ["The call returns before the step is written.", "Writing the same step twice leaves one row."]
    preserves = [ref.invariant("recording_never_blocks_a_turn"), ref.invariant("secrets_stay_out_of_the_record")]
    satisfies = [ref.requirement("everything_is_on_the_record")]
}

ael.Operation(ref.component("store"), "query_activity") {
    title = "Query the activity log"
    statement = "Answers a filtered read of the `activity` and `spans` views (by bot, session, thread, task, kind, time range and full-text match, newest or oldest first, paged), or a read-only SQL statement, as the caller's role: the admin role for the user, the bot's or session's role for an agent."
    reads = [ref.component("store").state("steps"), ref.component("store").state("event_log")]
    effects = ["io", "blocking"]
    post = ["A statement that writes, or that runs past its timeout, is refused and changes nothing."]
    errors = {
        NotReadOnly = "The SQL tried to write or to change its role. Nothing ran."
        TimedOut = "The query ran past its statement timeout and was cancelled."
    }
    preserves = [ref.invariant("activity_reads_are_scoped")]
    satisfies = [ref.requirement("everything_is_on_the_record")]
}

ael.Operation(ref.component("engine"), "read_activity") {
    title = "Read the activity log for a caller"
    statement = "Passes a `query_activity` request to the store as the role of the caller the server names: the admin role for an operator, the role of the session or bot an agent runs in. The server never reads the store itself."
    interface = ref.interface("wire_protocol")
    effects = ["io", "blocking"]
    errors = {
        NotReadOnly = "The SQL tried to write or to change its role. Nothing ran."
        TimedOut = "The query ran past its statement timeout and was cancelled."
    }
    preserves = [ref.invariant("activity_reads_are_scoped")]
    satisfies = [ref.requirement("everything_is_on_the_record")]
}

ael.Operation(ref.component("engine"), "prune_activity") {
    title = "Prune old steps"
    statement = "Deletes the steps recorded before an instant, through the store's prune function, which is the only way a step is deleted. Domain events are never deleted. Only an operator may ask."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["No domain event is deleted."]
    satisfies = [ref.requirement("everything_is_on_the_record")]
}

ael.Config(ref.component("store"), "database") {
    title = "store.database"
    statement = "`managed`, where botd runs its own PostgreSQL cluster in `$XDG_DATA_HOME/botd/postgres/` on a Unix socket only, or a `postgres://` URL of the user's own server, whose password comes from a file or an environment variable, never from the config. With a URL, botd needs a role that can create roles, or the user runs the SQL `botd store setup --print` writes."
    set_at = "boot"
    default = "managed"
}

ael.Config(ref.component("store"), "postgres_bin") {
    title = "store.postgres_bin"
    statement = "The directory holding `initdb`, `postgres` and `pg_ctl` for the managed cluster, which must be PostgreSQL 16 or newer. Empty means the first directory with all three whose `postgres` is that new, looking on `PATH`, then where `pg_config --bindir` points, then in `/usr/lib/postgresql/*/bin` and in Homebrew's `postgresql@*/bin`, the newest version first."
    set_at = "boot"
}

ael.Config(ref.component("store"), "inline_limit") {
    title = "store.inline_limit"
    statement = "The largest step body kept in the row. A larger body is stored as an attachment by content hash and the row links to it."
    set_at = "dynamic"
    default = "64KiB"
}

ael.Decision("one_postgres_database") {
    title = "All storage is one PostgreSQL database"
    statement = "The event log, read models, receipts, pending effects and the activity log of finer steps live in one PostgreSQL database, which botd runs itself by default. While it is unreachable botd accepts no new work and says why in `botd status` and in every front end. An existing SQLite `botd.db` is imported once, in sequence order, and kept."
    rationale = "The user wants the full record in PostgreSQL so it can be queried, joined and searched in one place, and wants each bot kept to its own history by the database itself. Database roles and row-level security give that for any query. One database means one thing to run, back up and query."
    rejected_alternatives = {
        postgres_beside_sqlite = "Keeps the finished SQLite store and lets botd run without PostgreSQL, but means two databases, a copy of every event, and two things to back up. The user chose one database."
        activity_in_sqlite = "No new process, but SQLite has no roles, so per-bot isolation would rest on botd's query code and raw SQL could not be offered to agents safely."
        database_url_for_agents = "Each agent would hold a password, and a statement could switch to another role with `set role`."
    }
    motivated_by = [ref.requirement("everything_is_on_the_record"), ref.requirement("durable_threads")]
    governs = [ref.component("store"), ref.interface("event_log_format")]
}
