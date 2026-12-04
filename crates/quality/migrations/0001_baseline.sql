-- The quality module's schema, squashed from its 51 migrations when it left
-- the core (core decision 0107): its own database, no tenant, nothing of the
-- core's schema. What the module reads of the core it keeps in its own
-- tables, filled from the core's API: the platform's time zone
-- (`quality.platform`), the core's events it consumes
-- (`quality.received_events`), its maintenance window
-- (`quality.maintenance`) and the worker machines the queue lets work
-- (`quality.worker_machines`).

SET LOCAL check_function_bodies = false;

CREATE SCHEMA IF NOT EXISTS quality;

--
-- Name: claim_job(text, text[], interval, interval); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.claim_job(p_worker text, p_kinds text[], p_lease interval, p_backoff interval) RETURNS TABLE(id uuid, kind text, dataset text, parameters jsonb, engine text, attempts integer)
    LANGUAGE plpgsql
    AS $$
BEGIN
    PERFORM quality.queue_check(true);
    PERFORM quality.release_expired(p_backoff);
    RETURN QUERY
    WITH next AS (
        SELECT j.id FROM quality.jobs j
        WHERE j.state = 'queued' AND j.not_before <= now() AND j.kind = ANY (p_kinds)
          AND NOT quality.in_maintenance()
        ORDER BY j.priority DESC, j.created_at
        FOR UPDATE OF j SKIP LOCKED
        LIMIT 1
    )
    UPDATE quality.jobs j
    SET state = 'running', worker = p_worker, lease_until = now() + p_lease,
        attempts = j.attempts + 1, started_at = now(), error = NULL
    FROM next
    WHERE j.id = next.id
    RETURNING j.id, j.kind, j.dataset, j.parameters, j.engine, j.attempts;
END
$$;

--
-- Name: cut_failed_step(); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.cut_failed_step() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $$
DECLARE
    last record;
BEGIN
    NEW.failed_step := NULL;
    NEW.failed_class := NULL;
    SELECT a.kind, a.class, a.done INTO last
      FROM (SELECT b.kind, r.error_class AS class, r.state = 'done' AS done,
                   b.created_at AS at
              FROM quality.job_bundles b
              LEFT JOIN quality.job_reports r ON r.run = b.run
             WHERE b.dataset = NEW.dataset
               AND (b.cut = NEW.cut AND b.kind IN ('extract', 'derive', 'evaluate')
                    OR b.cut IS NULL AND b.kind = 'prepare')
            UNION ALL
            SELECT x.kind, x.class, false, x.refused_at
              FROM quality.bundle_refusals x
             WHERE x.dataset = NEW.dataset
               AND (x.cut = NEW.cut AND x.kind IN ('extract', 'derive', 'evaluate')
                    OR x.cut IS NULL AND x.kind = 'prepare')) a
     ORDER BY a.at DESC
     LIMIT 1;
    -- A last step that ended done did not fail: the cut failed before the
    -- next one was asked, and says no step.
    IF FOUND AND last.done IS NOT TRUE THEN
        NEW.failed_step := last.kind;
        NEW.failed_class := last.class;
    END IF;
    RETURN NEW;
END;
$$;

--
-- Name: finish_job(uuid, text, text, interval); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.finish_job(p_id uuid, p_worker text, p_error text, p_backoff interval) RETURNS boolean
    LANGUAGE plpgsql
    AS $$
BEGIN
    PERFORM quality.queue_check(false);
    UPDATE quality.jobs j
    SET state = CASE WHEN p_error IS NULL THEN 'done'
                     WHEN j.attempts >= j.max_attempts THEN 'failed' ELSE 'queued' END,
        not_before = CASE WHEN p_error IS NULL THEN j.not_before
                          ELSE now() + p_backoff * power(2, greatest(j.attempts - 1, 0)) END,
        finished_at = CASE WHEN p_error IS NULL OR j.attempts >= j.max_attempts THEN now() END,
        worker = NULL,
        lease_until = NULL,
        error = p_error
    WHERE j.id = p_id AND j.worker = p_worker AND j.state = 'running';
    RETURN FOUND;
END
$$;

--
-- Name: may_use_trino(text); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.may_use_trino(p_kind text) RETURNS boolean
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT p_kind IN ('tables', 'map', 'records', 'extract')
$$;

--
-- Name: on_trino(text, boolean); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.on_trino(p_kind text, p_uses boolean) RETURNS boolean
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT quality.may_use_trino(p_kind) AND p_uses IS DISTINCT FROM false
$$;

--
-- Name: queue_allows(text, text); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.queue_allows(p_session text, p_job text) RETURNS boolean
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT p_session IS NULL OR p_session = 'approved' OR (p_session = 'draining' AND p_job = 'running')
$$;

--
-- Name: queue_check(boolean); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.queue_check(p_take boolean) RETURNS void
    LANGUAGE plpgsql
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $$
DECLARE
    v_state text := quality.queue_session_state();
    v_name text := quality.queue_session_machine();
