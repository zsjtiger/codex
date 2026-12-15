//! Runs queued turns on their environment's codex app-server and records the outcome.
//!
//! Turns on one thread run one at a time, oldest first. A drain task holds the
//! thread's lock and works through its queued turns until none are left.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::broadcast;
use uuid::Uuid;

use super::{Notification, RpcError, RuntimeError, outputs};
use crate::{services::billing::record_usage, state::AppState};

/// Longest a single turn may run before the gateway gives up waiting for it.
const TURN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug)]
enum DispatchError {
    NoEnvironment,
    Runtime(RuntimeError),
    Rpc(RpcError),
    Protocol(String),
    Lagged,
    Disconnected,
    Timeout,
    Database(sqlx::Error),
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoEnvironment => f.write_str("thread has no environment"),
            Self::Runtime(err) => write!(f, "{err}"),
            Self::Rpc(err) => write!(f, "codex app-server error: {err}"),
            Self::Protocol(msg) => write!(f, "unexpected app-server response: {msg}"),
            Self::Lagged => f.write_str("event stream fell behind and dropped events"),
            Self::Disconnected => f.write_str("app-server connection closed during the turn"),
            Self::Timeout => f.write_str("turn timed out"),
            Self::Database(err) => write!(f, "database error: {err}"),
        }
    }
}

impl From<RuntimeError> for DispatchError {
    fn from(err: RuntimeError) -> Self {
        Self::Runtime(err)
    }
}

impl From<RpcError> for DispatchError {
    fn from(err: RpcError) -> Self {
        Self::Rpc(err)
    }
}

impl From<sqlx::Error> for DispatchError {
    fn from(err: sqlx::Error) -> Self {
        Self::Database(err)
    }
}

mod commands;
mod completion;
mod context;
mod queue;
use crate::repositories::turns::{TurnRow, load_for_execution};
pub use commands::{fork_codex_thread, interrupt, steer};
use completion::*;
pub use context::codex_mcp_config;
use context::*;
pub use queue::{recover, spawn_drain};
mod effects;
pub(crate) use effects::document_title;
use effects::{auto_commit_turn, save_summary_document};
/// Approval policy sent to codex for every thread and turn. See `start_codex_thread`.
const APPROVAL_POLICY: &str = "on-request";

pub(super) async fn run_worker_turn(
    state: &AppState,
    id: Uuid,
    read_only: bool,
    lease: super::Lease,
) {
    if let Err(err) = run_turn(state, id, read_only, Some(lease)).await {
        if let Err(e) = mark_failed(&state.pool, id, &err.to_string()).await {
            tracing::error!(%id, %e, "failed to record worker failure");
        }
    }
}

