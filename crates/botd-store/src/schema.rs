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
pub const SCHEMA_VERSION: u32 = 5;

/// Version of the read-model tables. When a build changes their shape it
/// bumps this and edits [`READ_MODEL_TABLES`]; opening an older database then
/// drops every `rm_` table and rebuilds them from the log.
pub const READ_MODEL_VERSION: u32 = 6;

/// The table every write transaction locks, in `EXCLUSIVE` mode, before it
/// reads anything: `LOCK TABLE botd_write_lock IN EXCLUSIVE MODE`. It makes
/// writers take turns, so a writer that assigns `max(sequence) + 1` sees every
/// commit before it, and sequences have no gaps and follow commit order. The
/// recorder, an import and a prune lock it the same way.
///
/// It is a table, and not an advisory lock, because a reader cannot name it.
/// Any role may call `pg_advisory_xact_lock(key)` for any key, so an agent
/// could take the key writers waited on and hold it as long as a statement
/// may run, and every commit would time out waiting. A table lock needs a
/// privilege on the table, and no reader role has one on this table, and
/// `SELECT` on the others allows `ACCESS SHARE` alone, which `EXCLUSIVE` does
/// not wait for. The table holds no rows and nothing reads it.
pub const WRITE_LOCK_TABLE: &str = "botd_write_lock";

/// The one advisory lock botd takes, and only to make [`WRITE_LOCK_TABLE`]:
/// two opens of a database that has none could both try. An open takes it
/// only while the table is missing, so once the table exists nothing waits on
/// it, and a role that holds the key blocks no writer. See
/// [`begin_migration`](crate::connection::begin_migration).
pub(crate) const MAKE_WRITE_LOCK: i64 = 0x0062_6f74_6402;

/// Makes [`WRITE_LOCK_TABLE`], for a database of any version. It is not a
/// migration, because a migration runs holding the lock, so the table comes
/// before the first one. It runs in the transaction that migrates, so a crash
/// leaves no table in a database without a schema version. The column is only
/// there so the schema listings in the tests show the table.
pub(crate) const WRITE_LOCK_DDL: &str = "
CREATE TABLE IF NOT EXISTS botd_write_lock (locked boolean);
REVOKE ALL ON botd_write_lock FROM PUBLIC;
";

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
    READERS_MIGRATION,
    ORIGINS_MIGRATION,
    PEER_RECEIPTS_MIGRATION,
];

/// A remote command id is unique only at its issuer. Keep its original
/// request and local result together for as long as the command receipt.
const PEER_RECEIPTS_MIGRATION: &str = r"
CREATE TABLE peer_receipts (
    issuer text NOT NULL,
    remote_command text NOT NULL,
    local_command text NOT NULL UNIQUE REFERENCES command_receipts(command_id),
    request text NOT NULL,
    task_id text NOT NULL,
    PRIMARY KEY (issuer, remote_command)
);
REVOKE ALL ON peer_receipts FROM PUBLIC;
CREATE TRIGGER peer_receipts_permanent BEFORE UPDATE OR DELETE ON peer_receipts
    FOR EACH ROW EXECUTE FUNCTION botd_refuse_change('peer receipts are permanent');
CREATE TRIGGER peer_receipts_no_truncate BEFORE TRUNCATE ON peer_receipts
    FOR EACH STATEMENT EXECUTE FUNCTION botd_refuse_change('peer receipts are permanent');
";

/// Version 2: the activity log. `steps` holds the finer steps that are not
/// domain events, and the two views read them.
///
/// A step's ids are text and `COLLATE "C"`, as an event's stream is, so a
/// filter on the `activity` view uses the table's indexes: `session` is the thread's
/// id, whether the thread is a session or a bot's, and `bot` is the bot's id
/// where the step belongs to one. `body` is `jsonb`, so a query can reach into it; the writer replaces a NUL in a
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

