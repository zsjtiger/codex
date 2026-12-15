use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    audit,
    auth::CurrentUser,
    authz::{Role, require_role},
    error::ApiError,
    state::AppState,
    validate,
};

/// Largest attachment accepted, in bytes.
pub const MAX_ATTACHMENT_BYTES: i64 = 50 * 1024 * 1024;

#[derive(Serialize, FromRow)]
pub struct AttachmentView {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub thread_id: Option<Uuid>,
    pub uploaded_by: Option<Uuid>,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub sha256: Option<String>,
    /// Key of the stored bytes in the attachment store.
    pub storage_key: String,
    /// True once the bytes have been uploaded to `/content`.
    pub uploaded: bool,
    pub created_at: DateTime<Utc>,
    /// Bytes of text read from the file, for project files. `None` when no text was read.
    pub read_bytes: Option<i32>,
}

#[derive(Deserialize)]
pub struct CreateAttachment {
    filename: String,
    content_type: String,
    size_bytes: i64,
    sha256: Option<String>,
    thread_id: Option<Uuid>,
    project_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct ListAttachmentsQuery {
    thread_id: Option<Uuid>,
    project_id: Option<Uuid>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/workspaces/{id}/attachments", get(list).post(create))
        .route("/attachments/{id}", axum::routing::delete(delete))
        .route(
            "/attachments/{id}/content",
            put(upload)
                .get(download)
                .layer(DefaultBodyLimit::max(MAX_ATTACHMENT_BYTES as usize)),
        )
        .route("/attachments/{id}/preview", get(preview))
        .route("/workspaces/{id}/project-files/search", get(search_project_files))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
}

#[derive(Serialize)]
pub struct ProjectFileHit {
    pub id: Uuid,
    pub filename: String,
    pub project_id: Uuid,
    pub project_name: String,
    /// The text around the first match, or `None` when only the file name matched.
    pub snippet: Option<String>,
}

/// Reads the text of project files uploaded before text was kept, so they can be searched. Files
/// with no readable text are marked with an empty text so they are not read again.
async fn fill_missing_text(state: &AppState, workspace_id: Uuid) -> Result<(), ApiError> {
    let missing: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, filename, content_type, storage_key FROM attachments
         WHERE workspace_id = $1 AND uploaded AND project_id IS NOT NULL AND extracted_text IS NULL
         LIMIT 20",
    )
    .bind(workspace_id)
    .fetch_all(&state.pool)
    .await?;
    for (file_id, filename, content_type, key) in missing {
        let text = match state.storage.get(&key).await {
            Ok(bytes) => crate::extract::extract(&filename, &content_type, &bytes).await.unwrap_or_default(),
            Err(_) => continue,
        };
        sqlx::query("UPDATE attachments SET extracted_text = $2 WHERE id = $1")
            .bind(file_id)
            .bind(text)
            .execute(&state.pool)
            .await?;
    }
    Ok(())
}

