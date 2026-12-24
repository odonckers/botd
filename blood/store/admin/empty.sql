SET LOCAL search_path = pg_catalog, public, pg_temp;
DO $$
BEGIN
    IF NOT pg_try_advisory_xact_lock(1651471460, 5)
        OR EXISTS (SELECT FROM pg_class WHERE relnamespace = 'public'::regnamespace)
        OR EXISTS (SELECT FROM pg_proc WHERE pronamespace = 'public'::regnamespace)
        OR EXISTS (SELECT FROM pg_type WHERE typnamespace = 'public'::regnamespace)
    THEN
        RAISE EXCEPTION 'restore requires an empty, idle destination';
    END IF;
END
$$;
