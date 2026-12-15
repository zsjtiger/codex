use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;
/// Appends one audit entry. Pass a transaction so the entry commits with the change it describes.
pub async fn record(
    exec: impl PgExecutor<'_>,
    workspace_id: Uuid,
    actor_id: Uuid,
    action: &str,
    target_type: &str,
    target_id: impl ToString,
    metadata: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, metadata)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .bind(action)
    .bind(target_type)
    .bind(target_id.to_string())
    .bind(metadata)
    .execute(exec)
    .await?;
    Ok(())
}
