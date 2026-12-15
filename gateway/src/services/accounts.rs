use crate::{AppState, auth::CurrentUser, error::ApiError, repositories::users};
use serde_json::Value;
pub async fn is_admin(state: &AppState, user: &CurrentUser) -> Result<bool, ApiError> {
    Ok(users::is_admin(&state.pool, user.id, user.session_id).await?)
}
pub fn resource_limits(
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
