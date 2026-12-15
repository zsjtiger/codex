use uuid::Uuid;
pub async fn available(
    pool: &sqlx::PgPool,
    user: Uuid,
    providers: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT model FROM managed_models m WHERE enabled
 AND EXISTS(SELECT FROM users WHERE id=$1 AND NOT disabled AND (NOT m.admins_only OR platform_admin))
 AND EXISTS(SELECT FROM model_keys k WHERE k.model=m.model AND provider=ANY($2)) ORDER BY model",
    )
    .bind(user)
    .bind(providers)
    .fetch_all(pool)
    .await
}
