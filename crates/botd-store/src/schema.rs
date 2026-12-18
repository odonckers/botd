//! The SQL schema and its versions.
//!
//! Everything lives in the `public` schema of the database. Ids that are
//! compared for order (`stream`, `project_id`, `thread_id`) are `COLLATE "C"`,
//! so a page cursor means the same on a server of any locale. Payloads are
//! `text`, not `jsonb`: the bytes written are the bytes read, and a `\u0000`
//! in a transcript, which `jsonb` refuses, is stored.

/// Version of the durable tables (the log, receipts, pending effects, steps,
/// meta), kept in `meta` under `schema_version`. Changed only by appending to
/// [`MIGRATIONS`].
pub const SCHEMA_VERSION: u32 = 2;

/// Version of the read-model tables. When a build changes their shape it
/// bumps this and edits [`READ_MODEL_TABLES`]; opening an older database then
/// drops every `rm_` table and rebuilds them from the log.
pub const READ_MODEL_VERSION: u32 = 4;

/// The key of the one advisory lock every write transaction takes before it
/// reads anything, as `pg_advisory_xact_lock(WRITE_LOCK)`. It makes writers
/// take turns, so a writer that assigns `max(sequence) + 1` sees every commit
/// before it, and sequences have no gaps and follow commit order. Anything
/// else that writes the log, such as an import, takes it the same way. It is
/// the ASCII of `botd` and a one.
pub const WRITE_LOCK: i64 = 0x0062_6f74_6401;

/// Forward-only migrations of the durable tables. Entry `n` takes the schema
/// from version `n` to `n + 1`. Each runs in one transaction with the
/// version bump, so a crash leaves the previous version intact.
pub(crate) const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE meta (
    key text PRIMARY KEY,
    value text NOT NULL
);

CREATE FUNCTION botd_refuse_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '%', TG_ARGV[0] USING ERRCODE = 'restrict_violation';
END
$$;

CREATE TABLE events (
    sequence bigint PRIMARY KEY,
    stream text COLLATE "C" NOT NULL,
    version bigint NOT NULL,
    command_id text NOT NULL,
    recorded_at bigint NOT NULL,
    schema_version integer NOT NULL,
    type text NOT NULL,
    payload text NOT NULL,
    UNIQUE (stream, version)
);

CREATE TRIGGER events_append_only BEFORE UPDATE OR DELETE ON events
    FOR EACH ROW EXECUTE FUNCTION botd_refuse_change('the event log is append-only');
CREATE TRIGGER events_no_truncate BEFORE TRUNCATE ON events
    FOR EACH STATEMENT EXECUTE FUNCTION botd_refuse_change('the event log is append-only');

CREATE TABLE command_receipts (
    command_id text PRIMARY KEY,
    stream text NOT NULL,
    recorded_at bigint NOT NULL,
    first_sequence bigint,
    end_sequence bigint,
    rejection text,
    CHECK ((rejection IS NULL) = (first_sequence IS NOT NULL AND end_sequence IS NOT NULL))
);

CREATE TRIGGER command_receipts_permanent BEFORE UPDATE OR DELETE ON command_receipts
    FOR EACH ROW EXECUTE FUNCTION botd_refuse_change('command receipts are permanent');
CREATE TRIGGER command_receipts_no_truncate BEFORE TRUNCATE ON command_receipts
    FOR EACH STATEMENT EXECUTE FUNCTION botd_refuse_change('command receipts are permanent');

CREATE TABLE pending_effects (
    position bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    command_id text NOT NULL UNIQUE,
    source_command text NOT NULL,
    target text NOT NULL,
    kind text NOT NULL,
    schema_version integer NOT NULL,
    payload text NOT NULL,
    created_at bigint NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    last_attempt_at bigint,
    last_error text
);
"#,
    STEPS_MIGRATION,
];

