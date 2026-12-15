//! Database time is authoritative. Expired owners cannot revive a lease.
use sqlx::PgPool;
use uuid::Uuid;

pub async fn renew(pool: &PgPool, owner: Uuid, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE turns SET lease_until=clock_timestamp()+interval '90 seconds'
        WHERE id=$1 AND gateway_id=$2 AND lease_until>clock_timestamp()
        AND status IN ('queued','running')",
    )
    .bind(id)
    .bind(owner)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Fence both writes with the same turn lock. A stale executor cannot change
/// the thread state after recovery, even when a later turn already started.
pub async fn transition(
    pool: &PgPool,
    owner: Uuid,
    id: Uuid,
    status: &str,
    error: Option<&str>,
    codex_id: Option<&str>,
    usage: (i64, i64),
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let (thread, workspace, user): (Uuid, Uuid, Option<Uuid>) = sqlx::query_as(
        "UPDATE turns t SET status=$3,error=$4,codex_turn_id=coalesce($5,t.codex_turn_id),
          completed_at=CASE WHEN $3='running' THEN NULL ELSE now() END,
          gateway_id=CASE WHEN $3='running' THEN gateway_id END,
          lease_until=CASE WHEN $3='running' THEN lease_until END
         FROM threads th WHERE t.id=$1 AND t.thread_id=th.id AND t.gateway_id=$2
          AND t.lease_until>clock_timestamp()
          AND ((t.status='running' AND $3 IN ('completed','failed','interrupted'))
               OR (t.status='queued' AND $3 IN ('running','failed')))
         RETURNING t.thread_id,th.workspace_id,t.created_by",
    )
    .bind(id)
    .bind(owner)
    .bind(status)
    .bind(error)
    .bind(codex_id)
    .fetch_one(&mut *tx)
    .await?;
    if usage.0 > 0 || usage.1 > 0 {
        crate::repositories::usage::record_usage(
            &mut *tx,
            workspace,
            user,
            Some(thread),
            Some(id),
            usage.0,
            usage.1,
        )
        .await?;
    }
    let thread_state = match status {
        "running" => "running",
        "completed" => "idle",
        _ => "failed",
    };
    sqlx::query(
        "UPDATE threads SET state=$2,updated_at=now(),
        last_activity_at=CASE WHEN $3 THEN now() ELSE last_activity_at END WHERE id=$1",
    )
    .bind(thread)
    .bind(thread_state)
    .bind(status != "running")
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Legacy running turns have no lease. Never replay a dispatched operation.
pub async fn expire(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let threads: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE turns SET status='failed',completed_at=now(),gateway_id=NULL,lease_until=NULL,
            error=CASE WHEN gateway_id IS NULL THEN 'gateway restarted before the turn finished'
                       ELSE 'execution lease expired; execution not replayed' END
         WHERE (status='running' OR (status='queued' AND dispatch_started_at IS NOT NULL))
           AND (lease_until IS NULL OR lease_until<=clock_timestamp()) RETURNING thread_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    if !threads.is_empty() {
        sqlx::query("UPDATE threads SET state='failed',updated_at=now() WHERE id=ANY($1)")
            .bind(&threads)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM worker_sessions WHERE lease_until<=clock_timestamp()")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(threads.len())
}
