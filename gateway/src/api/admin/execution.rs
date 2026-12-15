//! Platform-wide execution metadata. Never return prompts, output, or endpoint credentials.
use super::Admin;
use crate::{AppState, auth, error::ApiError, runtime::executor};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/workers/execute/{pool}/{name}",
            get(crate::runtime::workers::connect),
        )
        .route("/admin/jobs", get(jobs))
        .route("/admin/jobs/{id}/stop", post(stop))
        .route("/admin/runtimes", get(runtimes))
        .route("/admin/runtimes/{id}", post(control))
        .route("/workers/heartbeat", post(heartbeat))
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Filter {
    status: String,
    offset: u32,
}

async fn jobs(
    State(state): State<AppState>,
    _: Admin,
    Query(filter): Query<Filter>,
) -> Result<Json<Vec<Value>>, ApiError> {
    if !matches!(
        filter.status.as_str(),
        "" | "queued" | "running" | "completed" | "failed" | "interrupted"
    ) {
        return Err(ApiError::BadRequest("Invalid job filter".into()));
    }
    let rows=sqlx::query_scalar(
 "SELECT jsonb_build_object('id',t.id,'kind',t.kind,'model',t.model,'executor',t.executor_name,
 'elapsed_ms',CASE WHEN t.executor_name IS NOT NULL AND t.completed_at IS NOT NULL AND t.dispatch_started_at IS NOT NULL
 THEN greatest(0,floor(extract(epoch FROM (t.completed_at-t.dispatch_started_at))*1000)) END,
   'status',CASE WHEN t.status='queued' AND t.dispatch_started_at IS NOT NULL THEN 'starting' ELSE t.status END,
   'created',t.created_at,'finished',t.completed_at,'workspace',w.name,'environment',e.name,'email',u.email)
 FROM turns t JOIN threads th ON th.id=t.thread_id JOIN workspaces w ON w.id=th.workspace_id
 LEFT JOIN environments e ON e.id=th.environment_id LEFT JOIN users u ON u.id=t.created_by
 WHERE ($1='' OR t.status=$1)
 ORDER BY t.created_at DESC,t.id DESC LIMIT 31 OFFSET $2")
 .bind(filter.status).bind(i64::from(filter.offset)).fetch_all(&state.pool).await?;
    Ok(Json(rows))
}

