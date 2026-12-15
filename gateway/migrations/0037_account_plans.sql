CREATE TABLE account_plans (
    id text PRIMARY KEY,
    turns_per_minute integer NOT NULL CHECK (turns_per_minute BETWEEN 0 AND 10000),
    daily_tokens bigint CHECK (daily_tokens BETWEEN 0 AND 9007199254740991),
    monthly_tokens bigint CHECK (monthly_tokens BETWEEN 0 AND 9007199254740991),
    max_active integer CHECK (max_active BETWEEN 0 AND 10000)
);

INSERT INTO account_plans VALUES
    ('free', 10, 100000, 1000000, 1),
    ('pro', 60, 2000000, 30000000, 5),
    ('enterprise', 300, NULL, NULL, 20);

-- Keep existing accounts and new registrations on their original defaults.
ALTER TABLE users ADD COLUMN plan_id text REFERENCES account_plans(id);
CREATE INDEX users_plan_id_idx ON users(plan_id);
CREATE INDEX users_created_at_idx ON users(created_at);