BEGIN
    IF quality.queue_allows(v_state, CASE WHEN p_take THEN 'queued' ELSE 'running' END) THEN
        RETURN;
    END IF;
    RAISE EXCEPTION USING ERRCODE = 'insufficient_privilege', MESSAGE = CASE v_state
        WHEN 'pending' THEN format('machine %s is pending: it takes no jobs until it is approved', v_name)
        WHEN 'draining' THEN format('machine %s is draining: it finishes its jobs and takes no new one', v_name)
        ELSE format('the certificate (%s) is not a live worker''s: it takes no jobs', coalesce(nullif(v_name, ''), 'not a worker'))
    END;
END
$$;

--
-- Name: queue_machine_state(text); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.queue_machine_state(p_name text) RETURNS text
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $$
DECLARE
    v_state text;
BEGIN
    SELECT m.state INTO v_state FROM quality.worker_machines m
     WHERE m.name = p_name AND m.state <> 'retired';
    RETURN coalesce(v_state, 'unknown');
END
$$;

--
-- Name: queue_session_machine(); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.queue_session_machine() RETURNS text
    LANGUAGE sql STABLE
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $_$
    SELECT CASE WHEN s.client_dn IS NULL THEN NULL
                ELSE coalesce(pg_catalog.substring(s.client_dn, '^/O=qd/OU=worker/CN=([a-z0-9-]{1,63})$'), '')
           END
      FROM pg_catalog.pg_stat_ssl s
     WHERE s.pid = pg_catalog.pg_backend_pid()
$_$;

--
-- Name: queue_session_state(); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.queue_session_state() RETURNS text
    LANGUAGE sql
    SET search_path TO 'pg_catalog', 'pg_temp'
    AS $$
    SELECT CASE WHEN s.m IS NULL THEN NULL
                WHEN s.m = '' THEN 'unknown'
                ELSE quality.queue_machine_state(s.m)
           END
      FROM (SELECT quality.queue_session_machine() AS m) s
$$;

--
-- Name: release_expired(interval); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.release_expired(p_backoff interval) RETURNS integer
    LANGUAGE sql
    AS $$
    WITH expired AS (
        UPDATE quality.jobs
        SET state = CASE WHEN attempts >= max_attempts THEN 'failed' ELSE 'queued' END,
            not_before = now() + p_backoff * power(2, greatest(attempts - 1, 0)),
            worker = NULL,
            lease_until = NULL,
            error = 'lease expired',
            finished_at = CASE WHEN attempts >= max_attempts THEN now() END
        WHERE state = 'running' AND lease_until < now()
        RETURNING 1
    )
    SELECT count(*)::integer FROM expired
$$;

--
-- Name: renew_job(uuid, text, interval); Type: FUNCTION; Schema: quality; Owner: -
--

CREATE FUNCTION quality.renew_job(p_id uuid, p_worker text, p_lease interval) RETURNS boolean
    LANGUAGE plpgsql
    AS $$
BEGIN
    PERFORM quality.queue_check(false);
    UPDATE quality.jobs j SET lease_until = now() + p_lease
     WHERE j.id = p_id AND j.worker = p_worker AND j.state = 'running';
    RETURN FOUND;
END
$$;

SET default_tablespace = '';

SET default_table_access_method = heap;

--
-- Name: advisors; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.advisors (
    code text NOT NULL,
    email text,
    office text,
    active boolean,
    run text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: bundle_refusals; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.bundle_refusals (
    run text NOT NULL,
    kind text NOT NULL,
    dataset text,
    cut date,
    class text NOT NULL,
    refused_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: campaign_deliveries; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.campaign_deliveries (
    campaign uuid NOT NULL,
    key text NOT NULL,
    advisor text NOT NULL,
    state text NOT NULL,
    reason text,
    attempts integer DEFAULT 0 NOT NULL,
    next_try timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT campaign_deliveries_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'sent'::text, 'bounced'::text, 'failed'::text, 'not_notified'::text])))
);

