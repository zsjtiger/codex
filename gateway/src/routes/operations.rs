use super::admin::Admin;
use crate::{AppState, error::ApiError};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/dashboard", get(dashboard))
        .route("/admin/plans", get(plans))
        .route("/admin/plans/{id}", patch(update))
        .route("/admin/users/{id}/plan", patch(assign))
}

#[derive(Deserialize)]
struct Period {
    days: i32,
}

async fn dashboard(
    State(state): State<AppState>,
    _: Admin,
    Query(period): Query<Period>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(period.days, 7 | 30 | 90) {
        return Err(ApiError::BadRequest("Expected 7, 30 or 90 days".into()));
    }
    let report: Value = sqlx::query_scalar(include_str!("dashboard.sql"))
        .bind(period.days)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(report))
}

async fn plans(State(state): State<AppState>, _: Admin) -> Result<Json<Vec<Value>>, ApiError> {
    let rows=sqlx::query_scalar(
 "SELECT to_jsonb(p) || jsonb_build_object('members',(SELECT count(*) FROM users WHERE plan_id=p.id))
  FROM account_plans p ORDER BY CASE id WHEN 'free' THEN 1 WHEN 'pro' THEN 2 ELSE 3 END")
 .fetch_all(&state.pool).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    turns_per_minute: i32,
    #[serde(deserialize_with = "Option::deserialize")]
    daily_tokens: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    monthly_tokens: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    max_active: Option<i32>,
    #[serde(default, deserialize_with = "super::admin::optional_limit")]
    max_sandboxes: Option<Option<i32>>,
    #[serde(default, deserialize_with = "super::admin::optional_limit")]
    daily_sandbox_seconds: Option<Option<i32>>,
    #[serde(default, deserialize_with = "super::admin::optional_limit")]
    storage_mib: Option<Option<i32>>,
}
async fn update(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Path(id): Path<String>,
    Json(l): Json<Limits>,
) -> Result<StatusCode, ApiError> {
    if !(0..=10000).contains(&l.turns_per_minute)
        || l.max_active.is_some_and(|v| !(0..=10000).contains(&v))
        || [l.daily_tokens, l.monthly_tokens]
            .into_iter()
            .flatten()
            .any(|n| !(0..=9007199254740991).contains(&n))
    {
        return Err(ApiError::BadRequest("Plan quota out of range".into()));
    }
    let mut tx = state.pool.begin().await?;
    let before: Value =
        sqlx::query_scalar("SELECT to_jsonb(p) FROM account_plans p WHERE id=$1 FOR UPDATE")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    let [slots, seconds, storage] = super::admin::resource_limits(
        &before,
        [l.max_sandboxes, l.daily_sandbox_seconds, l.storage_mib],
    )?;
    let after:Value=sqlx::query_scalar(
 "UPDATE account_plans p SET turns_per_minute=$2,daily_tokens=$3,monthly_tokens=$4,max_active=$5,max_sandboxes=$6,daily_sandbox_seconds=$7,storage_mib=$8
  WHERE id=$1 RETURNING to_jsonb(p)")
 .bind(&id).bind(l.turns_per_minute).bind(l.daily_tokens).bind(l.monthly_tokens).bind(l.max_active).bind(slots).bind(seconds).bind(storage)
 .fetch_one(&mut *tx).await?;
    sqlx::query("INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$1,'edit_plan',$2)")
 .bind(actor).bind(json!({"previous":before,"current":after})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    #[serde(deserialize_with = "Option::deserialize")]
    plan_id: Option<String>,
}
async fn assign(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Path(target): Path<Uuid>,
    Json(input): Json<Assignment>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.pool.begin().await?;
    let (admin, old): (bool, Option<String>) =
        sqlx::query_as("SELECT platform_admin,plan_id FROM users WHERE id=$1 FOR UPDATE")
            .bind(target)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if admin || actor == target {
        return Err(ApiError::Forbidden);
    }
    let changed = sqlx::query(
        "UPDATE users SET plan_id=$2, updated_at=now() WHERE id=$1
  AND ($2::text IS NULL OR EXISTS(SELECT FROM account_plans WHERE id=$2))",
    )
    .bind(target)
    .bind(&input.plan_id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(ApiError::BadRequest("Unknown plan".into()));
    }
    sqlx::query("INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$2,'assign_plan',$3)")
 .bind(actor).bind(target).bind(json!({"old_plan":old,"new_plan":input.plan_id})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