/// Version 2: the activity log. `steps` holds the finer steps that are not
/// domain events, and the two views read them.
///
/// A step's ids are text and `COLLATE "C"`, as an event's stream is, so a
/// filter on the `activity` view uses the table's indexes: `session` is the thread's
/// id until bots exist, because every thread is a session with no bot. `body`
/// is `jsonb`, so a query can reach into it; the writer replaces a NUL in a
/// string, which `jsonb` refuses, before it inserts.
///
/// The views are `security_invoker`, so a reader's own row-level security
/// applies to the rows they return, not the owner's.
///
/// An event has no id of its own, so `activity` gives each one the UUID that
/// `botd_event_uuid` makes of its sequence: version 8, with the sequence in
/// the last twelve hex digits. `botd_event_sequence` reads it back. An
/// event's `body` is its payload as `jsonb`, or null for a payload that holds
/// a NUL, which an import of a log from before NULs were refused may bring.
/// Two expression indexes on `events` let a filter on the view's `thread` or
/// `at` use an index.
const STEPS_MIGRATION: &str = r#"
CREATE TABLE steps (
    id uuid PRIMARY KEY,
    at timestamptz NOT NULL,
    bot text COLLATE "C",
    session text COLLATE "C",
    thread text COLLATE "C",
    task text COLLATE "C",
    turn text COLLATE "C",
    kind text NOT NULL,
    phase text NOT NULL DEFAULT 'point',
    span uuid,
    origin jsonb NOT NULL,
    summary text NOT NULL,
    body jsonb,
    body_attachment text,
    CONSTRAINT steps_id_is_v7 CHECK ((get_byte(uuid_send(id), 6) >> 4) = 7),
    CONSTRAINT steps_phase CHECK (phase IN ('point', 'start', 'end')),
    CONSTRAINT steps_span CHECK ((phase = 'point') = (span IS NULL)),
    CONSTRAINT steps_body CHECK (body IS NULL OR body_attachment IS NULL)
);

CREATE INDEX steps_at ON steps (at, id);
CREATE INDEX steps_thread ON steps (thread, at) WHERE thread IS NOT NULL;
CREATE INDEX steps_bot ON steps (bot, at) WHERE bot IS NOT NULL;
CREATE INDEX steps_kind ON steps (kind, at);
CREATE INDEX steps_span ON steps (span) WHERE span IS NOT NULL;

CREATE TRIGGER steps_append_only BEFORE UPDATE OR DELETE ON steps
    FOR EACH ROW EXECUTE FUNCTION botd_refuse_change('the activity log is append-only');
CREATE TRIGGER steps_no_truncate BEFORE TRUNCATE ON steps
    FOR EACH STATEMENT EXECUTE FUNCTION botd_refuse_change('the activity log is append-only');

CREATE FUNCTION botd_event_uuid(sequence bigint) RETURNS uuid
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$ SELECT ('00000000-0000-8000-8000-' || lpad(to_hex(sequence), 12, '0'))::uuid $$;

CREATE FUNCTION botd_event_sequence(id uuid) RETURNS bigint
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$ SELECT CASE WHEN id::text LIKE '00000000-0000-8000-8000-%'
                      THEN ('x' || right(id::text, 12))::bit(48)::bigint END $$;

CREATE INDEX events_thread ON events ((CASE WHEN stream LIKE 'thread:%' THEN substr(stream, 8) END));
CREATE INDEX events_recorded_at ON events ((to_timestamp(recorded_at / 1000.0)));

CREATE VIEW activity WITH (security_invoker = true) AS
SELECT id, at, bot, session, thread, task, turn, kind, phase, span, origin, summary,
       body, body_attachment
FROM steps
UNION ALL
SELECT botd_event_uuid(e.sequence),
       to_timestamp(e.recorded_at / 1000.0),
       NULL::text,
       CASE WHEN e.stream LIKE 'thread:%' THEN substr(e.stream, 8) END,
       CASE WHEN e.stream LIKE 'thread:%' THEN substr(e.stream, 8) END,
       NULL::text,
       e.doc->>'turn',
       'event.' || e.type,
       'point',
       NULL::uuid,
       '{}'::jsonb,
       left(e.payload, 200),
       e.doc,
       NULL::text
FROM (SELECT events.*,
             CASE WHEN position('\u0000' IN payload) > 0 THEN NULL ELSE payload::jsonb END AS doc
      FROM events) e;

