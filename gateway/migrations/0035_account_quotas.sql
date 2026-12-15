ALTER TABLE users
    ADD COLUMN daily_tokens bigint CHECK (daily_tokens BETWEEN 0 AND 9007199254740991),
    ADD COLUMN monthly_tokens bigint CHECK (monthly_tokens BETWEEN 0 AND 9007199254740991),
    ADD COLUMN max_active integer CHECK (max_active BETWEEN 0 AND 10000);

CREATE INDEX turns_active_creator ON turns(created_by) WHERE status IN ('queued', 'running');
