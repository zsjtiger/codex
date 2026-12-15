ALTER TABLE environments
    ADD COLUMN dispatch_paused boolean NOT NULL DEFAULT false,
    ADD COLUMN turn_read_only boolean NOT NULL DEFAULT false;
ALTER TABLE turns ADD COLUMN dispatch_started_at timestamptz;
CREATE INDEX turns_recent ON turns(created_at DESC, id DESC);
CREATE INDEX turns_by_status ON turns(status, created_at DESC, id DESC);
CREATE TABLE worker_monitors (
    environment_id uuid PRIMARY KEY REFERENCES environments(id) ON DELETE CASCADE,
    token_hash text NOT NULL UNIQUE,
    last_seen timestamptz,
    cores integer,
    load_one double precision,
    memory_total_mb bigint,
    memory_available_mb bigint,
    disk_free_mb bigint,
    service_reachable boolean
);
