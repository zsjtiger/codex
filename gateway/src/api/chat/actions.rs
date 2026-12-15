use super::*;
#[derive(Deserialize)]
pub struct ReviewRequest {
    target: Value,
}

#[derive(Deserialize)]
pub struct SteerRequest {
    input: String,
}

/// The label a review shows in the chat, and the target as app-server takes it. Only the fields
/// app-server reads are passed on.
fn review_target(target: &Value) -> Result<(String, Value), ApiError> {
    let text = |field: &str| {
        target
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match text("type").as_str() {
        "uncommittedChanges" => Ok((
            "Review uncommitted changes".to_string(),
            json!({ "type": "uncommittedChanges" }),
        )),
        "baseBranch" => {
            let branch = text("branch");
            validate::length("branch", &branch, 1, 200)?;
            if branch.starts_with('-') {
                return Err(ApiError::BadRequest(
                    "a branch name cannot start with '-'".to_string(),
                ));
            }
            Ok((
                format!("Review changes against {branch}"),
                json!({ "type": "baseBranch", "branch": branch }),
            ))
        }
        "commit" => {
            let sha = text("sha");
            if !(7..=40).contains(&sha.len()) || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(ApiError::BadRequest(
                    "a commit is named by 7 to 40 hex characters".to_string(),
                ));
            }
            Ok((
                format!("Review commit {}", &sha[..7]),
                json!({ "type": "commit", "sha": sha }),
            ))
        }
        _ => Err(ApiError::BadRequest(
            "the review target must be uncommittedChanges, baseBranch or commit".to_string(),
        )),
    }
}

/// Adds a turn that is not a plain message (a review, a compaction, or a steer note) to a chat. A
/// queued one runs in its place in the chat's order.
pub(super) async fn enqueue_special(
    state: &AppState,
    thread_id: Uuid,
    user_id: Uuid,
    input: &str,
    kind: &str,
    target: Option<String>,
    status: &str,
) -> Result<(StatusCode, Json<TurnView>), ApiError> {
    let mut tx = crate::ratelimit::begin(state, user_id).await?;
    let archived_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT archived_at FROM threads WHERE id = $1 FOR UPDATE")
            .bind(thread_id)
            .fetch_one(&mut *tx)
            .await?;
    if archived_at.is_some() {
        return Err(ApiError::Conflict("thread is archived".to_string()));
    }
    let seq: i32 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns WHERE thread_id = $1")
            .bind(thread_id)
            .fetch_one(&mut *tx)
            .await?;
    let turn = sqlx::query_as::<_, TurnView>(
        "INSERT INTO turns (thread_id, seq, input, created_by, kind, target, status, completed_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $7 = 'completed' THEN now() END)
         RETURNING id, thread_id, seq, status, input, error, codex_turn_id, model, effort, reply, feedback, attachment_ids, created_by, created_at, completed_at",
    )
    .bind(thread_id)
    .bind(seq)
    .bind(input)
    .bind(user_id)
    .bind(kind)
    .bind(target)
    .bind(status)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE threads SET last_activity_at = now(), updated_at = now() WHERE id = $1")
        .bind(thread_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if status == "queued" {
        crate::runtime::executor::spawn_drain(state.clone(), thread_id);
    }
    Ok((StatusCode::CREATED, Json(turn)))
}

/// Starts a code review of the chat's working copy, a branch's changes, or a commit. It runs as a turn
/// of the chat, through app-server's review.
pub(super) async fn start_review(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<ReviewRequest>,
) -> Result<(StatusCode, Json<TurnView>), ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let (label, target) = review_target(&req.target)?;
    enqueue_special(
        &state,
        id,
        user.id,
        &label,
        "review",
        Some(target.to_string()),
        "queued",
    )
    .await
}

/// Compacts the chat's history with app-server, so long chats keep room to work.
pub(super) async fn start_compact(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<TurnView>), ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    enqueue_special(
        &state,
        id,
        user.id,
        "Compact the conversation",
        "compact",
        None,
        "queued",
    )
    .await
}

