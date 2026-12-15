use super::*;
#[derive(Deserialize)]
pub struct SummarizeRequest {
    /// The completed reply to summarize.
    turn_id: Uuid,
}

/// Asks the model for a document summarizing a completed reply. The new turn's reply is saved as a
/// document of the chat when it completes.
pub(super) async fn summarize(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SummarizeRequest>,
) -> Result<(StatusCode, Json<TurnView>), ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let reply: Option<String> = sqlx::query_scalar(
        "SELECT reply FROM turns WHERE id = $1 AND thread_id = $2 AND status = 'completed'",
    )
    .bind(req.turn_id)
    .bind(id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    let reply = reply
        .ok_or_else(|| ApiError::Conflict("that reply has no text to summarize".to_string()))?;
    // The source is cut so the request stays within the input limit.
    let source: String = reply.chars().take(40_000).collect();
    let input = format!(
        "请把下面的回答整理成一份结构清楚的文档：Markdown 格式，第一行是一级标题，只输出文档本身。\n\n---\n\n{source}"
    );

    let mut tx = crate::ratelimit::begin(&state, user.id).await?;
    let archived_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT archived_at FROM threads WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if archived_at.is_some() {
        return Err(ApiError::Conflict("thread is archived".to_string()));
    }
    let seq: i32 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns WHERE thread_id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let turn = sqlx::query_as::<_, TurnView>(
        "INSERT INTO turns (thread_id, seq, input, created_by, save_as_document)
         VALUES ($1, $2, $3, $4, true)
         RETURNING id, thread_id, seq, status, input, error, codex_turn_id, model, effort, reply, feedback, attachment_ids, created_by, created_at, completed_at",
    )
    .bind(id)
    .bind(seq)
    .bind(&input)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE threads SET last_activity_at = now(), updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    crate::runtime::executor::spawn_drain(state.clone(), turn.thread_id);
    Ok((StatusCode::CREATED, Json(turn)))
}

#[derive(Serialize)]
pub struct WorkTurn {
    codex_turn_id: String,
    /// The finished commands and file changes of that turn, in the order they happened.
    items: Vec<serde_json::Value>,
}

/// The finished commands and file changes of a thread's code turns, grouped by turn.
pub(super) async fn list_work(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<WorkTurn>>, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT codex_turn_id, item FROM turn_work WHERE thread_id = $1 ORDER BY seq",
    )
    .bind(id)
    .fetch_all(&state.pool)
    .await?;
    let mut turns: Vec<WorkTurn> = Vec::new();
    for (codex_turn_id, item) in rows {
        match turns.last_mut() {
            Some(turn) if turn.codex_turn_id == codex_turn_id => turn.items.push(item),
            _ => turns.push(WorkTurn {
                codex_turn_id,
                items: vec![item],
            }),
        }
    }
    Ok(Json(turns))
}

#[derive(Serialize, FromRow)]
pub struct TurnDiff {
    /// The chat's turn, when it is still known to the gateway.
    turn_id: Option<Uuid>,
    seq: Option<i32>,
    input: Option<String>,
    codex_turn_id: String,
    /// The unified diff of everything the turn changed.
    diff: String,
}

/// The diffs of a code chat's turns, in the order the turns happened.
pub(super) async fn list_diffs(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<TurnDiff>>, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let rows = sqlx::query_as::<_, TurnDiff>(
        "SELECT t.id AS turn_id, t.seq, t.input, d.codex_turn_id, d.diff
           FROM turn_diffs d
           LEFT JOIN turns t ON t.thread_id = d.thread_id AND t.codex_turn_id = d.codex_turn_id
          WHERE d.thread_id = $1
          ORDER BY t.seq NULLS LAST, d.updated_at",
    )
    .bind(id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

pub(super) async fn list_turns(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<ListPageQuery>,
) -> Result<Json<Vec<TurnView>>, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let (limit, offset) = validate::page(query.limit, query.offset)?;
    let sql = format!(
        "SELECT {TURN_COLUMNS} FROM turns WHERE thread_id = $1 ORDER BY seq LIMIT $2 OFFSET $3"
    );
    let mut rows = sqlx::query_as::<_, TurnView>(&sql)
        .bind(id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?;
    let ids: Vec<Uuid> = rows
        .iter()
        .flat_map(|turn| {
            turn.attachment_ids
                .iter()
                .chain(&turn.output_attachment_ids)
                .copied()
        })
        .collect();
    if !ids.is_empty() {
        let found = sqlx::query_as::<_, AttachmentRef>(
            "SELECT id, filename, content_type, size_bytes FROM attachments WHERE id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&state.pool)
        .await?;
        for turn in &mut rows {
            turn.attachments = turn
                .attachment_ids
                .iter()
                .chain(&turn.output_attachment_ids)
                .filter_map(|aid| found.iter().find(|a| a.id == *aid).cloned())
                .collect();
        }
    }
    Ok(Json(rows))
}

/// Tool, search, and file actions Codex completed in the thread, oldest first.
pub(super) async fn list_tool_uses(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<ListPageQuery>,
) -> Result<Json<Vec<ToolUseView>>, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let (limit, offset) = validate::page(query.limit, query.offset)?;
    let rows = sqlx::query_as::<_, ToolUseView>(
        "SELECT id, item_id, kind, label, created_at FROM thread_tool_uses
         WHERE thread_id = $1 ORDER BY created_at, id LIMIT $2 OFFSET $3",
    )
    .bind(id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

/// Records a new turn as `queued`. Dispatch to codex app-server is a separate step.
pub(super) async fn create_turn(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<CreateTurn>,
) -> Result<(StatusCode, Json<TurnView>), ApiError> {
    let turn = chat::create_turn(&state, &user, id, req).await?;
    Ok((StatusCode::CREATED, Json(turn)))
}

#[derive(Deserialize)]
pub struct SetFeedback {
    rating: Option<String>,
}

/// Records whether a reply was helpful: "up" or "down". `null` clears the rating.
pub(super) async fn set_feedback(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SetFeedback>,
) -> Result<StatusCode, ApiError> {
    if !matches!(req.rating.as_deref(), None | Some("up") | Some("down")) {
        return Err(ApiError::BadRequest(
            "rating must be \"up\", \"down\", or null".to_string(),
        ));
    }
    let (workspace_id, thread_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT th.workspace_id, th.id FROM turns t JOIN threads th ON th.id = t.thread_id WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    require_role(&state.pool, workspace_id, user.id, Role::Member).await?;
    sqlx::query("UPDATE turns SET feedback = $2 WHERE id = $1")
        .bind(id)
        .bind(req.rating)
        .execute(&state.pool)
        .await?;
    state.runtime.hub().notify_thread(thread_id, "feedback");
    Ok(StatusCode::NO_CONTENT)
}
