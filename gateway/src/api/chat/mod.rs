use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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

use crate::{
    repositories::{
        threads::{COLUMNS, ThreadView, load_thread, thread_access},
        turns::{AttachmentRef, TURN_COLUMNS, TurnView},
    },
    services::chat::{self, CreateTurn, ensure_can_modify},
};
mod actions;
mod threads;
mod turns;
use actions::*;
use threads::*;
use turns::*;
#[derive(Deserialize)]
pub struct CreateThread {
    title: Option<String>,
    environment_id: Option<Uuid>,
    project_id: Option<Uuid>,
    /// A linked repository: the chat becomes a code session in its own checkout.
    repo_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct UpdateThread {
    title: Option<String>,
    /// `true` archives the thread, `false` restores it.
    archived: Option<bool>,
    /// Absent keeps the project, `null` removes it, a value moves the thread.
    #[serde(default, deserialize_with = "crate::serde_helpers::double_option")]
    project_id: Option<Option<Uuid>>,
}

#[derive(Deserialize)]
pub struct ListThreadsQuery {
    archived: Option<bool>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct ListPageQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Serialize, FromRow)]
pub struct ToolUseView {
    pub id: Uuid,
    pub item_id: String,
    pub kind: String,
    pub label: String,
    pub created_at: DateTime<Utc>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/workspaces/{id}/threads",
            get(list_threads).post(create_thread),
        )
        .route(
            "/threads/{id}",
            get(get_thread).patch(update_thread).delete(delete_thread),
        )
        .route("/threads/{id}/turns", get(list_turns).post(create_turn))
        .route("/threads/{id}/tool-uses", get(list_tool_uses))
        .route("/threads/{id}/work", get(list_work))
        .route("/threads/{id}/diffs", get(list_diffs))
        .route("/threads/{id}/summaries", post(summarize))
        .route("/turns/{id}/interrupt", post(interrupt_turn))
        .route("/threads/{id}/review", post(start_review))
        .route("/threads/{id}/compact", post(start_compact))
        .route("/threads/{id}/steer", post(steer_turn))
        .route("/threads/{id}/fork", post(fork_thread))
        .route("/turns/{id}/feedback", put(set_feedback))
        .route("/turns/{id}/revert", post(revert_turn))
}
