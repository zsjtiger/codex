WITH bounds AS (
    SELECT date_trunc('day', now(), 'UTC') - ($1::int - 1) * interval '24 hours' AS start_at
), calendar AS (
    SELECT (start_at AT TIME ZONE 'UTC')::date + n AS day
    FROM bounds, generate_series(0,$1::int - 1) AS n
), registrations AS (
    SELECT (created_at AT TIME ZONE 'UTC')::date AS day, count(*) AS signups
    FROM users, bounds WHERE created_at BETWEEN start_at AND now() GROUP BY 1
), events AS (
    SELECT (recorded_at AT TIME ZONE 'UTC')::date AS day, user_id,
           input_tokens, output_tokens, managed_model, estimated_usd
    FROM usage_records, bounds WHERE recorded_at BETWEEN start_at AND now()
), daily AS (
    SELECT day, sum(input_tokens) AS input, sum(output_tokens) AS output,
           sum(estimated_usd) AS cost FROM events GROUP BY day
), trend AS (
    SELECT day, coalesce(signups,0) AS signups, coalesce(input,0) AS input,
           coalesce(output,0) AS output, coalesce(cost,0) AS cost
    FROM calendar LEFT JOIN registrations USING(day) LEFT JOIN daily USING(day)
), models AS (
    SELECT managed_model AS model, sum(input_tokens) AS input, sum(output_tokens) AS output,
           sum(estimated_usd) AS cost FROM events GROUP BY managed_model
)
SELECT jsonb_build_object(
    'active', (SELECT count(DISTINCT user_id) FROM events),
    'trend', (SELECT jsonb_agg(t ORDER BY day) FROM trend t),
    'models', coalesce((SELECT jsonb_agg(m ORDER BY cost DESC NULLS LAST,model) FROM models m),'[]')
)
