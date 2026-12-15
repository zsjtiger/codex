ALTER TABLE users
    ADD COLUMN platform_admin boolean NOT NULL DEFAULT false,
    ADD COLUMN disabled boolean NOT NULL DEFAULT false,
    ADD COLUMN turns_per_minute integer CHECK (turns_per_minute BETWEEN 0 AND 10000);
ALTER TABLE sessions ADD COLUMN password_verified boolean NOT NULL DEFAULT false;

CREATE TABLE user_turn_windows (
    user_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    hits timestamptz[] NOT NULL
);
CREATE TABLE platform_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id uuid NOT NULL REFERENCES users(id),
    target_id uuid NOT NULL REFERENCES users(id),
    action text NOT NULL,
    details jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX usage_records_user_time_idx ON usage_records(user_id, recorded_at);