/// Version 4: who wrote each event.
///
/// An event's `origin` is `jsonb` in the shape of `botd_domain::Origin`: its
/// author's address, how it came in, and whom it acts for. It is a column and
/// not part of the payload, so no payload changes and the event schema stays
/// as it was. An event written before this version has none, and the
/// `activity` view shows it as `{}`. A pending effect keeps the origin of the
/// batch that owes it in a column of its own. A step's `origin` is already
/// `jsonb`. The view is made again to read the column.
const ORIGINS_MIGRATION: &str = r"
ALTER TABLE events ADD COLUMN IF NOT EXISTS origin jsonb;
ALTER TABLE pending_effects ADD COLUMN IF NOT EXISTS origin jsonb;

-- The expressions the `activity` view shows and `--from` filters on, so a
-- filter on a log of millions of rows is an index scan.
CREATE INDEX IF NOT EXISTS events_author ON events ((coalesce(origin, '{}'::jsonb)->>'author'));
CREATE INDEX IF NOT EXISTS steps_author ON steps ((origin->>'author'));

-- The events whose origin says whom a turn, an inbox item or a held step
-- acts for, newest first in a stream.
CREATE INDEX IF NOT EXISTS events_origin_roots ON events (stream, type, version DESC)
    WHERE type IN ('turn_queued', 'turn_starting', 'inbox_queued', 'decision_raised');

DROP VIEW IF EXISTS activity;

CREATE VIEW activity WITH (security_invoker = true) AS
SELECT id, at, bot, session, thread, task, turn, kind, phase, span, origin, summary,
       body, body_attachment, coalesce(written_at, at) AS written
FROM steps
UNION ALL
SELECT botd_event_uuid(e.sequence),
       to_timestamp(e.recorded_at / 1000.0),
       NULL::text,
       botd_stream_thread(e.stream),
       botd_stream_thread(e.stream),
       NULL::text,
       e.doc->>'turn',
       'event.' || e.type,
       'point',
       NULL::uuid,
       coalesce(e.origin, '{}'::jsonb),
       left(e.payload, 200),
       e.doc,
       NULL::text,
       coalesce(e.written_at, to_timestamp(e.recorded_at / 1000.0))
FROM (SELECT events.*,
             CASE WHEN position('\u0000' IN payload) > 0 THEN NULL ELSE payload::jsonb END AS doc
      FROM events) e;
";

/// Version 3: who may read the activity log.
///
/// Row-level security on `events` and `steps` shows a reader the rows of its
/// own role and no others. A reader is a role with no login: one per session,
/// one per bot, both members of a base role that holds the `SELECT` grants.
/// The roles are cluster-wide, so each name starts with a tag from this
/// database's log id and holds a hash of the session or bot it stands for,
/// and no id shows in `pg_roles`.
///
/// What a role may read is data, in `botd_reach`: one row for each session or
/// bot id it reaches. A session's role reaches its own session, and a bot's
/// role reaches the bot and exactly the bots in the list it was last made
/// with, which is the one the caller gave when it asked. Nothing follows a
/// chain, so a bot reaches the bots it oversees and not the ones they do. A
/// role reads only its own rows of the table. The policies compare a plain
/// id with the array of ids `botd_visible` returns, which the planner works
/// out once for the query, so an index on the column serves the policy.
/// `botd_stream_thread` is the one expression of the thread a stream holds,
/// which the events index, the policy and the `activity` view share.
///
/// This migration makes the table, the policies, the helper functions and the
/// prune function, which need no role to exist. [`HARDENING`] takes the right
/// to call them away from `PUBLIC`. The roles, and the login that
/// reaches them, are made by `botd_ensure_log_roles` and its siblings, which
/// need `CREATEROLE`, when a reader first asks. The owner of the tables, and
/// a superuser, are not subject to the policies, so the engine reads and
/// writes as before and the user reads everything.
///
/// The append-only trigger on `steps` lets a row go when the transaction has
/// set `botd.pruning`. `botd_prune_steps` sets it, and so may any session
/// that can run statements as the owner of the table, whom botd trusts: the
/// guard stops a mistake and a reader, not the owner. It never touches
/// `events`.
const READERS_MIGRATION: &str = r#"
CREATE INDEX steps_session ON steps (session, at) WHERE session IS NOT NULL;

