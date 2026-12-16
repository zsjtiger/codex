//! Operational metadata only. Worker credentials, inputs and RPC payloads stay private.
use super::Admin;
use crate::{AppState, error::ApiError};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/cluster", get(report))
        .route("/admin/jobs/{id}/assign", post(assign))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    offset: u32,
}

async fn report(
    State(state): State<AppState>,
    _: Admin,
    Query(page): Query<Page>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        sqlx::query_scalar(include_str!("cluster.sql"))
            .bind(state.gateway_id)
            .bind(i64::from(page.offset))
            .fetch_one(&state.pool)
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    // Empty string restores automatic scheduling. A missing field is never a reset.
    worker: String,
    expected: String,
}

async fn assign(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Path(id): Path<Uuid>,
    Json(change): Json<Assignment>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.pool.begin().await?;
    // Serialize with worker claims. Never move a previously initialized volume.
    let (thread,env,user,previous):(Uuid,Uuid,Uuid,Option<String>)=sqlx::query_as(
        "SELECT th.id,e.id,t.created_by,th.executor_name FROM turns t
         JOIN threads th ON th.id=t.thread_id JOIN environments e ON e.id=th.environment_id
         WHERE t.id=$1 AND t.status='queued' AND t.dispatch_started_at IS NULL
           AND t.created_by=th.created_by AND e.private_sandboxes AND e.endpoint='worker://pool'
           AND th.repo_id IS NULL AND th.codex_thread_id IS NULL AND t.seq=1
           AND NOT EXISTS(SELECT FROM turns x WHERE x.thread_id=th.id AND x.dispatch_started_at IS NOT NULL)
         FOR UPDATE OF th,t")
        .bind(id).fetch_optional(&mut *tx).await?
        .ok_or_else(||ApiError::Conflict("Only unclaimed first turns in private pools can be reassigned".into()))?;
    if previous.as_deref().unwrap_or_default() != change.expected
        || change.worker == change.expected
    {
        return Err(ApiError::Conflict(
            "Assignment changed. Refresh the cluster view".into(),
        ));
    }
    let next = (!change.worker.is_empty()).then_some(change.worker);
    if let Some(name) = &next {
        sqlx::query(
            "SELECT 1 FROM worker_sessions WHERE environment_id=$1 AND name=$2
            AND lease_until>clock_timestamp() FOR SHARE",
        )
        .bind(env)
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::Conflict("Worker unavailable in this pool".into()))?;
    }
    sqlx::query("UPDATE threads SET executor_name=$2 WHERE id=$1")
        .bind(thread)
        .bind(&next)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$2,'assign_job',$3)")
        .bind(actor).bind(user).bind(json!({"job":id,"environment":env,"from":previous,"to":next})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