--
-- Name: campaign_invitations; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.campaign_invitations (
    campaign uuid NOT NULL,
    advisor text NOT NULL,
    account text NOT NULL,
    invited_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: campaign_progress; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.campaign_progress (
    campaign uuid NOT NULL,
    dataset text NOT NULL,
    advisor text NOT NULL,
    cut date NOT NULL,
    run text NOT NULL,
    clients bigint NOT NULL,
    icd double precision,
    open_at_start bigint NOT NULL,
    closed bigint NOT NULL,
    open bigint NOT NULL,
    overdue bigint NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: campaign_sends; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.campaign_sends (
    campaign uuid NOT NULL,
    key text NOT NULL,
    occasion text NOT NULL,
    queued_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT campaign_sends_occasion_check CHECK ((occasion = ANY (ARRAY['start'::text, 'scheduled'::text, 'cut'::text, 'reminder'::text])))
);

--
-- Name: campaigns; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.campaigns (
    id uuid NOT NULL,
    name text NOT NULL,
    datasets text[] NOT NULL,
    rules jsonb NOT NULL,
    advisors jsonb NOT NULL,
    starts_on date NOT NULL,
    ends_on date NOT NULL,
    goal jsonb NOT NULL,
    schedule jsonb NOT NULL,
    state text DEFAULT 'draft'::text NOT NULL,
    created_by text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_by text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    approved_by text,
    approved_at timestamp with time zone,
    name_en text,
    CONSTRAINT campaigns_check CHECK ((ends_on >= starts_on)),
    CONSTRAINT campaigns_check1 CHECK (((state = 'draft'::text) OR (approved_at IS NOT NULL))),
    CONSTRAINT campaigns_state_check CHECK ((state = ANY (ARRAY['draft'::text, 'approved'::text])))
);

--
-- Name: cells; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.cells (
    dataset text NOT NULL,
    cut date NOT NULL,
    cell text NOT NULL,
    ok bigint NOT NULL,
    total bigint NOT NULL,
    passes boolean NOT NULL,
    missing bigint NOT NULL,
    margin bigint NOT NULL
);

--
-- Name: chain_starts; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.chain_starts (
    job uuid NOT NULL,
    chain_id text NOT NULL,
    started_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: configuration_checks; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.configuration_checks (
    platform_version text NOT NULL,
    main_commit text,
    problems jsonb DEFAULT '[]'::jsonb NOT NULL,
    checked_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: configuration_releases; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.configuration_releases (
    version text NOT NULL,
    sha256 text NOT NULL,
    repository text NOT NULL,
    source_tag text NOT NULL,
    source_commit text NOT NULL,
    operator text NOT NULL,
    state text NOT NULL,
    datasets text[] DEFAULT '{}'::text[] NOT NULL,
    conflicts jsonb DEFAULT '[]'::jsonb NOT NULL,
    reason text,
    upstream_commit text,
    main_commit text,
    dashboards jsonb,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    decided_at timestamp with time zone,
    decided_by text,
    extras jsonb,
    CONSTRAINT configuration_releases_state_check CHECK ((state = ANY (ARRAY['pending_approval'::text, 'applied'::text, 'refused'::text, 'superseded'::text, 'discarded'::text, 'restored'::text])))
);

--
-- Name: console_results; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.console_results (
    job uuid NOT NULL,
    result jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: cuts; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.cuts (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    dataset text NOT NULL,
    cut date NOT NULL,
    schedule_id uuid,
    requested_by uuid,
    state text DEFAULT 'extracting'::text NOT NULL,
    run integer DEFAULT 1 NOT NULL,
    extract_job uuid,
    evaluate_job uuid,
    bronze_snapshot text,
    due_at timestamp with time zone NOT NULL,
    fired_at timestamp with time zone DEFAULT now() NOT NULL,
    failed_step text,
    failed_class text,
    CONSTRAINT cuts_run_check CHECK ((run >= 1)),
    CONSTRAINT cuts_state_check CHECK ((state = ANY (ARRAY['extracting'::text, 'evaluating'::text, 'done'::text, 'failed'::text])))
);

--
-- Name: declared_sources; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.declared_sources (
    name text NOT NULL,
    driver text NOT NULL,
    fields jsonb DEFAULT '{}'::jsonb NOT NULL,
    version text NOT NULL,
    declared_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT declared_sources_name_check CHECK ((name ~ '^[a-z][a-z0-9_]{0,62}$'::text))
);

--
-- Name: distribution_checks; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.distribution_checks (
    dataset text NOT NULL,
    cut date NOT NULL,
    variable text NOT NULL,
    dimension text NOT NULL,
    grp text NOT NULL,
    percentiles double precision[],
    records bigint,
    low bigint,
    high bigint
);

--
-- Name: entity_icd; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.entity_icd (
    dataset text NOT NULL,
    cut date NOT NULL,
    entity text NOT NULL,
    icd double precision,
    band text,
    segment text,
    CONSTRAINT entity_icd_band_check CHECK ((band = ANY (ARRAY['high'::text, 'medium'::text, 'low'::text])))
);

--
-- Name: entity_keys; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.entity_keys (
    sealed text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    id boolean DEFAULT true NOT NULL,
    CONSTRAINT entity_keys_id_check CHECK (id)
);

--
-- Name: entity_lookups; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.entity_lookups (
    job uuid NOT NULL,
    result jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: event_cursors; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.event_cursors (
    topic text NOT NULL,
    version integer NOT NULL,
    seq bigint NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: field_quality; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.field_quality (
    dataset text NOT NULL,
    cut date NOT NULL,
    field text NOT NULL,
    empty bigint NOT NULL,
    distinct_values bigint NOT NULL,
    pattern text,
    pattern_count bigint NOT NULL,
    mean_icd double precision,
    recency bigint[],
    floating boolean,
    CONSTRAINT field_quality_distinct_values_check CHECK ((distinct_values >= 0)),
    CONSTRAINT field_quality_empty_check CHECK ((empty >= 0)),
    CONSTRAINT field_quality_pattern_count_check CHECK ((pattern_count >= 0))
);

--
-- Name: findings_keys; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.findings_keys (
    sealed text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    id boolean DEFAULT true NOT NULL,
    CONSTRAINT findings_keys_id_check CHECK (id)
);

--
-- Name: gold_run_seq; Type: SEQUENCE; Schema: quality; Owner: -
--

CREATE SEQUENCE quality.gold_run_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: group_metrics; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.group_metrics (
    dataset text NOT NULL,
    cut date NOT NULL,
    dimension text NOT NULL,
    grp text NOT NULL,
    records bigint NOT NULL,
    serious bigint NOT NULL,
    mean_icd double precision
);

--
-- Name: job_bundles; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.job_bundles (
    run text NOT NULL,
    kind text NOT NULL,
    dataset text,
    cut date,
    digest text NOT NULL,
    bundle text NOT NULL,
    asked_by text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    source text
);

--
-- Name: job_reports; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.job_reports (
    run text NOT NULL,
    state text NOT NULL,
    error_class text,
    report jsonb NOT NULL,
    reported_by text NOT NULL,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT job_reports_state_check CHECK ((state = ANY (ARRAY['done'::text, 'failed'::text])))
);

--
-- Name: job_stats; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.job_stats (
    dataset text NOT NULL,
    cut date NOT NULL,
    stage text NOT NULL,
    "position" integer NOT NULL,
    ms bigint NOT NULL
);

--
-- Name: jobs; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.jobs (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    kind text NOT NULL,
    dataset text,
    parameters jsonb DEFAULT '{}'::jsonb NOT NULL,
    engine text DEFAULT 'duckdb'::text NOT NULL,
    state text DEFAULT 'queued'::text NOT NULL,
    priority integer DEFAULT 0 NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    max_attempts integer DEFAULT 3 NOT NULL,
    not_before timestamp with time zone DEFAULT now() NOT NULL,
    worker text,
    lease_until timestamp with time zone,
    error text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    started_at timestamp with time zone,
    finished_at timestamp with time zone,
    uses_trino boolean,
    CONSTRAINT jobs_dataset_needed CHECK (((dataset IS NOT NULL) OR (kind = ANY (ARRAY['maintain'::text, 'tables'::text, 'lake_tables'::text, 'records'::text, 'query'::text, 'entity_key'::text, 'catalog'::text, 'install'::text])))),
    CONSTRAINT jobs_engine_check CHECK ((engine = ANY (ARRAY['duckdb'::text, 'trino'::text]))),
    CONSTRAINT jobs_kind_check CHECK ((kind = ANY (ARRAY['map'::text, 'extract'::text, 'evaluate'::text, 'test_rule'::text, 'maintain'::text, 'tables'::text, 'lake_tables'::text, 'records'::text, 'query'::text, 'entity_key'::text, 'catalog'::text, 'install'::text, 'slas'::text]))),
    CONSTRAINT jobs_state_check CHECK ((state = ANY (ARRAY['queued'::text, 'running'::text, 'done'::text, 'failed'::text])))
);

--
-- Name: lake_tables; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.lake_tables (
    job uuid NOT NULL,
    asked_at timestamp with time zone NOT NULL,
    listed_at timestamp with time zone DEFAULT now() NOT NULL,
    tables jsonb NOT NULL,
    truncated boolean DEFAULT false NOT NULL,
    id boolean DEFAULT true NOT NULL,
    CONSTRAINT lake_tables_id_check CHECK (id)
);

--
-- Name: lookup_documents; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.lookup_documents (
    job uuid NOT NULL,
    sealed text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: person_advisors; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.person_advisors (
    account text NOT NULL,
    advisor text,
    source text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT person_advisors_check CHECK (((source = 'admin'::text) OR (advisor IS NOT NULL))),
    CONSTRAINT person_advisors_source_check CHECK ((source = ANY (ARRAY['email'::text, 'admin'::text])))
);

--
-- Name: queue_findings; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.queue_findings (
    dataset text NOT NULL,
    cut date NOT NULL,
    dimension text NOT NULL,
    grp text NOT NULL,
    since date NOT NULL,
    open bigint NOT NULL,
    resolved bigint NOT NULL,
    priority double precision NOT NULL,
    CONSTRAINT queue_findings_check CHECK ((since <= cut)),
    CONSTRAINT queue_findings_open_check CHECK ((open >= 0)),
    CONSTRAINT queue_findings_priority_check CHECK ((priority >= (0)::double precision)),
    CONSTRAINT queue_findings_resolved_check CHECK ((resolved >= 0))
);

--
-- Name: remediation_slas; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.remediation_slas (
    dataset text NOT NULL,
    dimension text NOT NULL,
    grp text,
    days integer NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT remediation_slas_days_check CHECK ((days > 0))
);

--
-- Name: rule_results; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.rule_results (
    dataset text NOT NULL,
    cut date NOT NULL,
    rule text NOT NULL,
    applies bigint NOT NULL,
    failures bigint NOT NULL,
    field text,
    pattern text,
    dimension text,
    severity text,
    CONSTRAINT rule_results_applies_check CHECK ((applies >= 0)),
    CONSTRAINT rule_results_check CHECK (((failures >= 0) AND (failures <= applies)))
);

--
-- Name: rule_tests; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.rule_tests (
    job uuid NOT NULL,
    report jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: run_summary; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.run_summary (
    dataset text NOT NULL,
    cut date NOT NULL,
    job_id uuid NOT NULL,
    records bigint NOT NULL,
    duration_ms bigint NOT NULL,
    rules_commit text NOT NULL,
    reported_at timestamp with time zone DEFAULT now() NOT NULL,
    manifest text,
    igcd double precision,
    entities bigint,
    band_high bigint,
    band_medium bigint,
    band_low bigint,
    CONSTRAINT run_summary_duration_ms_check CHECK ((duration_ms >= 0)),
    CONSTRAINT run_summary_records_check CHECK ((records >= 0))
);

--
-- Name: schedule_fires; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.schedule_fires (
    schedule uuid NOT NULL,
    fire_at timestamp with time zone NOT NULL,
    steps jsonb NOT NULL,
    fired_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: schedules; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.schedules (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    cron text NOT NULL,
    timezone text DEFAULT 'America/Bogota'::text NOT NULL,
    fires text NOT NULL,
    dataset text,
    rerun text DEFAULT 'block'::text NOT NULL,
    kind text,
    parameters jsonb DEFAULT '{}'::jsonb NOT NULL,
    enabled boolean DEFAULT true NOT NULL,
    next_fire_at timestamp with time zone,
    last_fired_at timestamp with time zone,
    last_outcome text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    trigger jsonb,
    release_name text,
    CONSTRAINT schedules_check CHECK ((((fires = 'cut'::text) AND (dataset IS NOT NULL) AND (kind IS NULL)) OR ((fires = 'job'::text) AND (kind IS NOT NULL)))),
    CONSTRAINT schedules_fires_check CHECK ((fires = ANY (ARRAY['cut'::text, 'job'::text]))),
    CONSTRAINT schedules_kind_check CHECK ((kind = ANY (ARRAY['map'::text, 'maintain'::text]))),
    CONSTRAINT schedules_last_outcome_check CHECK ((last_outcome = ANY (ARRAY['queued'::text, 'blocked'::text, 'replaced'::text, 'skipped'::text]))),
    CONSTRAINT schedules_rerun_check CHECK ((rerun = ANY (ARRAY['block'::text, 'replace'::text])))
);

--
-- Name: source_records; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.source_records (
    job uuid NOT NULL,
    page jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: source_tables; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.source_tables (
    source text NOT NULL,
    job uuid NOT NULL,
    asked_at timestamp with time zone NOT NULL,
    listed_at timestamp with time zone DEFAULT now() NOT NULL,
    tables jsonb NOT NULL,
    truncated boolean DEFAULT false NOT NULL
);

--
-- Name: sources; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.sources (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    driver text NOT NULL,
    fields jsonb DEFAULT '{}'::jsonb NOT NULL,
    secrets text NOT NULL,
    secrets_set_at timestamp with time zone DEFAULT now() NOT NULL,
    previous_secrets text,
    previous_set_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT sources_name_check CHECK ((name ~ '^[a-z][a-z0-9_]{0,62}$'::text))
);

--
-- Name: supervisor_offices; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.supervisor_offices (
    account text NOT NULL,
    office text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

--
-- Name: trino_holds; Type: TABLE; Schema: quality; Owner: -
--

CREATE TABLE quality.trino_holds (
    machine text NOT NULL,
    held_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    id boolean DEFAULT true NOT NULL,
    CONSTRAINT trino_holds_id_check CHECK (id)
);

--
-- Name: advisors advisors_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.advisors
    ADD CONSTRAINT advisors_pkey PRIMARY KEY (code);

--
-- Name: bundle_refusals bundle_refusals_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.bundle_refusals
    ADD CONSTRAINT bundle_refusals_pkey PRIMARY KEY (run);

--
-- Name: campaign_deliveries campaign_deliveries_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_deliveries
    ADD CONSTRAINT campaign_deliveries_pkey PRIMARY KEY (campaign, key, advisor);

--
-- Name: campaign_invitations campaign_invitations_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_invitations
    ADD CONSTRAINT campaign_invitations_pkey PRIMARY KEY (campaign, advisor);

--
-- Name: campaign_progress campaign_progress_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_progress
    ADD CONSTRAINT campaign_progress_pkey PRIMARY KEY (campaign, dataset, advisor);

--
-- Name: campaign_sends campaign_sends_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_sends
    ADD CONSTRAINT campaign_sends_pkey PRIMARY KEY (campaign, key);

--
-- Name: campaigns campaigns_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaigns
    ADD CONSTRAINT campaigns_pkey PRIMARY KEY (id);

--
-- Name: cells cells_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.cells
    ADD CONSTRAINT cells_pkey PRIMARY KEY (dataset, cut, cell);

--
-- Name: chain_starts chain_starts_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.chain_starts
    ADD CONSTRAINT chain_starts_pkey PRIMARY KEY (job);

--
-- Name: configuration_checks configuration_checks_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.configuration_checks
    ADD CONSTRAINT configuration_checks_pkey PRIMARY KEY (platform_version);

--
-- Name: configuration_releases configuration_releases_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.configuration_releases
    ADD CONSTRAINT configuration_releases_pkey PRIMARY KEY (version);

--
-- Name: console_results console_results_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.console_results
    ADD CONSTRAINT console_results_pkey PRIMARY KEY (job);

--
-- Name: cuts cuts_dataset_cut_key; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.cuts
    ADD CONSTRAINT cuts_dataset_cut_key UNIQUE (dataset, cut);

--
-- Name: cuts cuts_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.cuts
    ADD CONSTRAINT cuts_pkey PRIMARY KEY (id);

--
-- Name: declared_sources declared_sources_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.declared_sources
    ADD CONSTRAINT declared_sources_pkey PRIMARY KEY (name);

--
-- Name: distribution_checks distribution_checks_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.distribution_checks
    ADD CONSTRAINT distribution_checks_pkey PRIMARY KEY (dataset, cut, variable, dimension, grp);

--
-- Name: entity_icd entity_icd_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.entity_icd
    ADD CONSTRAINT entity_icd_pkey PRIMARY KEY (dataset, cut, entity);

--
-- Name: entity_keys entity_keys_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.entity_keys
    ADD CONSTRAINT entity_keys_pkey PRIMARY KEY (id);

--
-- Name: entity_lookups entity_lookups_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.entity_lookups
    ADD CONSTRAINT entity_lookups_pkey PRIMARY KEY (job);

--
-- Name: event_cursors event_cursors_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.event_cursors
    ADD CONSTRAINT event_cursors_pkey PRIMARY KEY (topic, version);

--
-- Name: field_quality field_quality_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.field_quality
    ADD CONSTRAINT field_quality_pkey PRIMARY KEY (dataset, cut, field);

--
-- Name: findings_keys findings_keys_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.findings_keys
    ADD CONSTRAINT findings_keys_pkey PRIMARY KEY (id);

--
-- Name: group_metrics group_metrics_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.group_metrics
    ADD CONSTRAINT group_metrics_pkey PRIMARY KEY (dataset, cut, dimension, grp);

--
-- Name: job_bundles job_bundles_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.job_bundles
    ADD CONSTRAINT job_bundles_pkey PRIMARY KEY (run);

--
-- Name: job_reports job_reports_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.job_reports
    ADD CONSTRAINT job_reports_pkey PRIMARY KEY (run);

--
-- Name: job_stats job_stats_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.job_stats
    ADD CONSTRAINT job_stats_pkey PRIMARY KEY (dataset, cut, stage);

--
-- Name: jobs jobs_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.jobs
    ADD CONSTRAINT jobs_pkey PRIMARY KEY (id);

--
-- Name: lake_tables lake_tables_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.lake_tables
    ADD CONSTRAINT lake_tables_pkey PRIMARY KEY (id);

--
-- Name: lookup_documents lookup_documents_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.lookup_documents
    ADD CONSTRAINT lookup_documents_pkey PRIMARY KEY (job);

--
-- Name: person_advisors person_advisors_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.person_advisors
    ADD CONSTRAINT person_advisors_pkey PRIMARY KEY (account);

--
-- Name: queue_findings queue_findings_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.queue_findings
    ADD CONSTRAINT queue_findings_pkey PRIMARY KEY (dataset, cut, dimension, grp, since);

--
-- Name: remediation_slas remediation_slas_dataset_dimension_grp_key; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.remediation_slas
    ADD CONSTRAINT remediation_slas_dataset_dimension_grp_key UNIQUE NULLS NOT DISTINCT (dataset, dimension, grp);

--
-- Name: rule_results rule_results_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.rule_results
    ADD CONSTRAINT rule_results_pkey PRIMARY KEY (dataset, cut, rule);

--
-- Name: rule_tests rule_tests_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.rule_tests
    ADD CONSTRAINT rule_tests_pkey PRIMARY KEY (job);

--
-- Name: run_summary run_summary_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.run_summary
    ADD CONSTRAINT run_summary_pkey PRIMARY KEY (dataset, cut);

--
-- Name: schedule_fires schedule_fires_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.schedule_fires
    ADD CONSTRAINT schedule_fires_pkey PRIMARY KEY (schedule, fire_at);

--
-- Name: schedules schedules_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.schedules
    ADD CONSTRAINT schedules_pkey PRIMARY KEY (id);

--
-- Name: source_records source_records_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.source_records
    ADD CONSTRAINT source_records_pkey PRIMARY KEY (job);

--
-- Name: source_tables source_tables_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.source_tables
    ADD CONSTRAINT source_tables_pkey PRIMARY KEY (source);

--
-- Name: sources sources_name_key; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.sources
    ADD CONSTRAINT sources_name_key UNIQUE (name);

--
-- Name: sources sources_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.sources
    ADD CONSTRAINT sources_pkey PRIMARY KEY (id);

--
-- Name: supervisor_offices supervisor_offices_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.supervisor_offices
    ADD CONSTRAINT supervisor_offices_pkey PRIMARY KEY (account, office);

--
-- Name: trino_holds trino_holds_pkey; Type: CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.trino_holds
    ADD CONSTRAINT trino_holds_pkey PRIMARY KEY (id);

--
-- Name: advisors_email; Type: INDEX; Schema: quality; Owner: -
--

CREATE INDEX advisors_email ON quality.advisors USING btree (email);

--
-- Name: campaign_deliveries_due; Type: INDEX; Schema: quality; Owner: -
--

CREATE INDEX campaign_deliveries_due ON quality.campaign_deliveries USING btree (next_try) WHERE (state = 'queued'::text);

--
-- Name: campaigns_name; Type: INDEX; Schema: quality; Owner: -
--

CREATE UNIQUE INDEX campaigns_name ON quality.campaigns USING btree (lower(name));

--
-- Name: jobs_ready; Type: INDEX; Schema: quality; Owner: -
--

CREATE INDEX jobs_ready ON quality.jobs USING btree (state, not_before, priority DESC);

--
-- Name: schedules_due; Type: INDEX; Schema: quality; Owner: -
--

CREATE INDEX schedules_due ON quality.schedules USING btree (next_fire_at) WHERE enabled;

--
-- Name: schedules_release_name; Type: INDEX; Schema: quality; Owner: -
--

CREATE UNIQUE INDEX schedules_release_name ON quality.schedules USING btree (release_name) WHERE (release_name IS NOT NULL);

--
-- Name: cuts cuts_failed_step; Type: TRIGGER; Schema: quality; Owner: -
--

CREATE TRIGGER cuts_failed_step BEFORE UPDATE OF state ON quality.cuts FOR EACH ROW WHEN (((new.state = 'failed'::text) AND (old.state IS DISTINCT FROM 'failed'::text))) EXECUTE FUNCTION quality.cut_failed_step();

--
-- Name: campaign_deliveries campaign_deliveries_campaign_key_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_deliveries
    ADD CONSTRAINT campaign_deliveries_campaign_key_fkey FOREIGN KEY (campaign, key) REFERENCES quality.campaign_sends(campaign, key) ON DELETE CASCADE;

--
-- Name: campaign_invitations campaign_invitations_campaign_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_invitations
    ADD CONSTRAINT campaign_invitations_campaign_fkey FOREIGN KEY (campaign) REFERENCES quality.campaigns(id) ON DELETE CASCADE;

--
-- Name: campaign_progress campaign_progress_campaign_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_progress
    ADD CONSTRAINT campaign_progress_campaign_fkey FOREIGN KEY (campaign) REFERENCES quality.campaigns(id) ON DELETE CASCADE;

--
-- Name: campaign_sends campaign_sends_campaign_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.campaign_sends
    ADD CONSTRAINT campaign_sends_campaign_fkey FOREIGN KEY (campaign) REFERENCES quality.campaigns(id) ON DELETE CASCADE;

--
-- Name: cells cells_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.cells
    ADD CONSTRAINT cells_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: console_results console_results_job_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.console_results
    ADD CONSTRAINT console_results_job_fkey FOREIGN KEY (job) REFERENCES quality.jobs(id) ON DELETE CASCADE;

--
-- Name: cuts cuts_schedule_id_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.cuts
    ADD CONSTRAINT cuts_schedule_id_fkey FOREIGN KEY (schedule_id) REFERENCES quality.schedules(id);

--
-- Name: distribution_checks distribution_checks_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.distribution_checks
    ADD CONSTRAINT distribution_checks_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: entity_icd entity_icd_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.entity_icd
    ADD CONSTRAINT entity_icd_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: entity_lookups entity_lookups_job_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.entity_lookups
    ADD CONSTRAINT entity_lookups_job_fkey FOREIGN KEY (job) REFERENCES quality.jobs(id) ON DELETE CASCADE;

--
-- Name: field_quality field_quality_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.field_quality
    ADD CONSTRAINT field_quality_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: group_metrics group_metrics_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.group_metrics
    ADD CONSTRAINT group_metrics_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: job_stats job_stats_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.job_stats
    ADD CONSTRAINT job_stats_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: lookup_documents lookup_documents_job_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.lookup_documents
    ADD CONSTRAINT lookup_documents_job_fkey FOREIGN KEY (job) REFERENCES quality.jobs(id) ON DELETE CASCADE;

--
-- Name: queue_findings queue_findings_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.queue_findings
    ADD CONSTRAINT queue_findings_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: rule_results rule_results_dataset_cut_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.rule_results
    ADD CONSTRAINT rule_results_dataset_cut_fkey FOREIGN KEY (dataset, cut) REFERENCES quality.run_summary(dataset, cut) ON DELETE CASCADE;

--
-- Name: rule_tests rule_tests_job_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.rule_tests
    ADD CONSTRAINT rule_tests_job_fkey FOREIGN KEY (job) REFERENCES quality.jobs(id) ON DELETE CASCADE;

--
-- Name: source_records source_records_job_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.source_records
    ADD CONSTRAINT source_records_job_fkey FOREIGN KEY (job) REFERENCES quality.jobs(id) ON DELETE CASCADE;

--
-- Name: source_tables source_tables_source_fkey; Type: FK CONSTRAINT; Schema: quality; Owner: -
--

ALTER TABLE ONLY quality.source_tables
    ADD CONSTRAINT source_tables_source_fkey FOREIGN KEY (source) REFERENCES quality.sources(name) ON DELETE CASCADE;

--
-- Name: jobs; Type: ROW SECURITY; Schema: quality; Owner: -
--

ALTER TABLE quality.jobs ENABLE ROW LEVEL SECURITY;

--
-- Name: FUNCTION queue_machine_state(p_name text); Type: ACL; Schema: quality; Owner: -
--

REVOKE ALL ON FUNCTION quality.queue_machine_state(p_name text) FROM PUBLIC;

-- What the module keeps of the core (decision 0107): one row each.
CREATE TABLE quality.platform (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    timezone text,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

-- The platform's time zone as the core last said it (decision 0079): NULL
-- until it did, which the schedules read as UTC.
CREATE FUNCTION quality.platform_timezone() RETURNS text
    LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
    SELECT nullif(btrim(timezone), '') FROM quality.platform
$$;

-- The module's maintenance window, during an update (the agent's drain):
-- no job is claimed until it ends.
CREATE TABLE quality.maintenance (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    until timestamp with time zone NOT NULL
);

CREATE FUNCTION quality.in_maintenance() RETURNS boolean
    LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
    SELECT EXISTS (SELECT 1 FROM quality.maintenance WHERE until > now())
$$;

-- The installation's worker machines and their state, as the core lists
-- them (`/v1/machines`): the queue lets an approved one work.
CREATE TABLE quality.worker_machines (
    name text PRIMARY KEY,
    state text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

-- The core's events the module consumes (quality-sdk decision 0017), as
-- read from `/v1/events`, in the core's order (`seq`); the cursors in
-- `quality.event_cursors` say how far each topic was applied.
CREATE TABLE quality.received_events (
    seq bigint PRIMARY KEY,
    id uuid NOT NULL UNIQUE,
    topic text NOT NULL,
    version integer NOT NULL CHECK (version > 0),
    publisher text NOT NULL,
    occurred_at timestamp with time zone NOT NULL,
    stored_at timestamp with time zone DEFAULT now() NOT NULL,
    data jsonb NOT NULL
);

CREATE INDEX received_events_by_topic ON quality.received_events (topic, version, seq);

-- The worker queue's role (`qd_queue`), where the installation made it:
-- its grants and the policies that hold it to the jobs it may take.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'qd_queue') THEN
        RETURN;
    END IF;
    REVOKE EXECUTE ON FUNCTION quality.in_maintenance() FROM PUBLIC;
    GRANT EXECUTE ON FUNCTION quality.in_maintenance() TO qd_queue;
    EXECUTE $q$CREATE POLICY queue ON quality.jobs TO qd_queue USING (true) WITH CHECK (true);$q$;
    EXECUTE $q$CREATE POLICY queue_machine ON quality.jobs AS RESTRICTIVE TO qd_queue USING (quality.queue_allows(( SELECT quality.queue_session_state() AS queue_session_state), 'running'::text)) WITH CHECK (quality.queue_allows(( SELECT quality.queue_session_state() AS queue_session_state), 'running'::text));$q$;
    EXECUTE $q$GRANT USAGE ON SCHEMA quality TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.claim_job(p_worker text, p_kinds text[], p_lease interval, p_backoff interval) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.finish_job(p_id uuid, p_worker text, p_error text, p_backoff interval) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.may_use_trino(p_kind text) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.on_trino(p_kind text, p_uses boolean) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.queue_allows(p_session text, p_job text) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.queue_check(p_take boolean) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.queue_machine_state(p_name text) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.queue_session_machine() TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.queue_session_state() TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.release_expired(p_backoff interval) TO qd_queue;$q$;
    EXECUTE $q$GRANT ALL ON FUNCTION quality.renew_job(p_id uuid, p_worker text, p_lease interval) TO qd_queue;$q$;
    EXECUTE $q$GRANT SELECT ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(state) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(attempts) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(not_before) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(worker) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(lease_until) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(error) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(started_at) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT UPDATE(finished_at) ON TABLE quality.jobs TO qd_queue;$q$;
    EXECUTE $q$GRANT SELECT ON TABLE quality.trino_holds TO qd_queue;$q$;
END
$$;