CREATE VIEW spans WITH (security_invoker = true) AS
SELECT s.span,
       s.kind,
       s.bot,
       s.session,
       s.thread,
       s.task,
       s.turn,
       s.origin,
       s.summary,
       s.at AS started,
       e.at AS ended,
       e.at - s.at AS duration,
       e.id IS NULL AS open,
       s.id AS start_id,
       e.id AS end_id,
       s.body AS start_body,
       e.body AS end_body,
       s.body_attachment AS start_attachment,
       e.body_attachment AS end_attachment
FROM steps s
LEFT JOIN steps e ON e.span = s.span AND e.phase = 'end'
WHERE s.phase = 'start';
"#;

/// The read-model tables of [`READ_MODEL_VERSION`]. Every name starts with
/// `rm_`, which is how a rebuild finds the tables to drop.
pub(crate) const READ_MODEL_TABLES: &str = r#"
CREATE TABLE rm_projects (
    project_id text COLLATE "C" PRIMARY KEY,
    title text NOT NULL,
    root text NOT NULL,
    removed boolean NOT NULL,
    created_at bigint NOT NULL
);

CREATE TABLE rm_threads (
    thread_id text COLLATE "C" PRIMARY KEY,
    project_id text NOT NULL,
    title text NOT NULL,
    provider text NOT NULL,
    model text NOT NULL,
    permission_mode text NOT NULL,
    archived boolean NOT NULL,
    created_at bigint NOT NULL,
    last_activity_at bigint NOT NULL,
    turn_count integer NOT NULL,
    queued_turns integer NOT NULL,
    item_count bigint NOT NULL,
    active_turn text,
    active_phase text,
    tools text NOT NULL,
    origin text NOT NULL,
    bot_id text
);

CREATE TABLE rm_bots (
    bot_id text COLLATE "C" PRIMARY KEY,
    name text NOT NULL,
    standing_thread text,
    standing_provider text,
    generation integer NOT NULL,
    removed boolean NOT NULL,
    created_at bigint NOT NULL
);

CREATE INDEX rm_threads_activity ON rm_threads (last_activity_at, thread_id);
CREATE INDEX rm_threads_project ON rm_threads (project_id, last_activity_at, thread_id);
CREATE INDEX rm_threads_active ON rm_threads (thread_id) WHERE active_turn IS NOT NULL;

CREATE TABLE rm_turns (
    thread_id text NOT NULL,
    ordinal integer NOT NULL,
    turn_id text NOT NULL,
    prompt_item text NOT NULL,
    phase text NOT NULL,
    settings text,
    interrupt_requested boolean NOT NULL,
    usage text,
    outcome text,
    checkpoint text,
    PRIMARY KEY (thread_id, ordinal),
    UNIQUE (thread_id, turn_id)
);

CREATE TABLE rm_items (
    thread_id text NOT NULL,
    position bigint NOT NULL,
    item_id text NOT NULL,
    turn_id text NOT NULL,
    status text NOT NULL,
    content text NOT NULL,
    result_kind text,
    exit_code integer,
    is_error boolean,
    PRIMARY KEY (thread_id, position),
    UNIQUE (thread_id, item_id)
);

CREATE TABLE rm_item_results (
    thread_id text NOT NULL,
    item_id text NOT NULL,
    result text NOT NULL,
    PRIMARY KEY (thread_id, item_id)
);

CREATE TABLE rm_requests (
    thread_id text NOT NULL,
    position bigint NOT NULL,
    request_id text NOT NULL,
    turn_id text NOT NULL,
    details text NOT NULL,
    resolution text,
    PRIMARY KEY (thread_id, position),
    UNIQUE (thread_id, request_id)
);
"#;

/// Meta keys.
pub(crate) const META_SCHEMA_VERSION: &str = "schema_version";
pub(crate) const META_LOG_ID: &str = "log_id";
pub(crate) const META_READ_MODEL_VERSION: &str = "read_model_version";
pub(crate) const META_EVENT_SCHEMA_VERSION: &str = "event_schema_version";
