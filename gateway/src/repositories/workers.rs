use uuid::Uuid;
pub async fn claim(
    pool: &sqlx::PgPool,
    key: &(Uuid, String),
    hash: &str,
) -> Result<Option<(Uuid, bool)>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let (paused, read_only): (bool, bool) = sqlx::query_as(
        "SELECT dispatch_paused,turn_read_only FROM environments
         WHERE id=$1 AND executor_hash=$2 FOR SHARE",
    )
    .bind(key.0)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    if paused {
        return Ok(None);
    }
    let next: Option<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT t.id,th.id,t.created_by FROM threads th JOIN turns t ON th.id=t.thread_id
  WHERE th.environment_id=$1 AND t.status='queued' AND t.dispatch_started_at IS NULL
    AND (t.created_by IS NULL OR sandbox_available(t.created_by))
    AND (th.executor_name IS NULL OR th.executor_name=$2)
    AND NOT EXISTS (SELECT FROM turns prev WHERE prev.thread_id=th.id AND prev.seq<t.seq
                    AND prev.status IN ('queued','running'))
  ORDER BY t.created_at,t.id LIMIT 1 FOR UPDATE OF th,t SKIP LOCKED",
    )
    .bind(key.0)
    .bind(&key.1)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, thread, user)) = next else {
        return Ok(None);
    };
    // A second statement after the account lock sees other workers' committed claims.
    if let Some(user) = user {
        if sqlx::query("SELECT id FROM users WHERE id=$1 FOR NO KEY UPDATE SKIP LOCKED")
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?
            .is_none()
        {
            return Ok(None);
        }
        if !sqlx::query_scalar::<_, bool>("SELECT sandbox_available($1)")
            .bind(user)
            .fetch_one(&mut *tx)
            .await?
        {
            return Ok(None);
        }
    }
    sqlx::query("UPDATE threads SET executor_name=$2 WHERE id=$1")
        .bind(thread)
        .bind(&key.1)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE turns SET dispatch_started_at=now(),executor_name=$2 WHERE id=$1")
        .bind(id)
        .bind(&key.1)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some((id, read_only)))
}
