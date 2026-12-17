-- user_version 1
-- meta event_schema_version 2
-- meta read_model_version 3

CREATE TRIGGER command_receipts_no_delete BEFORE DELETE ON command_receipts
BEGIN SELECT RAISE(ABORT, 'command receipts are permanent'); END;

CREATE TRIGGER command_receipts_no_update BEFORE UPDATE ON command_receipts
BEGIN SELECT RAISE(ABORT, 'command receipts are permanent'); END;

CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'the event log is append-only'); END;

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'the event log is append-only'); END;

CREATE TABLE command_receipts (
    command_id TEXT PRIMARY KEY,
    stream TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    first_sequence INTEGER,
    end_sequence INTEGER,
    rejection TEXT,
    CHECK ((rejection IS NULL) = (first_sequence IS NOT NULL AND end_sequence IS NOT NULL))
) STRICT;

CREATE TABLE events (
    sequence INTEGER PRIMARY KEY,
    stream TEXT NOT NULL,
    version INTEGER NOT NULL,
    command_id TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    schema_version INTEGER NOT NULL,
    type TEXT NOT NULL,
    payload TEXT NOT NULL,
    UNIQUE (stream, version)
) STRICT;

CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE pending_effects (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    command_id TEXT NOT NULL UNIQUE,
    source_command TEXT NOT NULL,
    target TEXT NOT NULL,
    kind TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    payload TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_attempt_at INTEGER,
    last_error TEXT
) STRICT;

CREATE TABLE rm_item_results (
    thread_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY (thread_id, item_id)
) STRICT;

CREATE TABLE rm_items (
    thread_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    item_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    status TEXT NOT NULL,
    content TEXT NOT NULL,
    result_kind TEXT,
    exit_code INTEGER,
    is_error INTEGER,
    PRIMARY KEY (thread_id, position),
    UNIQUE (thread_id, item_id)
) STRICT;

CREATE TABLE rm_projects (
    project_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    root TEXT NOT NULL,
    removed INTEGER NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE rm_requests (
    thread_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    request_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    details TEXT NOT NULL,
    resolution TEXT,
    PRIMARY KEY (thread_id, position),
    UNIQUE (thread_id, request_id)
) STRICT;

CREATE TABLE rm_threads (
    thread_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    title TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    permission_mode TEXT NOT NULL,
    archived INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    last_activity_at INTEGER NOT NULL,
    turn_count INTEGER NOT NULL,
    queued_turns INTEGER NOT NULL,
    item_count INTEGER NOT NULL,
    active_turn TEXT,
    active_phase TEXT,
    tools TEXT NOT NULL,
    origin TEXT NOT NULL
) STRICT;

CREATE TABLE rm_turns (
    thread_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    turn_id TEXT NOT NULL,
    prompt_item TEXT NOT NULL,
    phase TEXT NOT NULL,
    settings TEXT,
    interrupt_requested INTEGER NOT NULL,
    usage TEXT,
    outcome TEXT,
    checkpoint TEXT,
    PRIMARY KEY (thread_id, ordinal),
    UNIQUE (thread_id, turn_id)
) STRICT;

CREATE TABLE sqlite_sequence(name,seq);

CREATE INDEX rm_threads_active ON rm_threads (thread_id) WHERE active_turn IS NOT NULL;

CREATE INDEX rm_threads_activity ON rm_threads (last_activity_at, thread_id);

CREATE INDEX rm_threads_project ON rm_threads (project_id, last_activity_at, thread_id);
