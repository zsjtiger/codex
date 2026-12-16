use uuid::Uuid;
pub async fn claim(
    pool: &sqlx::PgPool,
    key: &(Uuid, String),
    hash: &str,
    session: Uuid,
) -> Result<Option<(Uuid, bool)>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let gateway:Uuid=sqlx::query_scalar("SELECT gateway_id FROM worker_sessions
      WHERE environment_id=$1 AND name=$2 AND session_id=$3 AND lease_until>clock_timestamp() FOR SHARE")
       .bind(key.0).bind(&key.1).bind(session).fetch_one(&mut *tx).await?;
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
    sqlx::query(
        "UPDATE turns SET dispatch_started_at=now(),executor_name=$2,gateway_id=$3,
        lease_until=clock_timestamp()+interval '90 seconds' WHERE id=$1",
    )
    .bind(id)
    .bind(&key.1)
    .bind(gateway)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some((id, read_only)))
}

pub async fn register(
    pool: &sqlx::PgPool,
    key: &(Uuid, String),
    gateway: Uuid,
    session: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "INSERT INTO worker_sessions(environment_id,name,gateway_id,session_id,lease_until)
        VALUES($1,$2,$3,$4,clock_timestamp()+interval '60 seconds')
        ON CONFLICT(environment_id,name) DO UPDATE SET gateway_id=excluded.gateway_id,
          session_id=excluded.session_id,lease_until=excluded.lease_until,metrics=NULL,sampled_at=NULL
        WHERE worker_sessions.lease_until<=clock_timestamp()",
    )
    .bind(key.0)
    .bind(&key.1)
    .bind(gateway)
    .bind(session)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn heartbeat(
    pool: &sqlx::PgPool,
    key: &(Uuid, String),
    session: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE worker_sessions SET lease_until=clock_timestamp()+interval '60 seconds'
        WHERE environment_id=$1 AND name=$2 AND session_id=$3 AND lease_until>clock_timestamp()",
    )
    .bind(key.0)
    .bind(&key.1)
    .bind(session)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn release(
    pool: &sqlx::PgPool,
    key: &(Uuid, String),
    session: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM worker_sessions WHERE environment_id=$1 AND name=$2 AND session_id=$3",
    )
    .bind(key.0)
    .bind(&key.1)
    .bind(session)
    .execute(pool)
    .await?;
    Ok(())
}
