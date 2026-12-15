use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use uuid::Uuid;

use crate::{
    auth::CurrentUser,
    authz::{Role, require_role},
    error::ApiError,
    state::AppState,
};

use crate::services::billing::{Scope, query_report, window};
pub use crate::services::billing::{UsageDay, UsageQuery, UsageReport, UsageTotals, record_usage};
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/workspaces/{id}/usage", get(report))
        .route("/me/usage", get(my_report))
}

/// Admin-only. Defaults to the last 30 days.
async fn report(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<UsageQuery>,
) -> Result<Json<UsageReport>, ApiError> {
    require_role(&state.pool, id, user.id, Role::Admin).await?;
    let (from, to) = window(&query)?;
    Ok(Json(
        query_report(&state.pool, Scope::Workspace(id), from, to).await?,
    ))
}

/// The signed-in user's own usage across all workspaces. Defaults to the last 30 days.
async fn my_report(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<UsageQuery>,
) -> Result<Json<UsageReport>, ApiError> {
    let (from, to) = window(&query)?;
    Ok(Json(
        query_report(&state.pool, Scope::User(user.id), from, to).await?,
    ))
}
