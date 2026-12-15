use crate::{
    AppState,
    auth::CurrentUser,
    authz::{Role, require_role},
    error::ApiError,
    repositories::{
        threads::{ThreadAccess, thread_access},
        turns::{self, NewTurn, TurnView},
    },
    validate,
};
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;
/// Creators and admins can change a thread. Other members can read it and add turns.
pub async fn ensure_can_modify(
    pool: &PgPool,
    access: &ThreadAccess,
    user: &CurrentUser,
) -> Result<(), ApiError> {
    let role = require_role(pool, access.workspace_id, user.id, Role::Member).await?;
    if access.created_by == Some(user.id) || role >= Role::Admin {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

#[derive(Deserialize)]
pub struct CreateTurn {
    input: String,
    model: Option<String>,
    effort: Option<String>,
    /// Uploaded text attachments whose contents are added to the turn input.
    attachment_ids: Option<Vec<Uuid>>,
    /// Skills in this workspace to apply to this turn, chosen with "/name" in the composer.
    skill_ids: Option<Vec<Uuid>>,
}

/// Most skills one turn can apply.
const MAX_TURN_SKILLS: usize = 10;

/// Largest total size of text attachments included in one turn.
const MAX_INLINE_ATTACHMENT_BYTES: i64 = 200_000;

/// Appends each attached text file to the message. Only the uploader's own uploaded text
/// files are accepted, so a turn cannot read someone else's attachment.
async fn turn_input(
    state: &AppState,
    user: &CurrentUser,
    workspace_id: Uuid,
    input: &str,
    ids: &[Uuid],
) -> Result<String, ApiError> {
    if ids.is_empty() {
        return Ok(input.to_string());
    }
    let rows: Vec<(String, String, i64, String)> = sqlx::query_as(
        "SELECT filename, content_type, size_bytes, storage_key FROM attachments
         WHERE id = ANY($1) AND workspace_id = $2 AND uploaded_by = $3 AND uploaded
         ORDER BY created_at",
    )
    .bind(ids)
    .bind(workspace_id)
    .bind(user.id)
    .fetch_all(&state.pool)
    .await?;
    if rows.len() != ids.iter().collect::<std::collections::HashSet<_>>().len() {
        return Err(ApiError::BadRequest(
            "some attachments are missing, not uploaded, or not yours".to_string(),
        ));
    }
    let total: i64 = rows
        .iter()
        .filter(|row| is_text(&row.1))
        .map(|row| row.2)
        .sum();
    if total > MAX_INLINE_ATTACHMENT_BYTES {
        return Err(ApiError::BadRequest(format!(
            "attachments in one message can total at most {MAX_INLINE_ATTACHMENT_BYTES} bytes"
        )));
    }
    let mut text = input.to_string();
    for (filename, content_type, _, storage_key) in rows {
        if !is_text(&content_type) {
            // Binary files (PDF, Word, ...) are shown to the user but their contents are not
            // sent to the model.
            text.push_str(&format!(
                "\n\nAttached file: {filename} ({content_type}). Its contents are not included in this message."
            ));
            continue;
        }
        let bytes = state.storage.get(&storage_key).await.map_err(|err| {
            tracing::error!(%err, "could not read attachment for a turn");
            ApiError::Internal
        })?;
        let content = String::from_utf8(bytes)
            .map_err(|_| ApiError::BadRequest(format!("{filename} is not valid UTF-8 text")))?;
        text.push_str(&format!(
            "\n\nAttached file: {filename}\n```\n{content}\n```"
        ));
    }
    Ok(text)
}

/// Text-like attachments are inlined into the message for the model.
fn is_text(content_type: &str) -> bool {
    content_type.starts_with("text/") || content_type == "application/json"
}

pub async fn create_turn(
    state: &AppState,
    user: &CurrentUser,
    id: Uuid,
    req: CreateTurn,
) -> Result<TurnView, ApiError> {
    let access = thread_access(&state.pool, id).await?;
    require_role(&state.pool, access.workspace_id, user.id, Role::Member).await?;
    if access.created_by != Some(user.id)
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM threads th JOIN environments e ON e.id=th.environment_id
         WHERE th.id=$1 AND e.private_sandboxes)",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await?
    {
        return Err(ApiError::Forbidden);
    }
    validate::length("input", &req.input, 1, 100_000)?;
    let attachment_ids = req.attachment_ids.clone().unwrap_or_default();
    if attachment_ids.len() > 20 {
        return Err(ApiError::BadRequest(
            "a message can include at most 20 attachments".to_string(),
        ));
    }
    let input = turn_input(
        state,
        user,
        access.workspace_id,
        &req.input,
        &attachment_ids,
    )
    .await?;
    validate::length("input", &input, 1, 100_000)?;
    if let Some(model) = &req.model {
        validate::length("model", model, 1, 100)?;
        if crate::models::enabled()
            && !crate::services::models::available(&state.pool, user.id)
                .await?
                .contains(model)
        {
            return Err(ApiError::Forbidden);
        }
    }
    if let Some(effort) = &req.effort {
        validate::length("effort", effort, 1, 32)?;
    }
    let mut skill_ids = req.skill_ids.clone().unwrap_or_default();
    skill_ids.sort();
    skill_ids.dedup();
    if skill_ids.len() > MAX_TURN_SKILLS {
        return Err(ApiError::BadRequest(format!(
            "a turn can apply at most {MAX_TURN_SKILLS} skills"
        )));
    }
    if !skill_ids.is_empty() {
        let found: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM skills WHERE id = ANY($1) AND workspace_id = $2 AND kind = 'skill'",
        )
        .bind(&skill_ids)
        .bind(access.workspace_id)
        .fetch_one(&state.pool)
        .await?;
        if found != skill_ids.len() as i64 {
            return Err(ApiError::BadRequest(
                "some skills are not in this workspace".to_string(),
            ));
        }
    }
    let mut tx = crate::ratelimit::begin(state, user.id).await?;

    let turn = turns::insert(
        &mut tx,
        id,
        NewTurn {
            input: &input,
            model: req.model.as_deref(),
            effort: req.effort.as_deref(),
            user_id: user.id,
            skills: &skill_ids,
            attachments: &attachment_ids,
        },
    )
    .await?;
    tx.commit().await?;

    crate::runtime::executor::spawn_drain(state.clone(), turn.thread_id);
    Ok(turn)
}