CREATE FUNCTION botd_reader_hash(name text) RETURNS text
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$ SELECT encode(substr(sha256(convert_to(name, 'UTF8')), 1, 10), 'hex') $$;

CREATE FUNCTION botd_stream_thread(stream text) RETURNS text
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$ SELECT CASE WHEN stream LIKE 'thread:%' THEN substr(stream, 8) END $$;

DROP INDEX events_thread;
CREATE INDEX events_thread ON events (botd_stream_thread(stream));

-- When a row was written, by the database's clock. Every writer, the engine's
-- commit and the recorder alike, holds the write lock from before it inserts
-- until it commits, so a row that commits later is written later, and a reader
-- that follows the log by this time, on from the last row it saw, misses none.
-- Only the database host's clock stepping back could break that, by the size
-- of the step, and for the rows written in it. A row from before this
-- migration has none, and the view reads its own time.
ALTER TABLE steps ADD COLUMN written_at timestamptz;
ALTER TABLE steps ALTER COLUMN written_at SET DEFAULT clock_timestamp();
ALTER TABLE events ADD COLUMN written_at timestamptz;
ALTER TABLE events ALTER COLUMN written_at SET DEFAULT clock_timestamp();
CREATE INDEX steps_written ON steps ((coalesce(written_at, at)), id);
CREATE INDEX events_written ON events (
    (coalesce(written_at, to_timestamp(recorded_at / 1000.0))), (botd_event_uuid(sequence)));

DROP VIEW spans;
DROP VIEW activity;

CREATE VIEW activity WITH (security_invoker = true) AS
SELECT id, at, bot, session, thread, task, turn, kind, phase, span, origin, summary,
       body, body_attachment, coalesce(written_at, at) AS written
FROM steps
UNION ALL
SELECT botd_event_uuid(e.sequence),
       to_timestamp(e.recorded_at / 1000.0),
       NULL::text,
       botd_stream_thread(e.stream),
       botd_stream_thread(e.stream),
       NULL::text,
       e.doc->>'turn',
       'event.' || e.type,
       'point',
       NULL::uuid,
       '{}'::jsonb,
       left(e.payload, 200),
       e.doc,
       NULL::text,
       coalesce(e.written_at, to_timestamp(e.recorded_at / 1000.0))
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

-- What each reader role reaches: the ids of the sessions (kind 's') and the
-- bots (kind 'b') whose rows it may read. A role reads its own rows only.
CREATE TABLE botd_reach (
    reader name NOT NULL,
    kind text NOT NULL CHECK (kind IN ('s', 'b')),
    id text COLLATE "C" NOT NULL,
    PRIMARY KEY (reader, kind, id)
);
ALTER TABLE botd_reach ENABLE ROW LEVEL SECURITY;
CREATE POLICY botd_reach_own ON botd_reach FOR SELECT USING (reader = current_user);

-- The ids of one kind that the current role reaches.
CREATE FUNCTION botd_visible(of_kind text) RETURNS text[]
    LANGUAGE sql STABLE
    AS $$ SELECT coalesce(array_agg(r.id), '{}') FROM botd_reach r
          WHERE r.reader = current_user AND r.kind = of_kind $$;

ALTER TABLE steps ENABLE ROW LEVEL SECURITY;
CREATE POLICY steps_scoped ON steps FOR SELECT USING (
    bot = ANY ((SELECT botd_visible('b'))::text[])
    OR session = ANY ((SELECT botd_visible('s'))::text[])
);

ALTER TABLE events ENABLE ROW LEVEL SECURITY;
CREATE POLICY events_scoped ON events FOR SELECT USING (
    botd_stream_thread(stream) = ANY ((SELECT botd_visible('s'))::text[])
);