/// Adds a note to the turn that is running in the chat, as app-server's steer. The note is kept in the
/// chat, after the turn it was added to.
pub(super) async fn steer_turn(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SteerRequest>,
) -> Result<(StatusCode, Json<TurnView>), ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let text = req.input.trim();
    validate::length("input", text, 1, 100_000)?;
    crate::runtime::executor::steer(&state, id, text)
        .await
        .map_err(ApiError::Conflict)?;
    enqueue_special(&state, id, user.id, text, "steer", None, "completed").await
}

/// Asks app-server to stop a running turn. The turn finishes as `interrupted` once
/// app-server reports it, so this returns before the turn has ended.
pub(super) async fn interrupt_turn(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let row: (Uuid, String) = sqlx::query_as(
        "SELECT th.workspace_id, t.status FROM turns t JOIN threads th ON th.id = t.thread_id WHERE t.id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    require_role(&state.pool, row.0, user.id, Role::Member).await?;
    if row.1 != "running" {
        return Err(ApiError::Conflict(
            "only a running turn can be interrupted".to_string(),
        ));
    }
    crate::runtime::executor::interrupt(&state, id)
        .await
        .map_err(|err| ApiError::Conflict(err.to_string()))?;
    Ok(StatusCode::ACCEPTED)
}

/// Rewinds a chat to before a finished turn, through codex's thread/revert. The turn and every turn after it are
/// kept in the history, marked as reverted. Whether files changed by those turns come back is codex's to do,
/// and is not checked here. Members can do this; each revert is recorded in the audit log.
pub(super) async fn revert_turn(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let row: Option<(
        Uuid,
        Uuid,
        i32,
        String,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<String>,
        Option<Uuid>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT t.thread_id, th.workspace_id, t.seq, t.status, t.codex_turn_id, t.reverted_at,
                th.codex_thread_id, th.environment_id, e.endpoint
           FROM turns t
           JOIN threads th ON th.id = t.thread_id
           LEFT JOIN environments e ON e.id = th.environment_id
          WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((
        thread_id,
        workspace_id,
        seq,
        status,
        codex_turn_id,
        reverted_at,
        codex_thread_id,
        environment_id,
        endpoint,
    )) = row
    else {
        return Err(ApiError::NotFound);
    };
    require_role(&state.pool, workspace_id, user.id, Role::Member).await?;
    if !matches!(status.as_str(), "completed" | "failed" | "interrupted") {
        return Err(ApiError::Conflict(
            "only a finished turn can be reverted".to_string(),
        ));
    }
    if reverted_at.is_some() {
        return Err(ApiError::Conflict(
            "this turn was already reverted".to_string(),
        ));
    }
    let (Some(codex_turn_id), Some(codex_thread_id), Some(environment_id)) =
        (codex_turn_id, codex_thread_id, environment_id)
    else {
        return Err(ApiError::Conflict(
            "this turn has no codex history to rewind to".to_string(),
        ));
    };
    let busy: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id = $1 AND status IN ('running', 'queued'))")
        .bind(thread_id)
        .fetch_one(&state.pool)
        .await?;
    if busy {
        return Err(ApiError::Conflict(
            "wait for the running turn to finish before reverting".to_string(),
        ));
    }
    let lease = state
        .runtime
        .lease(environment_id, endpoint.as_deref())
        .await
        .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    lease
        .request(
            "thread/revert",
            json!({ "threadId": codex_thread_id, "beforeTurnId": codex_turn_id }),
        )
        .await
        .map_err(|err| ApiError::BadRequest(format!("could not revert the chat: {err}")))?;
    let marked = sqlx::query("UPDATE turns SET reverted_at = now() WHERE thread_id = $1 AND seq >= $2 AND reverted_at IS NULL")
        .bind(thread_id)
        .bind(seq)
        .execute(&state.pool)
        .await?
        .rows_affected();
    audit::record(
        &state.pool,
        workspace_id,
        user.id,
        "turn.revert",
        "thread",
        thread_id,
        json!({ "turn": id, "turns": marked }),
    )
    .await?;
    state.runtime.hub().notify_thread(thread_id, "reverted");
    Ok(StatusCode::NO_CONTENT)
}
