-- Run once in an empty botd database. Keep the whole schema in one transaction.
BEGIN;
SET LOCAL search_path = public;
DO $$
BEGIN
    IF current_setting('server_version_num')::int < 160000 OR current_setting('server_encoding') <> 'UTF8'
       OR EXISTS (SELECT FROM pg_class WHERE relnamespace = 'public'::regnamespace)
       OR EXISTS (SELECT FROM pg_proc WHERE pronamespace = 'public'::regnamespace)
       OR EXISTS (SELECT FROM pg_type WHERE typnamespace = 'public'::regnamespace)
    THEN
        RAISE EXCEPTION 'initialize requires empty UTF8 PostgreSQL 16+';
    END IF;
END
$$;
CREATE TABLE botd_write_lock (locked boolean);
REVOKE ALL ON botd_write_lock FROM PUBLIC;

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
INSERT INTO meta(key, value) VALUES
    ('schema_version', '5'), ('event_schema_version', '4'),
    ('read_model_version', '6'), ('log_id', gen_random_uuid()::text);
COMMIT;
