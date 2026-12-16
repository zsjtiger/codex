//! A gateway heartbeat is independent of the jobs it currently owns.
use crate::AppState;

pub async fn heartbeat(state: &AppState) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO gateway_nodes(id) VALUES ($1)
        ON CONFLICT(id) DO UPDATE SET last_seen=now()",
    )
    .bind(state.gateway_id)
    .execute(&state.pool)
    .await?;
    sqlx::query("DELETE FROM gateway_nodes WHERE last_seen<now()-interval '24 hours'")
        .execute(&state.pool)
        .await?;
    Ok(())
}

pub async fn start(state: &AppState) -> Result<(), sqlx::Error> {
    heartbeat(state).await?;
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            if let Err(error) = heartbeat(&state).await {
                tracing::warn!(%error,"gateway heartbeat failed");
            }
        }
    });
    Ok(())
}
