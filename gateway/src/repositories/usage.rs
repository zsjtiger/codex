use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;
#[derive(Serialize, FromRow)]
pub struct UsageTotals {
    pub input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Serialize, FromRow)]
pub struct UsageDay {
    pub day: DateTime<Utc>,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Serialize)]
pub struct UsageReport {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub totals: UsageTotals,
    pub daily: Vec<UsageDay>,
}

/// Whose usage a report covers. The column name below comes from this enum, never from input.
pub enum Scope {
    Workspace(Uuid),
    User(Uuid),
}

pub async fn query_report(
    pool: &PgPool,
    scope: Scope,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<UsageReport, sqlx::Error> {
    let (column, id) = match scope {
        Scope::Workspace(id) => ("workspace_id", id),
        Scope::User(id) => ("user_id", id),
    };
    let totals_sql = format!(
        "SELECT COALESCE(SUM(input_tokens), 0)::bigint AS input_tokens,
                COALESCE(SUM(output_tokens), 0)::bigint AS output_tokens
         FROM usage_records
         WHERE {column} = $1 AND recorded_at >= $2 AND recorded_at < $3"
    );
    let totals = sqlx::query_as::<_, UsageTotals>(&totals_sql)
        .bind(id)
        .bind(from)
        .bind(to)
        .fetch_one(pool)
        .await?;

    let daily_sql = format!(
        "SELECT date_trunc('day', recorded_at) AS day,
                SUM(input_tokens)::bigint AS input_tokens,
                SUM(output_tokens)::bigint AS output_tokens
         FROM usage_records
         WHERE {column} = $1 AND recorded_at >= $2 AND recorded_at < $3
         GROUP BY 1
         ORDER BY 1"
    );
    let daily = sqlx::query_as::<_, UsageDay>(&daily_sql)
        .bind(id)
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;

    Ok(UsageReport {
        from,
        to,
        totals,
        daily,
    })
}

/// Records token usage for a finished turn. Called by the runtime, not over HTTP.
pub async fn record_usage(
    pool: impl sqlx::PgExecutor<'_>,
    workspace_id: Uuid,
    user_id: Option<Uuid>,
    thread_id: Option<Uuid>,
    turn_id: Option<Uuid>,
    input_tokens: i64,
    output_tokens: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO usage_records (workspace_id, user_id, thread_id, turn_id, input_tokens, output_tokens, managed_model, estimated_usd)
         SELECT $1, $2, $3, $4, $5, $6, t.managed_model,
                ($5::bigint * t.managed_input_price + $6::bigint * t.managed_output_price) / 1000000
         FROM (SELECT 1) anchor LEFT JOIN turns t ON t.id=$4",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(thread_id)
    .bind(turn_id)
    .bind(input_tokens)
    .bind(output_tokens)
    .execute(pool)
    .await?;
    Ok(())
}
