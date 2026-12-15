ALTER TABLE users
    ADD COLUMN max_sandboxes integer CHECK (max_sandboxes BETWEEN 0 AND 10000),
    ADD COLUMN daily_sandbox_seconds integer CHECK (daily_sandbox_seconds >= 0),
    ADD COLUMN storage_mib integer CHECK (storage_mib >= 0);
ALTER TABLE account_plans
    ADD COLUMN max_sandboxes integer CHECK (max_sandboxes BETWEEN 0 AND 10000),
    ADD COLUMN daily_sandbox_seconds integer CHECK (daily_sandbox_seconds >= 0),
    ADD COLUMN storage_mib integer CHECK (storage_mib >= 0);

CREATE INDEX attachments_uploaded_user ON attachments(uploaded_by) INCLUDE(size_bytes) WHERE uploaded;

-- Keep consumption even after a chat is deleted. No prompts or file names.
CREATE TABLE sandbox_intervals (
    turn_id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    started timestamptz NOT NULL,
    finished timestamptz
);
CREATE INDEX sandbox_intervals_account ON sandbox_intervals(user_id,finished) INCLUDE(started);

INSERT INTO sandbox_intervals
SELECT id,created_by,dispatch_started_at,
       CASE WHEN status NOT IN ('queued','running') THEN coalesce(completed_at,now()) END
FROM turns WHERE executor_name IS NOT NULL AND created_by IS NOT NULL AND dispatch_started_at IS NOT NULL;

CREATE FUNCTION record_sandbox_interval() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        UPDATE sandbox_intervals SET finished=clock_timestamp() WHERE turn_id=OLD.id AND finished IS NULL;
    ELSIF NEW.executor_name IS NOT NULL AND NEW.created_by IS NOT NULL AND NEW.dispatch_started_at IS NOT NULL THEN
        INSERT INTO sandbox_intervals VALUES (NEW.id,NEW.created_by,NEW.dispatch_started_at,
            CASE WHEN NEW.status NOT IN ('queued','running') THEN coalesce(NEW.completed_at,clock_timestamp()) END)
        ON CONFLICT(turn_id) DO UPDATE SET finished=excluded.finished
            WHERE sandbox_intervals.finished IS NULL AND excluded.finished IS NOT NULL;
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER sandbox_meter AFTER INSERT OR UPDATE OF executor_name,status,dispatch_started_at OR DELETE
    ON turns FOR EACH ROW EXECUTE FUNCTION record_sandbox_interval();

CREATE FUNCTION sandbox_usage(account uuid)
RETURNS TABLE(active bigint, seconds numeric) LANGUAGE sql STABLE AS $$
    SELECT count(*) FILTER (WHERE finished IS NULL),
           coalesce(sum(greatest(0,extract(epoch FROM (coalesce(finished,statement_timestamp()) -
               greatest(started,date_trunc('day',statement_timestamp(),'UTC')))))),0)
    FROM sandbox_intervals WHERE user_id=account
      AND (finished IS NULL OR finished >= date_trunc('day',statement_timestamp(),'UTC'))
$$;

CREATE FUNCTION sandbox_available(account uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT u.disabled AND m.active < coalesce(u.max_sandboxes,p.max_sandboxes,2147483647)
        AND m.seconds < coalesce(u.daily_sandbox_seconds,p.daily_sandbox_seconds,2147483647)
    FROM users u LEFT JOIN account_plans p ON u.plan_id=p.id
    CROSS JOIN sandbox_usage(account) m WHERE u.id=account
$$;
