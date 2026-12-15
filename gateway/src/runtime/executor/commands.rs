use super::*;
/// Forks a codex thread through its turn `last_turn_id` (included). Returns the id of the new thread.
pub async fn fork_codex_thread(
    state: &AppState,
    environment_id: Uuid,
    endpoint: Option<&str>,
    codex_thread_id: &str,
    last_turn_id: &str,
) -> Result<String, String> {
    let lease = state
        .runtime
        .lease(environment_id, endpoint)
        .await
        .map_err(|err| err.to_string())?;
    if !lease.is_thread_loaded(codex_thread_id) {
        lease
            .request("thread/resume", json!({ "threadId": codex_thread_id }))
            .await
            .map_err(|err| err.to_string())?;
        lease.mark_thread_loaded(codex_thread_id);
    }
    // The history is copied by the gateway, so app-server does not send the turns back.
    let response = lease
        .request(
            "thread/fork",
            json!({
                "threadId": codex_thread_id,
                "lastTurnId": last_turn_id,
                "ephemeral": false,
                "excludeTurns": true,
            }),
        )
        .await
        .map_err(|err| err.to_string())?;
    response
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "thread/fork returned no thread id".to_string())
}

/// Adds text to the turn that is running in a thread, as app-server's steer. Returns the turn it went to.
pub async fn steer(state: &AppState, thread_id: Uuid, text: &str) -> Result<String, String> {
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<String>,
        String,
    )> = sqlx::query_as(
        "SELECT t.codex_turn_id, th.codex_thread_id, th.environment_id, e.endpoint, t.status
         FROM turns t
         JOIN threads th ON th.id = t.thread_id
         LEFT JOIN environments e ON e.id = th.environment_id
         WHERE t.thread_id = $1 AND t.status = 'running' AND t.kind IN ('message', 'review')
         ORDER BY t.seq DESC LIMIT 1",
    )
    .bind(thread_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|err| err.to_string())?;
    let Some((Some(codex_turn_id), Some(codex_thread_id), Some(environment_id), endpoint, _)) = row
    else {
        return Err("no turn is running in this chat".to_string());
    };
    let lease = state
        .runtime
        .lease(environment_id, endpoint.as_deref())
        .await
        .map_err(|err| err.to_string())?;
    lease
        .request(
            "turn/steer",
            json!({
                "threadId": codex_thread_id,
                "expectedTurnId": codex_turn_id,
                "input": [{ "type": "text", "text": text }],
            }),
        )
        .await
        .map_err(|err| err.to_string())?;
    Ok(codex_turn_id)
}

/// Asks app-server to interrupt a running turn.
pub async fn interrupt(state: &AppState, turn_id: Uuid) -> Result<(), String> {
    use crate::runtime::relay::{self, Command};
    let owner:Uuid=sqlx::query_scalar("SELECT gateway_id FROM turns WHERE id=$1 AND status='running' AND lease_until>clock_timestamp()")
        .bind(turn_id).fetch_one(&state.pool).await.map_err(|_|"no active execution owner".to_string())?;
    if owner != state.gateway_id {
        return relay::request(state, owner, Command::Interrupt { turn: turn_id }).await;
    }
    interrupt_local(state, turn_id).await
}

pub(crate) async fn interrupt_local(state: &AppState, turn_id: Uuid) -> Result<(), String> {
    let (codex_thread_id, codex_turn_id, environment_id, endpoint): (
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT th.codex_thread_id, t.codex_turn_id, th.environment_id, e.endpoint
             FROM turns t
             JOIN threads th ON th.id = t.thread_id
             LEFT JOIN environments e ON e.id = th.environment_id
             WHERE t.id = $1 AND t.status = 'running' AND t.gateway_id=$2 AND t.lease_until>clock_timestamp()",
    )
    .bind(turn_id).bind(state.gateway_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|err| err.to_string())?;
    let environment_id = environment_id.ok_or_else(|| "thread has no environment".to_string())?;
    let (Some(codex_thread_id), Some(codex_turn_id)) = (codex_thread_id, codex_turn_id) else {
        return Err("turn has not started on app-server yet".to_string());
    };
    let lease = if endpoint.as_deref() == Some(crate::runtime::workers::POOL) {
        state.runtime.workers.running(turn_id)
    } else {
        state
            .runtime
            .existing_lease(environment_id, endpoint.as_deref())
            .await
    }
    .ok_or_else(|| "running connection no longer available".to_string())?;
    lease
        .request(
            "turn/interrupt",
            json!({ "threadId": codex_thread_id, "turnId": codex_turn_id }),
        )
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}