async fn stop(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.pool.begin().await?;
    let (status,claimed,user):(String,bool,Option<Uuid>)=sqlx::query_as(
 "SELECT status,dispatch_started_at IS NOT NULL,created_by FROM turns WHERE id=$1 FOR UPDATE")
 .bind(id).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let action = match status.as_str() {
        "queued" if !claimed => {
            sqlx::query("UPDATE turns SET status='interrupted',completed_at=now() WHERE id=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            "cancel_job"
        }
        "running" => "request_interrupt",
        _ => return Err(ApiError::Conflict("Job is starting or finished".into())),
    };
    sqlx::query(
        "INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$2,$3,$4)",
    )
    .bind(actor)
    .bind(user.unwrap_or(actor))
    .bind(action)
    .bind(json!({"job":id}))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if status == "running" {
        executor::interrupt(&state, id)
            .await
            .map_err(|_| ApiError::Conflict("Interrupt not acknowledged".into()))?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn runtimes(
    State(state): State<AppState>,
    _: Admin,
    Query(filter): Query<Filter>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let connected = state.runtime.connected().await;
    let rows=sqlx::query_scalar(
 "SELECT jsonb_build_object('id',e.id,'name',e.name,'workspace',w.name,'remote',e.endpoint IS NOT NULL,
 'isolated',e.private_sandboxes,'pool',coalesce(e.endpoint='worker://pool',false),'authorized',e.executor_hash IS NOT NULL,
 'slots',coalesce(slots.items,'[]'::jsonb),
 'connected',e.id=ANY($1) OR slots.items IS NOT NULL,'paused',e.dispatch_paused,'read_only',e.turn_read_only,
 'running',jobs.running,'queued',jobs.queued,'monitor',m.environment_id IS NOT NULL,
 'seen',m.last_seen,'online',coalesce(m.last_seen>now()-interval '90 seconds',false),
 'cores',m.cores,'load',m.load_one,'total',m.memory_total_mb,'available',m.memory_available_mb,
 'disk',m.disk_free_mb,'reachable',m.service_reachable)
 FROM environments e JOIN workspaces w ON w.id=e.workspace_id
 LEFT JOIN worker_monitors m ON m.environment_id=e.id
 LEFT JOIN LATERAL (
 SELECT jsonb_agg(jsonb_build_object('name',s.name,'job',(
   SELECT t.id FROM turns t JOIN threads th ON th.id=t.thread_id
   WHERE th.environment_id=e.id AND t.executor_name=s.name AND t.gateway_id=s.gateway_id
     AND t.status IN ('queued','running') AND t.lease_until>now() LIMIT 1
 ),'gateway_id',s.gateway_id) ORDER BY s.name) items
 FROM worker_sessions s WHERE s.environment_id=e.id AND s.lease_until>now()
 ) slots ON true
 CROSS JOIN LATERAL (
 SELECT count(*) FILTER(WHERE t.status='queued') queued,count(*) FILTER(WHERE t.status='running') running
 FROM turns t JOIN threads th ON th.id=t.thread_id WHERE th.environment_id=e.id AND t.status IN ('queued','running')
 ) jobs
 WHERE NOT $2 OR m.environment_id IS NOT NULL OR e.endpoint='worker://pool'
 ORDER BY e.created_at DESC,e.id DESC LIMIT 31 OFFSET $3")
 .bind(connected).bind(filter.status=="workers").bind(i64::from(filter.offset)).fetch_all(&state.pool).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct Control {
    action: String,
}
async fn control(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Path(id): Path<Uuid>,
    Json(req): Json<Control>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = state.pool.begin().await?;
    let name: String = sqlx::query_scalar("SELECT name FROM environments WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    let mut id = id;
    let mut name = name;
    let mut result = json!({});
    match req.action.as_str() {
        "create_pool" | "rotate_pool" | "revoke_pool" => {
            if req.action != "revoke_pool" && crate::models::enabled() {
                return Err(ApiError::Conflict(
                    "Managed models require local execution".into(),
                ));
            }
            if req.action == "create_pool" {
                let new_id = Uuid::new_v4();
                name = format!("Pool-{}", &new_id.simple().to_string()[..10]);
                sqlx::query("INSERT INTO environments (id,workspace_id,name,status,endpoint,private_sandboxes)
                             SELECT $2,workspace_id,$3,'ready','worker://pool',true FROM environments WHERE id=$1")
                    .bind(id).bind(new_id).bind(&name).execute(&mut *tx).await?;
                id = new_id;
            }
            let token =
                (req.action != "revoke_pool").then(|| format!("exec_{}", auth::new_token()));
            let changed = sqlx::query(
                "UPDATE environments SET executor_hash=$2 WHERE id=$1 AND endpoint='worker://pool'",
            )
            .bind(id)
            .bind(token.as_deref().map(auth::hash_token))
            .execute(&mut *tx)
            .await?;
            if changed.rows_affected() == 0 {
                return Err(ApiError::BadRequest("Expected execution pool".into()));
            }
            result = json!({"id":id,"name":name,"token":token});
        }
        "pause" | "resume" => {
            sqlx::query("UPDATE environments SET dispatch_paused=$2 WHERE id=$1")
                .bind(id)
                .bind(req.action == "pause")
                .execute(&mut *tx)
                .await?;
        }
        "read_only" | "restore_policy" => {
            sqlx::query("UPDATE environments SET turn_read_only=$2 WHERE id=$1")
                .bind(id)
                .bind(req.action == "read_only")
                .execute(&mut *tx)
                .await?;
        }
        "issue_monitor" | "revoke_monitor" => {
            sqlx::query("DELETE FROM worker_monitors WHERE environment_id=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            if req.action == "issue_monitor" {
                let token = format!("worker_{}", auth::new_token());
                sqlx::query("INSERT INTO worker_monitors(environment_id,token_hash) VALUES($1,$2)")
                    .bind(id)
                    .bind(auth::hash_token(&token))
                    .execute(&mut *tx)
                    .await?;
                result = json!({"token":token});
            }
        }
        _ => return Err(ApiError::BadRequest("Invalid control".into())),
    }
    sqlx::query("INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$1,'runtime_control',$2)")
 .bind(actor).bind(json!({"environment":id,"name":name,"operation":req.action})).execute(&mut *tx).await?;
    tx.commit().await?;
    if req.action == "resume" {
        let threads:Vec<Uuid>=sqlx::query_scalar("SELECT DISTINCT thread_id FROM turns t JOIN threads th ON th.id=t.thread_id WHERE th.environment_id=$1 AND t.status='queued'")
 .bind(id).fetch_all(&state.pool).await?;
        for thread in threads {
            executor::spawn_drain(state.clone(), thread);
        }
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Heartbeat {
    cores: i32,
    load_one: f64,
    memory_total_mb: i64,
    memory_available_mb: i64,
    disk_free_mb: i64,
    service_reachable: bool,
}
async fn heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(h): Json<Heartbeat>,
) -> Result<StatusCode, ApiError> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.starts_with("worker_"))
        .ok_or(ApiError::Unauthorized)?;
    if h.cores < 1
        || h.load_one < 0.0
        || h.memory_total_mb < 1
        || !(0..=h.memory_total_mb).contains(&h.memory_available_mb)
        || h.disk_free_mb < 0
    {
        return Err(ApiError::BadRequest("Invalid worker metrics".into()));
    }
    let result=sqlx::query("UPDATE worker_monitors SET last_seen=now(),cores=$2,load_one=$3,memory_total_mb=$4,memory_available_mb=$5,disk_free_mb=$6,service_reachable=$7 WHERE token_hash=$1")
 .bind(auth::hash_token(token)).bind(h.cores).bind(h.load_one).bind(h.memory_total_mb).bind(h.memory_available_mb).bind(h.disk_free_mb).bind(h.service_reachable).execute(&state.pool).await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::Unauthorized);
    }
    Ok(StatusCode::NO_CONTENT)
}
