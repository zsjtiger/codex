CREATE TABLE gateway_nodes (
    id uuid PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    last_seen timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX gateway_nodes_last_seen ON gateway_nodes(last_seen);

ALTER TABLE worker_sessions
    ADD COLUMN metrics jsonb,
    ADD COLUMN sampled_at timestamptz;