-- A step may be deleted when the transaction has set botd.pruning, which
-- botd_prune_steps does. Whoever owns the table may set it too, and is
-- trusted: the guard is for a mistake and for a reader, which cannot write.
CREATE FUNCTION botd_steps_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' AND current_setting('botd.pruning', true) = 'on' THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'the activity log is append-only' USING ERRCODE = 'restrict_violation';
END
$$;

DROP TRIGGER steps_append_only ON steps;
CREATE TRIGGER steps_append_only BEFORE UPDATE OR DELETE ON steps
    FOR EACH ROW EXECUTE FUNCTION botd_steps_guard();

CREATE INDEX steps_attachment ON steps (body_attachment) WHERE body_attachment IS NOT NULL;

-- The body files the steps a prune deleted linked, kept until the files are
-- removed or found to be in use. The prune commits before it touches a file,
-- and a failure or a crash between the two would otherwise leave the files
-- with nothing to say they are unwanted: the next prune takes them from here.
-- Nobody reads it but the owner.
CREATE TABLE botd_body_files (hash text PRIMARY KEY);
REVOKE ALL ON botd_body_files FROM PUBLIC;

-- Deletes the steps before `cutoff`, queues the body files they linked, and
-- says how many steps went.
CREATE FUNCTION botd_prune_steps(cutoff timestamptz) RETURNS bigint
    LANGUAGE plpgsql AS $$
DECLARE
    removed bigint;
BEGIN
    PERFORM set_config('botd.pruning', 'on', true);
    WITH gone AS (DELETE FROM steps WHERE at < cutoff RETURNING body_attachment),
         queued AS (
             INSERT INTO botd_body_files (hash)
             SELECT DISTINCT body_attachment FROM gone WHERE body_attachment IS NOT NULL
             ON CONFLICT DO NOTHING)
    SELECT count(*) INTO removed FROM gone;
    PERFORM set_config('botd.pruning', 'off', true);
    RETURN removed;
END
$$;

CREATE FUNCTION botd_role_tag() RETURNS text LANGUAGE sql STABLE
    AS $$ SELECT 'botd_' || left(replace(value, '-', ''), 12) FROM meta WHERE key = 'log_id' $$;

-- The base role and the login, and the SELECT grants the readers inherit.
-- Called with the SCRAM verifier of the login's password, so the password
-- itself never reaches the server's log.
CREATE FUNCTION botd_ensure_log_roles(verifier text) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    tag text := botd_role_tag();
    base text := tag || '_reader';
    login text := tag || '_log';
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = base) THEN
        EXECUTE format('CREATE ROLE %I NOLOGIN', base);
    END IF;
    EXECUTE format('GRANT SELECT ON events, steps, activity, spans, botd_reach TO %I', base);
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = login) THEN
        EXECUTE format(
            'CREATE ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS NOINHERIT',
            login);
    END IF;
    EXECUTE format('ALTER ROLE %I PASSWORD %L', login, verifier);
    RETURN login;
END
$$;

-- A reader's role, made if it is missing. The login may grant the role to
-- itself, which is how a query reaches it for the length of one transaction.
CREATE FUNCTION botd_make_reader(kind text, name text) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    tag text := botd_role_tag();
    reader text := tag || '_' || kind || '_' || botd_reader_hash(name);
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = reader) THEN
        EXECUTE format('CREATE ROLE %I NOLOGIN IN ROLE %I', reader, tag || '_reader');
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_auth_members
        WHERE roleid = reader::regrole AND member = (tag || '_log')::regrole AND admin_option
    ) THEN
        EXECUTE format('GRANT %I TO %I WITH ADMIN TRUE, INHERIT FALSE, SET FALSE',
                       reader, tag || '_log');
    END IF;
    INSERT INTO botd_reach (reader, kind, id) VALUES (reader, kind, name) ON CONFLICT DO NOTHING;
    RETURN reader;
END
$$;

CREATE FUNCTION botd_ensure_session_role(session text) RETURNS text LANGUAGE sql
    AS $$ SELECT botd_make_reader('s', session) $$;

