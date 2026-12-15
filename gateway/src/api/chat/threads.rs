use super::*;
pub(super) async fn list_threads(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<ListThreadsQuery>,
) -> Result<Json<Vec<ThreadView>>, ApiError> {
    require_role(&state.pool, id, user.id, Role::Member).await?;
    let (limit, offset) = validate::page(query.limit, query.offset)?;
    let sql = format!(
        "SELECT {COLUMNS} FROM threads
         WHERE workspace_id = $1
           AND ($2::bool IS NULL OR (archived_at IS NOT NULL) = $2)
         ORDER BY last_activity_at DESC, id
         LIMIT $3 OFFSET $4"
    );
    let rows = sqlx::query_as::<_, ThreadView>(&sql)
        .bind(id)
        .bind(query.archived)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(rows))
}

pub(super) async fn create_thread(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<CreateThread>,
) -> Result<(StatusCode, Json<ThreadView>), ApiError> {
    require_role(&state.pool, id, user.id, Role::Member).await?;
    let title = req.title.unwrap_or_else(|| "Untitled".to_string());
    validate::length("title", &title, 1, 200)?;

    if let Some(env_id) = req.environment_id {
        let belongs: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM environments WHERE id = $1 AND workspace_id = $2)",
        )
        .bind(env_id)
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
        if !belongs {
            return Err(ApiError::BadRequest(
                "environment does not belong to this workspace".to_string(),
            ));
        }
        if req.repo_id.is_some() || crate::models::enabled() {
            let pooled: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM environments WHERE id=$1 AND endpoint='worker://pool')",
            )
            .bind(env_id)
            .fetch_one(&state.pool)
            .await?;
            if pooled {
                return Err(ApiError::BadRequest(
                    "Use a dedicated environment for linked repositories or managed models".into(),
                ));
            }
        }
    }

    if let Some(project_id) = req.project_id {
        let in_workspace: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND workspace_id = $2)",
        )
        .bind(project_id)
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
        if !in_workspace {
            return Err(ApiError::BadRequest(
                "project does not belong to this workspace".to_string(),
            ));
        }
    }

    if let Some(repo_id) = req.repo_id {
        let in_workspace: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM code_repos WHERE id = $1 AND workspace_id = $2 AND ready)",
        )
        .bind(repo_id)
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
        if !in_workspace {
            return Err(ApiError::BadRequest(
                "this repository does not belong to the workspace, or is not ready yet".to_string(),
            ));
        }
    }

    let new_id = Uuid::new_v4();
    let work_branch = req.repo_id.map(|_| crate::code::branch_for(new_id));
    let mut tx = state.pool.begin().await?;
    let thread_id: Uuid = sqlx::query_scalar(
        "INSERT INTO threads (id, workspace_id, environment_id, project_id, created_by, title, repo_id, work_branch)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(new_id)
    .bind(id)
    .bind(req.environment_id)
    .bind(req.project_id)
    .bind(user.id)
    .bind(&title)
    .bind(req.repo_id)
    .bind(work_branch)
    .fetch_one(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        id,
        user.id,
        "thread.created",
        "thread",
        thread_id,
        json!({ "title": title }),
    )
    .await?;
    tx.commit().await?;
    state
        .runtime
        .hub()
        .notify_workspace(id, thread_id, "created");

    Ok((
        StatusCode::CREATED,
        Json(load_thread(&state.pool, thread_id).await?),
    ))
}

pub(super) async fn get_thread(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Json<ThreadView>, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    Ok(Json(load_thread(&state.pool, id).await?))
}

