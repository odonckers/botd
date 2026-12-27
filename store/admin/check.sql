-- A custom dump omits privileges. Repair them before publishing any rows.
SET LOCAL search_path = pg_catalog, public, pg_temp;
ALTER TABLE pg_temp.restored_inventory ADD CHECK (fingerprint = :'expected');
DO $$
BEGIN
    IF (SELECT value FROM public.meta WHERE key='schema_version') IS DISTINCT FROM '5'
       OR (SELECT value FROM public.meta WHERE key='event_schema_version') IS DISTINCT FROM '4'
       OR (SELECT value::uuid FROM public.meta WHERE key='log_id') IS NULL
       OR coalesce((SELECT value FROM public.meta WHERE key='read_model_version'),'') NOT IN ('0','6')
       OR EXISTS (SELECT FROM unnest(ARRAY[
           'botd_write_lock','events','command_receipts','pending_effects','peer_receipts',
           'steps','botd_reach','botd_body_files','rm_projects','rm_bots','rm_threads',
           'rm_items','rm_item_results','rm_turns','rm_requests','activity','spans']) AS name
           WHERE to_regclass('public.' || name) IS NULL)
       OR EXISTS (SELECT FROM public.events WHERE schema_version NOT BETWEEN 1 AND 4
                  OR CASE WHEN position('\u0000' IN payload) > 0
                          THEN json_typeof(payload::json) IS DISTINCT FROM 'object'
                          ELSE payload::json->>'type' IS DISTINCT FROM type END)
       OR EXISTS (SELECT FROM public.events GROUP BY stream
                  HAVING min(version) <> 1 OR max(version) <> count(*))
       OR EXISTS (SELECT FROM public.events HAVING min(sequence) <> 1 OR max(sequence) <> count(*))
       -- A receipt owns exactly its contiguous half-open event range.
       -- Rejections have no bounds. Empty successes have equal bounds.
       OR EXISTS (
           SELECT FROM public.command_receipts r FULL JOIN (
               SELECT command_id, min(sequence) AS first_seq, max(sequence)+1 AS end_seq,
                      count(*) AS n, min(stream) AS stream, max(stream) AS last_stream,
                      min(recorded_at) AS stamp, max(recorded_at) AS last_stamp
               FROM public.events GROUP BY command_id
           ) e USING (command_id)
           WHERE r.command_id IS NULL
              OR CASE WHEN r.rejection IS NOT NULL THEN
                      r.first_sequence IS NOT NULL OR r.end_sequence IS NOT NULL
                      OR e.n IS NOT NULL OR json_typeof(r.rejection::json) IS DISTINCT FROM 'object'
                  WHEN e.n IS NULL THEN
                      r.first_sequence <> r.end_sequence OR r.first_sequence < 1
                      OR r.first_sequence > (SELECT count(*)+1 FROM public.events)
                  ELSE r.first_sequence <> e.first_seq OR r.end_sequence <> e.end_seq
                      OR e.n <> e.end_seq - e.first_seq
                      OR r.stream <> e.stream OR r.stream <> e.last_stream
                      OR r.recorded_at <> e.stamp OR r.recorded_at <> e.last_stamp
                 END)
       OR EXISTS (
           SELECT FROM public.pending_effects p
           LEFT JOIN public.command_receipts r ON r.command_id = p.source_command
           WHERE r.first_sequence IS NULL
              OR EXISTS (SELECT FROM public.command_receipts WHERE command_id = p.command_id))
    THEN
        RAISE EXCEPTION 'incompatible or incomplete botd store';
    END IF;
END
$$;
DELETE FROM public.meta WHERE key='log_login_password';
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
