use crate::error::ApiError;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;
use uuid::Uuid;
/// An attachment as shown in the conversation.
#[derive(Clone, Serialize, FromRow)]
pub struct AttachmentRef {
    pub id: Uuid,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
}

#[derive(Serialize, FromRow)]
pub struct TurnView {
    /// Attachments sent with the turn, for display. Filled in when the turn list is read.
    #[sqlx(skip)]
    pub attachments: Vec<AttachmentRef>,
    /// Ids of the attachments; kept internally and not returned.
    #[serde(skip)]
    #[sqlx(default)]
    pub attachment_ids: Vec<Uuid>,
    /// Files the agent produced for the turn; shown after the attachments sent with it.
    #[serde(skip)]
    #[sqlx(default)]
    pub output_attachment_ids: Vec<Uuid>,
    pub id: Uuid,
    pub thread_id: Uuid,
    pub seq: i32,
    pub status: String,
    pub input: String,
    pub error: Option<String>,
    /// Turn id assigned by codex app-server; set once the turn starts running.
    pub codex_turn_id: Option<String>,
    /// Model requested for this turn, if one was chosen.
    pub model: Option<String>,
    /// Reasoning effort requested for this turn, if one was chosen.
    pub effort: Option<String>,
    /// The assistant's reply text, saved when the turn's messages complete.
    #[sqlx(default)]
    pub reply: Option<String>,
    /// The user's rating of the reply: "up", "down", or unset.
    #[sqlx(default)]
    pub feedback: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    /// When codex was rewound to before this turn. Set on the turn reverted and every turn after it.
    #[sqlx(default)]
    pub reverted_at: Option<DateTime<Utc>>,
}

pub const TURN_COLUMNS: &str = "id, thread_id, seq, status, input, error, codex_turn_id, model, effort, reply, feedback, attachment_ids, output_attachment_ids, created_by, created_at, completed_at, reverted_at";

pub struct NewTurn<'a> {
    pub input: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub user_id: Uuid,
    pub skills: &'a [Uuid],
    pub attachments: &'a [Uuid],
}

pub async fn insert(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: Uuid,
    row: NewTurn<'_>,
) -> Result<TurnView, ApiError> {
    // Lock the thread so concurrent turns get distinct sequence numbers.
    let archived_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT archived_at FROM threads WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    if archived_at.is_some() {
        return Err(ApiError::Conflict("thread is archived".to_string()));
    }

    let seq: i32 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM turns WHERE thread_id = $1")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
    let turn = sqlx::query_as::<_, TurnView>(
        "INSERT INTO turns (thread_id, seq, input, model, effort, created_by, skill_ids, attachment_ids)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, thread_id, seq, status, input, error, codex_turn_id, model, effort, reply, feedback, attachment_ids, created_by, created_at, completed_at",
    )
    .bind(id)
    .bind(seq)
    .bind(row.input)
    .bind(row.model)
    .bind(row.effort)
    .bind(row.user_id)
    .bind(row.skills)
    .bind(row.attachments)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("UPDATE threads SET last_activity_at = now(), updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(turn)
}

#[derive(FromRow)]
pub struct TurnRow {
    pub thread_id: Uuid,
    pub workspace_id: Uuid,
    pub created_by: Option<Uuid>,
    pub input: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub codex_thread_id: Option<String>,
    pub environment_id: Option<Uuid>,
    pub endpoint: Option<String>,
    pub skill_ids: Vec<Uuid>,
    pub repo_id: Option<Uuid>,
    pub kind: String,
    pub target: Option<String>,
}

pub async fn load_for_execution(
    pool: &sqlx::PgPool,
    turn_id: Uuid,
) -> Result<TurnRow, sqlx::Error> {
    sqlx::query_as(
        "SELECT th.id AS thread_id, th.workspace_id, t.created_by, t.input, t.model, t.effort, th.codex_thread_id, th.environment_id, e.endpoint, t.skill_ids, th.repo_id, t.kind, t.target
         FROM turns t
         JOIN threads th ON th.id = t.thread_id
         LEFT JOIN environments e ON e.id = th.environment_id
         WHERE t.id = $1",
    )
    .bind(turn_id)
    .fetch_one(pool)
    .await
}

/// Claim the oldest local turn while respecting pause and cancellation.
pub async fn claim_local(
    owner: Uuid,
    pool: &sqlx::PgPool,
    thread_id: Uuid,
) -> Result<Option<(Uuid, bool)>, sqlx::Error> {
    sqlx::query_as(
            "UPDATE turns t SET dispatch_started_at=clock_timestamp(),
               gateway_id=$2,lease_until=clock_timestamp()+interval '90 seconds'
             FROM threads th LEFT JOIN environments e ON e.id=th.environment_id
             WHERE th.id=$1 AND t.thread_id=th.id AND t.status='queued'
               AND t.dispatch_started_at IS NULL AND NOT coalesce(e.dispatch_paused,false)
               AND e.endpoint IS DISTINCT FROM 'worker://pool'
               AND t.id=(SELECT id FROM turns WHERE thread_id=$1 AND status IN ('queued','running') ORDER BY seq LIMIT 1)
             RETURNING t.id,coalesce(e.turn_read_only,false)",
        )
        .bind(thread_id).bind(owner)
        .fetch_optional(pool)
        .await
}