-- A bot's role, reaching the bot and exactly the bots in `oversees`: the
-- list replaces whatever the role reached before.
CREATE FUNCTION botd_ensure_bot_role(bot text, oversees text[]) RETURNS text LANGUAGE plpgsql AS $$
DECLARE
    me text := botd_make_reader('b', bot);
BEGIN
    DELETE FROM botd_reach r
    WHERE r.reader = me AND NOT (r.kind = 'b' AND r.id = ANY (array_append(oversees, bot)));
    INSERT INTO botd_reach (reader, kind, id)
    SELECT me, 'b', o FROM unnest(oversees) AS o
    ON CONFLICT DO NOTHING;
    RETURN me;
END
$$;
"#;

/// Takes the right to call botd's functions, and to take an advisory lock,
/// away from `PUBLIC`, which a function has by default.
///
/// It is not a migration. It runs on every open of the store and when the
/// activity log's login is made, and after a restore, so a database that lost
/// its privileges, to `pg_restore --no-acl` or to a hand restore, has them
/// again at the next open, though its schema version says no migration is
/// due. It is idempotent, and runs in the migration's transaction. Only the
/// owner of a function, or a superuser, may revoke its privileges: for anyone
/// else this does nothing.
///
/// A reader role must not call the `botd_` functions, which make roles,
/// change what a bot reaches and delete steps. botd's writers lock a table no
/// reader may lock, and take no advisory lock, so a reader that takes one
/// blocks no writer. The functions that take one are still taken away from
/// `PUBLIC`: a lock only the owner can name is one less thing an agent's
/// statement can hold, and a lock taken for the session would outlive the
/// question that took it. The release functions stay callable.
pub(crate) const HARDENING: &str = "
REVOKE ALL ON FUNCTION botd_prune_steps(timestamptz) FROM PUBLIC;
REVOKE ALL ON FUNCTION botd_role_tag() FROM PUBLIC;
REVOKE ALL ON FUNCTION botd_ensure_log_roles(text) FROM PUBLIC;
REVOKE ALL ON FUNCTION botd_make_reader(text, text) FROM PUBLIC;
REVOKE ALL ON FUNCTION botd_ensure_session_role(text) FROM PUBLIC;
REVOKE ALL ON FUNCTION botd_ensure_bot_role(text, text[]) FROM PUBLIC;

DO $$
DECLARE
    f regprocedure;
BEGIN
    FOR f IN
        SELECT p.oid::regprocedure FROM pg_proc p
        WHERE p.pronamespace = 'pg_catalog'::regnamespace
          AND p.proname IN ('pg_advisory_lock', 'pg_advisory_lock_shared',
                            'pg_try_advisory_lock', 'pg_try_advisory_lock_shared',
                            'pg_advisory_xact_lock', 'pg_advisory_xact_lock_shared',
                            'pg_try_advisory_xact_lock', 'pg_try_advisory_xact_lock_shared')
    LOOP
        EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC', f);
    END LOOP;
EXCEPTION WHEN insufficient_privilege THEN
    NULL;
END
$$;
";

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
    profile text NOT NULL,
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
    bot_id text,
    opened_by text
);

CREATE TABLE rm_bots (
    bot_id text COLLATE "C" PRIMARY KEY,
    name text NOT NULL,
    description text NOT NULL,
    standing_thread text,
    standing_profile text,
    removed boolean NOT NULL,
    created_at bigint NOT NULL,
    CHECK ((standing_thread IS NULL) = (standing_profile IS NULL))
);

CREATE INDEX rm_threads_activity ON rm_threads (last_activity_at, thread_id);
CREATE INDEX rm_threads_project ON rm_threads (project_id, last_activity_at, thread_id);
CREATE INDEX rm_threads_active ON rm_threads (thread_id) WHERE active_turn IS NOT NULL;
CREATE INDEX rm_threads_opened ON rm_threads (opened_by) WHERE opened_by IS NOT NULL;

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
/// The password of the login agents' questions use. A restore removes it, and
/// the next open of the log makes another.
pub(crate) const META_LOGIN_PASSWORD: &str = "log_login_password";
