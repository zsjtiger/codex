use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) enum Command {
    Interrupt {
        turn: Uuid,
    },
    Approve {
        request: Uuid,
        thread: Uuid,
        result: Value,
    },
}

/// The caller has already authenticated and authorized the operation.
/// A timeout is ambiguous, so never automatically replay an RPC.
pub(crate) async fn request(
    state: &AppState,
    target: Uuid,
    command: Command,
) -> Result<(), String> {
    let id = Uuid::new_v4();
    let wait = async {
        sqlx::query(
            "WITH queued AS (INSERT INTO gateway_commands(id,gateway,command)
            VALUES($1,$2,$3) RETURNING gateway)
            SELECT pg_notify('gw_'||replace(gateway::text,'-',''),'') FROM queued",
        )
        .bind(id)
        .bind(target)
        .bind(sqlx::types::Json(command))
        .execute(&state.pool)
        .await?;
        loop {
            time::sleep(Duration::from_millis(50)).await;
            if let Some(success)=sqlx::query_scalar::<_,bool>(
                "DELETE FROM gateway_commands WHERE id=$1 AND success IS NOT NULL RETURNING success")
                .bind(id).fetch_optional(&state.pool).await? {
                return Ok::<_,sqlx::Error>(success);
            }
        }
    };
    match time::timeout(Duration::from_secs(10), wait).await {
        Ok(Ok(true)) => Ok(()),
        _ => Err("owning gateway did not acknowledge the request".into()),
    }
}

pub(super) async fn dispatch(state: &AppState) -> Result<(), sqlx::Error> {
    let requests: Vec<(Uuid, Value)> = sqlx::query_as(
        "UPDATE gateway_commands SET claimed=true WHERE gateway=$1 AND NOT claimed
          AND expires_at>clock_timestamp() RETURNING id,command",
    )
    .bind(state.gateway_id)
    .fetch_all(&state.pool)
    .await?;
    for (id, command) in requests {
        let state = state.clone();
        tokio::spawn(async move {
            let success = match serde_json::from_value(command) {
                Ok(Command::Interrupt { turn }) => {
                    crate::runtime::executor::interrupt_local(&state, turn)
                        .await
                        .is_ok()
                }
                Ok(Command::Approve {
                    request,
                    thread,
                    result,
                }) => state
                    .runtime
                    .hub()
                    .resolve(request, &[thread], result)
                    .await
                    .is_ok(),
                Err(_) => false,
            };
            if let Err(error) = sqlx::query("UPDATE gateway_commands SET success=$2 WHERE id=$1")
                .bind(id)
                .bind(success)
                .execute(&state.pool)
                .await
            {
                tracing::warn!(%error,"control acknowledgement failed");
            }
        });
    }
    Ok(())
}
