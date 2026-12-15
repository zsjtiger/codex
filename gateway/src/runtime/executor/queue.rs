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
            match crate::repositories::turns::claim_local(state.gateway_id, &state.pool, thread_id)
                .await
            {
                Ok(next) => next,
                Err(err) => {
                    tracing::error!(%thread_id, %err, "could not read turn queue");
                    return;
                }
            };
        let Some((turn_id, read_only)) = next else {
            return;
        };
        if let Err(err) = run_turn(state, turn_id, read_only, SandboxExecutor::Direct).await {
            tracing::warn!(%turn_id, %err, "turn failed");
            if let Err(db_err) = mark_failed(state, turn_id, &err.to_string()).await {
                tracing::error!(%turn_id, %db_err, "could not record turn failure");
            }
        }
    }
}

/// Recover only abandoned work. The claim itself is atomic across gateways.
pub async fn recover(state: &AppState) -> Result<usize, sqlx::Error> {
    let interrupted = leases::expire(&state.pool).await?;
    let queued:Vec<Uuid>=sqlx::query_scalar(
        "SELECT DISTINCT t.thread_id FROM turns t JOIN threads th ON th.id=t.thread_id
         LEFT JOIN environments e ON e.id=th.environment_id
         WHERE t.status='queued' AND t.dispatch_started_at IS NULL
           AND NOT coalesce(e.dispatch_paused,false) AND e.endpoint IS DISTINCT FROM 'worker://pool'
           AND NOT EXISTS(SELECT FROM turns a WHERE a.thread_id=t.thread_id
             AND (a.status='running' OR (a.status='queued' AND a.dispatch_started_at IS NOT NULL)))")
        .fetch_all(&state.pool).await?;
    for thread_id in queued {
        spawn_drain(state.clone(), thread_id);
    }
    Ok(interrupted)
}

pub fn spawn_recovery(state: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Err(error) = recover(&state).await {
                tracing::warn!(%error,"could not recover expired execution leases");
            }
        }
    });
}