/// Finds project files whose name or text contains the query, ignoring case.
async fn search_project_files(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Vec<ProjectFileHit>>, ApiError> {
    require_role(&state.pool, id, user.id, Role::Member).await?;
    let term = query.q.trim();
    if term.chars().count() < 2 {
        return Ok(Json(Vec::new()));
    }
    if term.chars().count() > 200 {
        return Err(ApiError::BadRequest("the search text is too long".to_string()));
    }
    // Escape the LIKE wildcards so the search text is matched literally.
    let escaped = term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let pattern = format!("%{escaped}%");
    fill_missing_text(&state, id).await?;
    let rows: Vec<(Uuid, String, Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT a.id, a.filename, a.project_id, p.name, a.extracted_text
         FROM attachments a JOIN projects p ON p.id = a.project_id
         WHERE a.workspace_id = $1 AND a.uploaded AND a.project_id IS NOT NULL
           AND (a.filename ILIKE $2 OR a.extracted_text ILIKE $2)
         ORDER BY a.created_at DESC
         LIMIT 20",
    )
    .bind(id)
    .bind(&pattern)
    .fetch_all(&state.pool)
    .await?;
    let hits = rows
        .into_iter()
        .map(|(file_id, filename, project_id, project_name, text)| ProjectFileHit {
            id: file_id,
            filename,
            project_id,
            project_name,
            snippet: text.as_deref().and_then(|t| crate::extract::snippet(t, term)),
        })
        .collect();
    Ok(Json(hits))
}

/// Office formats LibreOffice can convert to PDF for the side preview.
const OFFICE_EXTENSIONS: &[&str] = &["pptx", "docx", "xlsx"];

/// Shows an Office document as PDF. Converted on each request with LibreOffice; the
/// original bytes are never changed.
async fn preview(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let (workspace_id, storage_key, filename, uploaded): (Uuid, String, String, bool) = sqlx::query_as(
        "SELECT workspace_id, storage_key, filename, uploaded FROM attachments WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    require_role(&state.pool, workspace_id, user.id, Role::Member).await?;
    let ext = filename.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !uploaded || !OFFICE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(ApiError::NotFound);
    }
    let bytes = state.storage.get(&storage_key).await.map_err(|err| {
        tracing::error!(%err, "could not read attachment");
        ApiError::Internal
    })?;
    let pdf = convert_to_pdf(&ext, bytes).await.map_err(|err| {
        tracing::error!(%err, "could not convert attachment for preview");
        ApiError::Internal
    })?;
    Ok(([(header::CONTENT_TYPE, "application/pdf")], pdf).into_response())
}

/// Runs LibreOffice in a fresh folder with its own profile. The input name is fixed, so
/// the uploaded filename never reaches the command line.
async fn convert_to_pdf(ext: &str, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir().join("codex-previews").join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let input = dir.join(format!("document.{ext}"));
    let result = async {
        std::fs::write(&input, &bytes).map_err(|err| err.to_string())?;
        let run = tokio::process::Command::new("soffice")
            .arg(format!("-env:UserInstallation=file://{}/profile", dir.display()))
            .args(["--headless", "--convert-to", "pdf", "--outdir"])
            .arg(&dir)
            .arg(&input)
            .output();
        let output = tokio::time::timeout(std::time::Duration::from_secs(120), run)
            .await
            .map_err(|_| "conversion timed out".to_string())?
            .map_err(|err| format!("could not start soffice: {err}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        std::fs::read(dir.join("document.pdf")).map_err(|err| err.to_string())
    }
    .await;
    let _ = std::fs::remove_dir_all(&dir);
    result
}

pub(crate) const COLUMNS: &str = "id, workspace_id, thread_id, uploaded_by, filename, content_type, size_bytes, \
                       sha256, storage_key, uploaded, created_at, octet_length(extracted_text) AS read_bytes";

async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<CreateAttachment>,
) -> Result<(StatusCode, Json<AttachmentView>), ApiError> {
    require_role(&state.pool, id, user.id, Role::Member).await?;
    validate::length("filename", &req.filename, 1, 255)?;
    validate::length("content_type", &req.content_type, 3, 255)?;
    if !req.content_type.contains('/') {
        return Err(ApiError::BadRequest(
            "content_type must contain '/'".to_string(),
        ));
    }
    if !(0..=MAX_ATTACHMENT_BYTES).contains(&req.size_bytes) {
        return Err(ApiError::BadRequest(format!(
            "size_bytes must be between 0 and {MAX_ATTACHMENT_BYTES}"
        )));
    }
    if let Some(sha) = &req.sha256 {
        validate::sha256(sha)?;
    }
    if let Some(thread_id) = req.thread_id {
        let in_workspace: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM threads WHERE id = $1 AND workspace_id = $2)",
        )
        .bind(thread_id)
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
        if !in_workspace {
            return Err(ApiError::BadRequest(
                "thread does not belong to this workspace".to_string(),
            ));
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

    let attachment_id = Uuid::new_v4();
    let storage_key = format!("workspaces/{id}/attachments/{attachment_id}");
    let sql = format!(
        "INSERT INTO attachments (id, workspace_id, thread_id, project_id, uploaded_by, filename, content_type, size_bytes, sha256, storage_key)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING {COLUMNS}"
    );

    let mut tx = state.pool.begin().await?;
    let view = sqlx::query_as::<_, AttachmentView>(&sql)
        .bind(attachment_id)
        .bind(id)
        .bind(req.thread_id)
        .bind(req.project_id)
        .bind(user.id)
        .bind(&req.filename)
        .bind(&req.content_type)
        .bind(req.size_bytes)
        .bind(req.sha256.as_deref())
        .bind(&storage_key)
        .fetch_one(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        id,
        user.id,
        "attachment.created",
        "attachment",
        attachment_id,
        json!({ "filename": req.filename, "size_bytes": req.size_bytes }),
    )
    .await?;
    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(view)))
}

async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<ListAttachmentsQuery>,
) -> Result<Json<Vec<AttachmentView>>, ApiError> {
    require_role(&state.pool, id, user.id, Role::Member).await?;
    let sql = format!(
        "SELECT {COLUMNS} FROM attachments
         WHERE workspace_id = $1
           AND ($2::uuid IS NULL OR thread_id = $2)
           AND ($3::uuid IS NULL OR project_id = $3)
         ORDER BY created_at DESC
         LIMIT 500"
    );
    let rows = sqlx::query_as::<_, AttachmentView>(&sql)
        .bind(id)
        .bind(query.thread_id)
        .bind(query.project_id)
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(rows))
}

