//! One sliding window per user, shared by gateways using the same database.
use crate::{error::ApiError, state::AppState};
use uuid::Uuid;

use sqlx::{Postgres, Transaction};

/// Hold the account lock until the new turn is visible to other gateways.
pub async fn begin(
    state: &AppState,
    user: Uuid,
) -> Result<Transaction<'static, Postgres>, ApiError> {
    let mut tx = state.pool.begin().await?;
    if !admit(state, &mut tx, user).await? {
        return Err(ApiError::TooManyRequests);
    }
    Ok(tx)
}

pub async fn admit(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
) -> Result<bool, sqlx::Error> {
    let policy: Option<(Option<i32>, Option<i32>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT coalesce(u.turns_per_minute,p.turns_per_minute), coalesce(u.max_active,p.max_active),
                coalesce(u.daily_tokens,p.daily_tokens), coalesce(u.monthly_tokens,p.monthly_tokens)
         FROM users u LEFT JOIN account_plans p ON p.id=u.plan_id
         WHERE u.id=$1 AND NOT u.disabled FOR UPDATE OF u",
    )
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((limit, active, daily, monthly)) = policy else {
        return Ok(false);
    };
    // Use a fresh READ COMMITTED snapshot after waiting for the account lock.
    if let Some(max) = active {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM turns WHERE created_by=$1 AND status IN ('queued','running')",
        )
        .bind(user)
        .fetch_one(&mut **tx)
        .await?;
        if count >= i64::from(max) {
            return Ok(false);
        }
    }
    if daily.is_some() || monthly.is_some() {
        let exhausted: bool = sqlx::query_scalar(
            "SELECT coalesce(sum(input_tokens + output_tokens) FILTER
             (WHERE recorded_at >= date_trunc('day', statement_timestamp(), 'UTC')),0) >= $2::bigint
             OR coalesce(sum(input_tokens + output_tokens),0) >= $3::bigint
             FROM usage_records WHERE user_id=$1 AND recorded_at >= date_trunc('month', statement_timestamp(), 'UTC')"
        ).bind(user).bind(daily.unwrap_or(i64::MAX)).bind(monthly.unwrap_or(i64::MAX)).fetch_one(&mut **tx).await?;
        if exhausted {
            return Ok(false);
        }
    }
    let limit = limit.map_or(state.turns_per_minute, |n| n as usize);
    let result = sqlx::query(
        "WITH recent AS (
            SELECT ARRAY(SELECT hit FROM user_turn_windows, unnest(hits) AS hit
                         WHERE user_id = $1 AND hit > statement_timestamp() - interval '60 seconds') AS active
         )
         INSERT INTO user_turn_windows(user_id, hits)
         SELECT $1, array_append(active, statement_timestamp()) FROM recent
         WHERE cardinality(active) < $2::bigint
         ON CONFLICT (user_id) DO UPDATE SET hits = excluded.hits",
    )
    .bind(user)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .execute(&mut **tx)
    .await?;

    Ok(result.rows_affected() == 1)
}
