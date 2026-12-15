//! One sliding window per user, shared by gateways using the same database.
use crate::{error::ApiError, state::AppState};
use uuid::Uuid;

pub async fn allow(state: &AppState, user: Uuid) -> Result<bool, ApiError> {
    let mut tx = state.pool.begin().await?;
    // Serialize admissions and policy changes for this account, even on the first hit.
    let limit: Option<i32> = sqlx::query_scalar(
        "SELECT turns_per_minute FROM users WHERE id = $1 AND NOT disabled FOR UPDATE",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::Forbidden)?;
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
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(result.rows_affected() == 1)
}