/// The uploader can delete their own file; admins can delete any file.
async fn delete(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let (workspace_id, uploaded_by, storage_key): (Uuid, Option<Uuid>, String) = sqlx::query_as(
        "SELECT workspace_id, uploaded_by, storage_key FROM attachments WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    let role = require_role(&state.pool, workspace_id, user.id, Role::Member).await?;
    if uploaded_by != Some(user.id) && role < Role::Admin {
        return Err(ApiError::Forbidden);
    }

    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        workspace_id,
        user.id,
        "attachment.deleted",
        "attachment",
        id,
        json!({}),
    )
    .await?;
    tx.commit().await?;

    // The row is gone, so the bytes are unreachable even if this fails. Log it for cleanup.
    if let Err(err) = state.storage.delete(&storage_key).await {
        tracing::warn!(%err, %storage_key, "could not delete attachment bytes");
    }

    Ok(StatusCode::NO_CONTENT)
}

/// Stores the bytes for an attachment created with metadata. Only the uploader can upload,
/// once, and the size and optional SHA-256 must match the metadata.
async fn upload(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let (workspace_id, uploaded_by, size_bytes, storage_key, sha256, uploaded, filename, content_type, project_id): (
        Uuid,
        Option<Uuid>,
        i64,
        String,
        Option<String>,
        bool,
        String,
        String,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT workspace_id, uploaded_by, size_bytes, storage_key, sha256, uploaded, filename, content_type, project_id FROM attachments WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;
    require_role(&state.pool, workspace_id, user.id, Role::Member).await?;
    if uploaded_by != Some(user.id) {
        return Err(ApiError::Forbidden);
    }
    if uploaded {
        return Err(ApiError::Conflict(
            "attachment already uploaded".to_string(),
        ));
    }
    if body.len() as i64 != size_bytes {
        return Err(ApiError::BadRequest(format!(
            "body must be {size_bytes} bytes"
        )));
    }
    if let Some(expected) = sha256 {
        let actual = hex::encode(Sha256::digest(&body));
        if actual != expected {
            return Err(ApiError::BadRequest(
                "body does not match the declared sha256".to_string(),
            ));
        }
    }

    // Project files keep their text so chats can read it and search can find it.
    let text = if project_id.is_some() {
        crate::extract::extract(&filename, &content_type, &body).await
    } else {
        None
    };
    let mut tx = reserve_storage(&state, user.id, size_bytes).await?;
    let changed = sqlx::query("UPDATE attachments SET uploaded=true, extracted_text=$2 WHERE id=$1 AND NOT uploaded")
        .bind(id)
        .bind(text)
        .execute(&mut *tx)
        .await?;
    if changed.rows_affected() != 1 {
        return Err(ApiError::Conflict("attachment no longer pending".into()));
    }
    state.storage.put(&storage_key, body).await.map_err(|err| {
        tracing::error!(%err, "could not store attachment");
        ApiError::Internal
    })?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Returns the stored bytes to workspace members.
async fn download(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let (workspace_id, storage_key, content_type, filename, uploaded): (Uuid, String, String, String, bool) =
        sqlx::query_as(
            "SELECT workspace_id, storage_key, content_type, filename, uploaded FROM attachments WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
    require_role(&state.pool, workspace_id, user.id, Role::Member).await?;
    if !uploaded {
        return Err(ApiError::NotFound);
    }
    let bytes = state.storage.get(&storage_key).await.map_err(|err| {
        tracing::error!(%err, "could not read attachment");
        ApiError::Internal
    })?;
    // Quotes and control characters would break the header, so drop them from the name.
    let safe_name: String = filename
        .chars()
        .filter(|c| *c != '"' && *c != '\\' && !c.is_control())
        .collect();
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{safe_name}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

// Serialize uploads and saved chats across all workspaces for this account.
pub(super) async fn reserve_storage(
    state: &AppState,
    user: Uuid,
    bytes: i64,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    let mut tx = state.pool.begin().await?;
    let limit: Option<i32> = sqlx::query_scalar(
        "SELECT coalesce(u.storage_mib,p.storage_mib) FROM users u
         LEFT JOIN account_plans p ON p.id=u.plan_id WHERE u.id=$1 FOR NO KEY UPDATE OF u",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(mib) = limit {
        let used: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(size_bytes),0)::bigint FROM attachments WHERE uploaded_by=$1 AND uploaded",
        )
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
        if mib == 0 || bytes > i64::from(mib) * 1_048_576 - used {
            return Err(ApiError::Conflict("Account attachment storage quota exceeded".into()));
        }
    }
    Ok(tx)
}
