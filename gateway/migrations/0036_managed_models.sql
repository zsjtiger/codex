CREATE TABLE managed_models (
    model text PRIMARY KEY,
    enabled boolean NOT NULL,
    admins_only boolean NOT NULL,
    input_price double precision NOT NULL CHECK (input_price >= 0),
    output_price double precision NOT NULL CHECK (output_price >= 0)
);
CREATE TABLE model_keys (
    id uuid PRIMARY KEY,
    model text NOT NULL REFERENCES managed_models,
    provider text NOT NULL,
    label text NOT NULL,
    encrypted bytea NOT NULL,
    nonce bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(model,label)
);
ALTER TABLE usage_records ADD COLUMN managed_model text, ADD COLUMN estimated_usd double precision;
CREATE INDEX usage_by_model ON usage_records(managed_model, recorded_at) WHERE managed_model IS NOT NULL;
ALTER TABLE turns ADD COLUMN managed_model text, ADD COLUMN managed_input_price double precision, ADD COLUMN managed_output_price double precision;
