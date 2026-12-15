use uuid::Uuid;
pub async fn is_admin(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    session_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM users u JOIN sessions s ON s.user_id=u.id
        WHERE u.id=$1 AND u.platform_admin AND NOT u.disabled AND s.id=$2
        AND s.password_verified AND s.revoked_at IS NULL AND s.expires_at>now())",
    )
    .bind(user_id)
    .bind(session_id)
    .fetch_one(pool)
    .await
}
