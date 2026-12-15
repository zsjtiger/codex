use super::*;
/// Starts draining a thread's queue in the background.
pub fn spawn_drain(state: AppState, thread_id: Uuid) {
    tokio::spawn(async move { drain(&state, thread_id).await });
}

async fn drain(state: &AppState, thread_id: Uuid) {
    let lock = state.runtime.thread_lock(thread_id);
    let _turn_order = lock.lock().await;
    loop {
        // Cancellation can win only before this atomic claim. Leave paused queues intact.
        let next: Option<(Uuid, bool)> =
            match crate::repositories::turns::claim_local(&state.pool, thread_id).await {
                Ok(next) => next,
                Err(err) => {
                    tracing::error!(%thread_id, %err, "could not read turn queue");
                    return;
                }
            };
        let Some((turn_id, read_only)) = next else {
            return;
        };
        if let Err(err) = run_turn(state, turn_id, read_only, None).await {
            tracing::warn!(%turn_id, %err, "turn failed");
            if let Err(db_err) = mark_failed(&state.pool, turn_id, &err.to_string()).await {
                tracing::error!(%turn_id, %db_err, "could not record turn failure");
            }
        }
    }
}

/// On startup: turns left `running` by a previous process can no longer finish, so they
/// are failed. Threads with queued turns get their queues drained again.
pub async fn recover(state: &AppState) -> Result<usize, sqlx::Error> {
    let interrupted = sqlx::query(
        "UPDATE turns SET status = 'failed', error = 'gateway restarted before the turn finished', completed_at = now()
         WHERE status = 'running' OR (status='queued' AND dispatch_started_at IS NOT NULL AND executor_name IS NOT NULL)",
    )
    .execute(&state.pool)
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE threads SET state = 'failed'
         WHERE id IN (SELECT thread_id FROM turns WHERE error = 'gateway restarted before the turn finished')",
    )
    .execute(&state.pool)
    .await?;

    sqlx::query("UPDATE turns SET dispatch_started_at=NULL WHERE status='queued' AND dispatch_started_at IS NOT NULL")
        .execute(&state.pool).await?;
    let queued: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT thread_id FROM turns WHERE status = 'queued'")
            .fetch_all(&state.pool)
            .await?;
    for thread_id in queued {
        spawn_drain(state.clone(), thread_id);
    }
    Ok(interrupted as usize)
}
