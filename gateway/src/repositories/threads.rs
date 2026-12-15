use crate::error::ApiError;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;
#[derive(Serialize, FromRow)]
pub struct ThreadView {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub environment_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub title: String,
    pub state: String,
    pub codex_thread_id: Option<String>,
    pub archived_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_activity_at: DateTime<Utc>,
    pub repo_id: Option<Uuid>,
    pub work_branch: Option<String>,
}

/// Only the fields needed for authorization.
#[derive(FromRow)]
pub struct ThreadAccess {
    pub workspace_id: Uuid,
    pub created_by: Option<Uuid>,
}

pub const COLUMNS: &str = "id, workspace_id, environment_id, project_id, created_by, title, state, codex_thread_id, \
                       archived_at, created_at, updated_at, last_activity_at, repo_id, work_branch";

pub async fn thread_access(pool: &PgPool, id: Uuid) -> Result<ThreadAccess, ApiError> {
    Ok(sqlx::query_as::<_, ThreadAccess>(
        "SELECT workspace_id, created_by FROM threads WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?)
}

pub async fn load_thread(pool: &PgPool, id: Uuid) -> Result<ThreadView, ApiError> {
    let sql = format!("SELECT {COLUMNS} FROM threads WHERE id = $1");
    Ok(sqlx::query_as::<_, ThreadView>(&sql)
        .bind(id)
        .fetch_one(pool)
        .await?)
}