pub(super) async fn update_thread(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateThread>,
) -> Result<Json<ThreadView>, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    ensure_can_modify(&state.pool, &access, &user).await?;
    if let Some(title) = &req.title {
        validate::length("title", title, 1, 200)?;
    }

    let (set_project, project_id) = match req.project_id {
        None => (false, None),
        Some(None) => (true, None),
        Some(Some(project)) => {
            let in_workspace: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND workspace_id = $2)",
            )
            .bind(project)
            .bind(access.workspace_id)
            .fetch_one(&state.pool)
            .await?;
            if !in_workspace {
                return Err(ApiError::BadRequest(
                    "project does not belong to this workspace".to_string(),
                ));
            }
            (true, Some(project))
        }
    };
    sqlx::query(
        "UPDATE threads
         SET title = COALESCE($2, title),
             archived_at = CASE
                 WHEN $3::bool IS NULL THEN archived_at
                 WHEN $3::bool THEN COALESCE(archived_at, now())
                 ELSE NULL
             END,
             project_id = CASE WHEN $4 THEN $5 ELSE project_id END,
             updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(req.title.as_deref())
    .bind(req.archived)
    .bind(set_project)
    .bind(project_id)
    .execute(&state.pool)
    .await?;
    let hub = state.runtime.hub();
    let changes = [
        (req.title.is_some(), "title"),
        (req.archived.is_some(), "archived"),
        (set_project, "project"),
    ];
    for (changed, change) in changes {
        if changed {
            hub.notify_thread(id, change);
            hub.notify_workspace(access.workspace_id, id, change);
        }
    }
    Ok(Json(load_thread(&state.pool, id).await?))
}

pub(super) async fn delete_thread(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    ensure_can_modify(&state.pool, &access, &user).await?;

    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM threads WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        access.workspace_id,
        user.id,
        "thread.deleted",
        "thread",
        id,
        json!({}),
    )
    .await?;
    tx.commit().await?;

    state.runtime.hub().notify_thread(id, "deleted");
    state
        .runtime
        .hub()
        .notify_workspace(access.workspace_id, id, "deleted");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ForkRequest {
    turn_id: Uuid,
}

/// Starts a new chat from a finished reply of this one. The history up to and including that reply is
/// copied, and app-server forks its own thread at the same turn so the new chat carries on from there.
pub(super) async fn fork_thread(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<ForkRequest>,
) -> Result<(StatusCode, Json<ThreadView>), ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    let (title, environment_id, codex_thread_id, project_id, repo_id): (
        String,
        Option<Uuid>,
        Option<String>,
        Option<Uuid>,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT title, environment_id, codex_thread_id, project_id, repo_id FROM threads WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    if repo_id.is_some() {
        return Err(ApiError::BadRequest(
            "a code session cannot be forked yet".to_string(),
        ));
    }
    let (seq, status, codex_turn_id): (i32, String, Option<String>) = sqlx::query_as(
        "SELECT seq, status, codex_turn_id FROM turns WHERE id = $1 AND thread_id = $2",
    )
    .bind(req.turn_id)
    .bind(id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    if status != "completed" {
        return Err(ApiError::Conflict(
            "only a finished reply can be forked from".to_string(),
        ));
    }
    let (Some(codex_turn_id), Some(codex_thread_id), Some(environment_id)) =
        (codex_turn_id, codex_thread_id, environment_id)
    else {
        return Err(ApiError::Conflict(
            "this chat has nothing to fork from yet".to_string(),
        ));
    };
    let endpoint: Option<String> =
        sqlx::query_scalar("SELECT endpoint FROM environments WHERE id = $1")
            .bind(environment_id)
            .fetch_one(&state.pool)
            .await?;
    let forked = crate::runtime::executor::fork_codex_thread(
        &state,
        environment_id,
        endpoint.as_deref(),
        &codex_thread_id,
        &codex_turn_id,
    )
    .await
    .map_err(ApiError::Conflict)?;

    let mut tx = state.pool.begin().await?;
    let new_title: String = format!("{} (fork)", title.chars().take(190).collect::<String>());
    let new_id: Uuid = sqlx::query_scalar(
        "INSERT INTO threads (workspace_id, environment_id, created_by, title, project_id, codex_thread_id)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(access.workspace_id)
    .bind(environment_id)
    .bind(user.id)
    .bind(&new_title)
    .bind(project_id)
    .bind(&forked)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO turns (thread_id, seq, input, reply, status, kind, target, created_by, completed_at, model, effort, attachment_ids)
         SELECT $1, ROW_NUMBER() OVER (ORDER BY seq), input, reply, status, kind, target, created_by, completed_at, model, effort, attachment_ids
         FROM turns
         WHERE thread_id = $2 AND seq <= $3 AND status IN ('completed', 'failed', 'interrupted') AND reverted_at IS NULL",
    )
    .bind(new_id)
    .bind(id)
    .bind(seq)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    state
        .runtime
        .hub()
        .notify_workspace(access.workspace_id, new_id, "created");
    Ok((
        StatusCode::CREATED,
        Json(load_thread(&state.pool, new_id).await?),
    ))
}
