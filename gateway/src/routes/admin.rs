//! Platform administration is independent of workspace membership.
use crate::{auth::CurrentUser, error::ApiError, state::AppState};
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
        .route("/admin/users", get(users))
        .route("/admin/users/{id}", patch(change))
        .route("/admin/audit", get(audit))
}

pub(super) async fn is_admin(state: &AppState, user: &CurrentUser) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM users u JOIN sessions s ON s.user_id=u.id
        WHERE u.id=$1 AND u.platform_admin AND NOT u.disabled AND s.id=$2
        AND s.password_verified AND s.revoked_at IS NULL AND s.expires_at>now())",
    )
    .bind(user.id)
    .bind(user.session_id)
    .fetch_one(&state.pool)
    .await?)
}

pub(super) struct Admin(pub(super) Uuid);
impl axum::extract::FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, ApiError> {
        let user = CurrentUser::from_request_parts(parts, state).await?;
        if !is_admin(state, &user).await? {
            return Err(ApiError::Forbidden);
        }
        Ok(Self(user.id))
    }
}

#[derive(Deserialize, Default)]
struct Filter {
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: u32,
}

async fn users(
    State(state): State<AppState>,
    _: Admin,
    Query(f): Query<Filter>,
) -> Result<Json<Value>, ApiError> {
    if f.q.len() > 320 {
        return Err(ApiError::BadRequest("Search too long".into()));
    }
    let data:Value=sqlx::query_scalar(
        "WITH matches AS (
            SELECT id, username, display_name, email, platform_admin, disabled, plan_id, turns_per_minute, daily_tokens, monthly_tokens, max_active, max_sandboxes, daily_sandbox_seconds, storage_mib, created_at
            FROM users WHERE $1='' OR strpos(lower(concat_ws(' ',username,email,display_name)),lower($1))>0
         ), page AS (SELECT * FROM matches ORDER BY created_at DESC,id LIMIT 20 OFFSET $2),
         usage AS (
            SELECT user_id, sum(input_tokens) AS input, sum(output_tokens) AS output
            FROM usage_records WHERE recorded_at >= now()-interval '30 days' GROUP BY user_id
         )
         SELECT jsonb_build_object(
            'total',(SELECT count(*) FROM users),
            'plans',(SELECT jsonb_object_agg(id,to_jsonb(p)) FROM account_plans p),
            'disabled',(SELECT count(*) FROM users WHERE disabled),
            'workspaces',(SELECT count(*) FROM workspaces),
            'tokens',(SELECT coalesce(sum(input+output),0) FROM usage),
            'matched',(SELECT count(*) FROM matches),
            'users',coalesce((SELECT jsonb_agg(to_jsonb(p) || jsonb_build_object(
                'sandbox_active',m.active,'sandbox_seconds',floor(m.seconds),
                'stored_bytes',(SELECT coalesce(sum(size_bytes),0) FROM attachments WHERE uploaded AND uploaded_by=p.id),
                'input',coalesce(u.input,0),'output',coalesce(u.output,0),
                'sessions',(SELECT count(*) FROM sessions WHERE user_id=p.id AND revoked_at IS NULL AND expires_at>now()))
                ORDER BY p.created_at DESC,p.id)
                FROM page p CROSS JOIN LATERAL sandbox_usage(p.id) m LEFT JOIN usage u ON u.user_id=p.id),'[]'::jsonb))")
        .bind(f.q.trim()).bind(i64::from(f.offset)).fetch_one(&state.pool).await?;
    let mut data = data;
    data["default_limit"] = json!(state.turns_per_minute);
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Disable,
    Enable,
    Revoke,
    SetLimit {
        limit: i32,
    },
    ResetLimit,
    SetQuotas {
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
    },
}

