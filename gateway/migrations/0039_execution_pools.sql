ALTER TABLE environments DROP CONSTRAINT environments_endpoint_check;
ALTER TABLE environments ADD CONSTRAINT environments_endpoint_check
    CHECK (endpoint ~ '^wss?://' OR endpoint='worker://pool');
ALTER TABLE environments ADD COLUMN executor_hash text UNIQUE;
ALTER TABLE threads ADD COLUMN executor_name text;
ALTER TABLE turns ADD COLUMN executor_name text;
CREATE INDEX pending_worker_turns ON turns(created_at,id) WHERE status='queued' AND dispatch_started_at IS NULL;
CREATE INDEX threads_by_environment ON threads(environment_id);