async fn run_turn(
    state: &AppState,
    turn_id: Uuid,
    read_only: bool,
    worker: Option<super::Lease>,
) -> Result<(), DispatchError> {
    let mut turn = load_for_execution(&state.pool, turn_id).await?;
    if read_only && turn.kind == "review" {
        return Err(DispatchError::Protocol(
            "reviews are unavailable in read-only mode".into(),
        ));
    }
    let environment_id = turn.environment_id.ok_or(DispatchError::NoEnvironment)?;
    let _grant = if crate::models::enabled() {
        if turn.endpoint.is_some() {
            return Err(DispatchError::Protocol(
                "managed models require a local environment".into(),
            ));
        }
        let user = turn
            .created_by
            .ok_or_else(|| DispatchError::Protocol("missing model user".into()))?;
        let available = crate::services::models::available(&state.pool, user).await?;
        let selected = available
            .into_iter()
            .find(|m| turn.model.as_ref().is_none_or(|v| v == m))
            .ok_or_else(|| DispatchError::Protocol("model unavailable for this account".into()))?;
        sqlx::query("UPDATE turns SET model=m.model,managed_model=m.model,managed_input_price=m.input_price,managed_output_price=m.output_price FROM managed_models m WHERE turns.id=$1 AND m.model=$2")
            .bind(turn_id).bind(&selected).execute(&state.pool).await?;
        let grant = crate::models::grant(turn_id, environment_id, &selected);
        turn.model = Some(selected);
        Some(grant)
    } else {
        None
    };
    let lease = match worker {
        Some(lease) => {
            if turn.repo_id.is_some() || turn.endpoint.as_deref() != Some(super::workers::POOL) {
                return Err(DispatchError::Protocol(
                    "pool requires a chat without a gateway repository".into(),
                ));
            }
            lease
        }
        None => {
            state
                .runtime
                .lease(environment_id, turn.endpoint.as_deref())
                .await?
        }
    };

    // A code thread runs in its own checkout of the repository.
    let cwd = match turn.repo_id {
        Some(repo_id) => {
            let author_auth = match turn.created_by {
                Some(user_id) => crate::code::user_auth(&state.code, &state.pool, user_id)
                    .await
                    .map_err(|err| DispatchError::Protocol(err.to_string()))?,
                None => None,
            };
            let path = crate::code::checkout(
                &state.code,
                &state.pool,
                repo_id,
                turn.thread_id,
                author_auth,
            )
            .await
            .map_err(|err| DispatchError::Protocol(err.to_string()))?;
            Some(path.to_string_lossy().to_string())
        }
        None => None,
    };

    let codex_thread_id = match &turn.codex_thread_id {
        Some(id) => id.clone(),
        None => {
            // Local environments find the workspace's skills themselves; remote ones get them inline.
            let instructions = developer_instructions(
                &state.pool,
                turn.thread_id,
                turn.workspace_id,
                turn.endpoint.is_some(),
            )
            .await?;
            start_codex_thread(
                &state.pool,
                &lease,
                turn.thread_id,
                turn.workspace_id,
                instructions,
                cwd.clone(),
            )
            .await?
        }
    };
    // A thread that was started by an earlier app-server process must be loaded again.
    if !lease.is_thread_loaded(&codex_thread_id) {
        lease
            .request("thread/resume", json!({ "threadId": codex_thread_id }))
            .await?;
        lease.mark_thread_loaded(&codex_thread_id);
    }

    // Subscribe before starting the turn so no notification can be missed.
    let mut events = lease.subscribe();
    if turn.kind == "compact" {
        return run_compact(state, turn_id, &lease, &codex_thread_id, &mut events).await;
    }
    // Local turns are told where to save files for the user; those files are kept with the reply.
    let output_dir = (turn.endpoint.is_none()).then(|| outputs::output_dir(turn_id));
    // Local environments: the workspace's skills are files Codex reads, and the selected ones are named in
    // the input. Remote environments get the selected skills' instructions in the message.
    let native = turn.endpoint.is_none();
    let mut skill_items: Vec<Value> = Vec::new();
    let mut text = if native {
        turn.input.clone()
    } else {
        with_skills(&state.pool, &turn.skill_ids, &turn.input).await?
    };
    if native {
        let rows = skill_rows(&state.pool, turn.workspace_id).await?;
        if let Some(home) = state.runtime.local_home(environment_id) {
            let root = super::native_skills::sync(&home, &rows).map_err(|err| {
                DispatchError::Protocol(format!("could not write the skills: {err}"))
            })?;
            lease
                .request("skills/extraRoots/set", json!({ "extraRoots": [root] }))
                .await?;
            for id in &turn.skill_ids {
                if let Some(row) = rows
                    .iter()
                    .find(|row| row.id == *id && super::native_skills::safe_name(&row.name))
                {
                    skill_items.push(json!({
                        "type": "skill",
                        "name": row.name,
                        "path": super::native_skills::skill_path(&root, &row.name),
                    }));
                }
            }
        }
    }
    if let Some(context) = project_files_context(state, turn.thread_id).await {
        text = format!("{context}\n\n{text}");
    }
    if let Some(context) = memory_context(&state.pool, turn.created_by).await {
        text = format!("{context}\n\n{text}");
    }
    if let Some(context) = project_memory_context(&state.pool, turn.thread_id).await {
        text = format!("{context}\n\n{text}");
    }
    if let Some(context) = past_chats_context(
        &state.pool,
        turn.created_by,
        turn.workspace_id,
        turn.thread_id,
        &turn.input,
    )
    .await
    {
        text = format!("{context}\n\n{text}");
    }
    if let Some(context) = super::documents::document_context(&state.pool, turn.thread_id).await? {
        text = format!("{context}\n\n{text}");
    }
    if let Some(dir) = &output_dir {
        if let Err(err) = std::fs::create_dir_all(dir) {
            tracing::warn!(%err, "could not create the turn's output folder");
        }
        text = format!("{}\n\n{text}", outputs::prompt_note(dir));
    }
    let mut input_items = skill_items;
    input_items.push(json!({ "type": "text", "text": text }));
    let mut params = json!({
        "threadId": codex_thread_id,
        "approvalPolicy": APPROVAL_POLICY,
        "input": input_items,
    });
    if read_only {
        params["sandboxPolicy"] = json!({"type":"readOnly","networkAccess":false});
    }
    if let Some(model) = &turn.model {
        params["model"] = json!(model);
    }
    if let Some(effort) = &turn.effort {
        params["effort"] = json!(effort);
    }
    if let Some(cwd) = &cwd {
        params["cwd"] = json!(cwd);
    }
    // A review runs as a turn of its own, on the same thread; its target was chosen when it was queued.
    let response = if turn.kind == "review" {
        let target: Value = serde_json::from_str(turn.target.as_deref().unwrap_or("null"))
            .map_err(|err| DispatchError::Protocol(format!("review target: {err}")))?;
        lease
            .request(
                "review/start",
                json!({ "threadId": codex_thread_id, "target": target, "delivery": "inline" }),
            )
            .await?
    } else {
        lease.request("turn/start", params).await?
    };
    let codex_turn_id = response
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .ok_or_else(|| DispatchError::Protocol("turn/start returned no turn id".to_string()))?
        .to_string();

    sqlx::query("UPDATE turns SET status = 'running', codex_turn_id = $2 WHERE id = $1")
        .bind(turn_id)
        .bind(&codex_turn_id)
        .execute(&state.pool)
        .await?;
    // Replies that arrived before this link are written now; later ones find the turn themselves.
    state
        .runtime
        .hub()
        .link_replies(&state.pool, &codex_turn_id)
        .await;
    sqlx::query("UPDATE threads SET state = 'running', updated_at = now() WHERE id = $1")
        .bind(turn.thread_id)
        .execute(&state.pool)
        .await?;

    let outcome = tokio::time::timeout(
        TURN_TIMEOUT,
        wait_for_completion(&mut events, &codex_thread_id, &codex_turn_id),
    )
    .await
    .map_err(|_| DispatchError::Timeout)??;

    // A code turn is committed before it reads as completed, so the commit exists by then.
    if outcome.status == "completed" {
        if let Some(repo_id) = turn.repo_id {
            auto_commit_turn(state, &turn, repo_id).await;
        }
    }

    // The document exists before the turn reads as completed, so anyone who sees the turn finish sees it.
    if outcome.status == "completed" {
        save_summary_document(state, turn_id, outcome.reply.as_deref()).await;
    }
    // The model's edits to this chat's documents land with the turn, before it reads as finished.
    if outcome.status == "completed" {
        if let Some(reply) = outcome.reply.as_deref() {
            if let Err(err) = super::documents::apply_document_edits(
                &state.pool,
                turn.thread_id,
                turn.created_by,
                reply,
            )
            .await
            {
                tracing::warn!(%err, "could not apply the document edits of a reply");
            }
            if let Err(err) = super::documents::apply_creates(
                &state.pool,
                turn_id,
                turn.workspace_id,
                turn.thread_id,
                turn.created_by,
                reply,
            )
            .await
            {
                tracing::warn!(%err, "could not save the documents of a reply");
            }
        }
    }

    // Settle usage before releasing the active slot.
    let (input_tokens, output_tokens) = outcome.usage;
    if input_tokens > 0 || output_tokens > 0 {
        record_usage(
            &state.pool,
            turn.workspace_id,
            turn.created_by,
            Some(turn.thread_id),
            Some(turn_id),
            input_tokens,
            output_tokens,
        )
        .await?;
    }

    sqlx::query("UPDATE turns SET status = $2, error = $3, completed_at = now() WHERE id = $1")
        .bind(turn_id)
        .bind(&outcome.status)
        .bind(outcome.error.as_deref())
        .execute(&state.pool)
        .await?;
    let thread_state = if outcome.status == "completed" {
        "idle"
    } else {
        "failed"
    };
    sqlx::query(
        "UPDATE threads SET state = $2, last_activity_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(turn.thread_id)
    .bind(thread_state)
    .execute(&state.pool)
    .await?;

    if let Some(dir) = &output_dir {
        outputs::collect(state, turn.workspace_id, turn.thread_id, turn_id, dir).await?;
    }

    Ok(())
}

async fn start_codex_thread(
    pool: &PgPool,
    connection: &super::RpcConnection,
    thread_id: Uuid,
    workspace_id: Uuid,
    instructions: Option<String>,
    cwd: Option<String>,
) -> Result<String, DispatchError> {
    // Ask for approval when a command needs it, so the browser can answer. With "never",
    // codex would run or fail such commands without asking anyone.
    let mut params = json!({ "approvalPolicy": APPROVAL_POLICY });
    if let Some(instructions) = instructions {
        params["developerInstructions"] = json!(instructions);
    }
    if let Some(cwd) = cwd {
        params["cwd"] = json!(cwd);
    }
    if let Some(config) = codex_mcp_config(pool, workspace_id).await? {
        params["config"] = config;
    }
    let response = connection.request("thread/start", params).await?;
    let started = response
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .ok_or_else(|| DispatchError::Protocol("thread/start returned no thread id".to_string()))?;
    sqlx::query(
        "UPDATE threads SET codex_thread_id = $2 WHERE id = $1 AND codex_thread_id IS NULL",
    )
    .bind(thread_id)
    .bind(started)
    .execute(pool)
    .await?;
    let stored: Option<String> =
        sqlx::query_scalar("SELECT codex_thread_id FROM threads WHERE id = $1")
            .bind(thread_id)
            .fetch_one(pool)
            .await?;
    let stored =
        stored.ok_or_else(|| DispatchError::Protocol("thread lost its codex id".to_string()))?;
    connection.mark_thread_loaded(&stored);
    Ok(stored)
}

pub(super) async fn mark_failed(
    pool: &PgPool,
    turn_id: Uuid,
    message: &str,
) -> Result<(), sqlx::Error> {
    let changed = sqlx::query(
        "UPDATE turns SET status = 'failed', error = $2, completed_at = now()
         WHERE id = $1 AND status IN ('queued', 'running')",
    )
    .bind(turn_id)
    .bind(message)
    .execute(pool)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    sqlx::query(
        "UPDATE threads SET state = 'failed', updated_at = now()
         WHERE id = (SELECT thread_id FROM turns WHERE id = $1)",
    )
    .bind(turn_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Compacts a thread's history. The turn completes when app-server reports that the thread was compacted.
async fn run_compact(
    state: &AppState,
    turn_id: Uuid,
    lease: &super::Lease,
    codex_thread_id: &str,
    events: &mut broadcast::Receiver<Notification>,
) -> Result<(), DispatchError> {
    sqlx::query("UPDATE turns SET status = 'running' WHERE id = $1")
        .bind(turn_id)
        .execute(&state.pool)
        .await?;
    let thread_id: Uuid = sqlx::query_scalar("SELECT thread_id FROM turns WHERE id = $1")
        .bind(turn_id)
        .fetch_one(&state.pool)
        .await?;
    sqlx::query("UPDATE threads SET state = 'running', updated_at = now() WHERE id = $1")
        .bind(thread_id)
        .execute(&state.pool)
        .await?;
    lease
        .request(
            "thread/compact/start",
            json!({ "threadId": codex_thread_id }),
        )
        .await?;
    tokio::time::timeout(TURN_TIMEOUT, async {
        loop {
            match events.recv().await {
                Ok(event)
                    if event.method == "thread/compacted"
                        && event.params.get("threadId").and_then(Value::as_str)
                            == Some(codex_thread_id) =>
                {
                    return Ok(());
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => return Err(DispatchError::Lagged),
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(DispatchError::Disconnected);
                }
            }
        }
    })
    .await
    .map_err(|_| DispatchError::Timeout)??;
    sqlx::query("UPDATE turns SET status = 'completed', completed_at = now() WHERE id = $1")
        .bind(turn_id)
        .execute(&state.pool)
        .await?;
    sqlx::query("UPDATE threads SET state = 'idle', updated_at = now() WHERE id = $1")
        .bind(thread_id)
        .execute(&state.pool)
        .await?;
    Ok(())
}