async fn change(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Path(target): Path<Uuid>,
    Json(change): Json<Change>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.pool.begin().await?;
    let (admin, disabled, old_limit): (bool, bool, Option<i32>) = sqlx::query_as(
        "SELECT platform_admin,disabled,turns_per_minute FROM users WHERE id=$1 FOR UPDATE",
    )
    .bind(target)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    if admin || actor == target {
        return Err(ApiError::Forbidden);
    }
    let mut quota_details = None;
    let (action, new_disabled, new_limit) = match change {
        Change::SetQuotas {
            daily_tokens,
            monthly_tokens,
            max_active,
            max_sandboxes,
            daily_sandbox_seconds,
            storage_mib,
        } => {
            if [daily_tokens, monthly_tokens]
                .into_iter()
                .flatten()
                .any(|n| !(0..=9_007_199_254_740_991).contains(&n))
                || max_active.is_some_and(|n| !(0..=10000).contains(&n))
            {
                return Err(ApiError::BadRequest("Quota out of range".into()));
            }
            let before: Value = sqlx::query_scalar(
                "SELECT jsonb_build_object('daily_tokens',daily_tokens,'monthly_tokens',monthly_tokens,'max_active',max_active,'max_sandboxes',max_sandboxes,'daily_sandbox_seconds',daily_sandbox_seconds,'storage_mib',storage_mib) FROM users WHERE id=$1"
            ).bind(target).fetch_one(&mut *tx).await?;
            let [max_sandboxes, daily_sandbox_seconds, storage_mib] =
                resource_limits(&before, [max_sandboxes, daily_sandbox_seconds, storage_mib])?;
            sqlx::query(
                "UPDATE users SET daily_tokens=$2,monthly_tokens=$3,max_active=$4,max_sandboxes=$5,daily_sandbox_seconds=$6,storage_mib=$7 WHERE id=$1",
            )
            .bind(target)
            .bind(daily_tokens)
            .bind(monthly_tokens)
            .bind(max_active).bind(max_sandboxes).bind(daily_sandbox_seconds).bind(storage_mib)
            .execute(&mut *tx)
            .await?;
            quota_details = Some(json!({"previous":before,"current":{
                "daily_tokens":daily_tokens,"monthly_tokens":monthly_tokens,"max_active":max_active,"max_sandboxes":max_sandboxes,"daily_sandbox_seconds":daily_sandbox_seconds,"storage_mib":storage_mib
            }}));
            ("set_quotas", disabled, old_limit)
        }
        Change::Disable => ("disable", true, old_limit),
        Change::Enable => ("enable", false, old_limit),
        Change::Revoke => ("revoke", disabled, old_limit),
        Change::SetLimit { limit } if (0..=10000).contains(&limit) => {
            ("set_limit", disabled, Some(limit))
        }
        Change::SetLimit { .. } => {
            return Err(ApiError::BadRequest("Limit must be 0–10000".into()));
        }
        Change::ResetLimit => ("reset_limit", disabled, None),
    };
    sqlx::query("UPDATE users SET disabled=$2,turns_per_minute=$3,updated_at=now() WHERE id=$1")
        .bind(target)
        .bind(new_disabled)
        .bind(new_limit)
        .execute(&mut *tx)
        .await?;
    if matches!(action, "disable" | "revoke") {
        sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
            .bind(target)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$2,$3,$4)")
        .bind(actor).bind(target).bind(action)
        .bind(quota_details.unwrap_or_else(|| json!({"before":old_limit,"after":new_limit,"was_disabled":disabled,"disabled":new_disabled})))
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(State(state): State<AppState>, _: Admin) -> Result<Json<Vec<Value>>, ApiError> {
    let rows=sqlx::query_scalar("SELECT jsonb_build_object('id',a.id,'actor',u.email,'target',t.email,
        'action',a.action,'details',a.details,'time',a.created_at) FROM platform_audit a
        JOIN users u ON u.id=a.actor_id JOIN users t ON t.id=a.target_id ORDER BY a.id DESC LIMIT 100")
        .fetch_all(&state.pool).await?;
    Ok(Json(rows))
}

// Older clients omit these fields. Explicit null restores inheritance.
pub(super) fn optional_limit<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<i32>>, D::Error> {
    Option::<i32>::deserialize(d).map(Some)
}

pub(super) fn resource_limits(
    before: &Value,
    patch: [Option<Option<i32>>; 3],
) -> Result<[Option<i32>; 3], ApiError> {
    let keys = ["max_sandboxes", "daily_sandbox_seconds", "storage_mib"];
    let values = std::array::from_fn(|i| {
        patch[i].unwrap_or_else(|| before[keys[i]].as_i64().map(|v| v as i32))
    });
    if values[0].is_some_and(|v| v > 10000) || values.iter().flatten().any(|v| *v < 0) {
        return Err(ApiError::BadRequest("Resource quota out of range".into()));
    }
    Ok(values)
}
