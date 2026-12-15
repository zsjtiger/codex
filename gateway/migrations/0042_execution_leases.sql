ALTER TABLE turns
    ADD COLUMN gateway_id uuid,
    ADD COLUMN lease_until timestamptz,
    ADD CONSTRAINT turn_lease_pair CHECK ((gateway_id IS NULL) = (lease_until IS NULL));

CREATE INDEX active_turn_leases ON turns(lease_until)
    WHERE status IN ('queued','running') AND dispatch_started_at IS NOT NULL;

CREATE TABLE worker_sessions (
    environment_id uuid NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
    name text NOT NULL,
    gateway_id uuid NOT NULL,
    session_id uuid NOT NULL,
    lease_until timestamptz NOT NULL,
    PRIMARY KEY (environment_id, name)
);

CREATE INDEX active_worker_jobs ON turns(gateway_id, executor_name)
    WHERE executor_name IS NOT NULL AND status IN ('queued','running');
