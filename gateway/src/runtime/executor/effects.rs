use super::*;
/// The title of a document made from a reply: its first heading, else its first line, cut short.
pub(crate) fn document_title(reply: &str) -> String {
    let lines: Vec<&str> = reply
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let heading = lines.iter().find(|line| line.starts_with('#'));
    let first = heading.or(lines.first()).copied().unwrap_or("");
    let text: String = first
        .trim_start_matches('#')
        .trim()
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect();
    let text = text.trim();
    if text.is_empty() {
        return "Document".to_string();
    }
    if text.chars().count() > 60 {
        format!("{}…", text.chars().take(57).collect::<String>())
    } else {
        text.to_string()
    }
}

/// A summary turn's reply becomes a document of its chat. The reply is the text the turn streamed,
/// taken from its events, because the hub stores the same text in the turn only a moment later.
pub(super) async fn save_summary_document(state: &AppState, turn_id: Uuid, reply: Option<&str>) {
    let saves: Option<bool> =
        match sqlx::query_scalar("SELECT save_as_document FROM turns WHERE id = $1")
            .bind(turn_id)
            .fetch_optional(&state.pool)
            .await
        {
            Ok(flag) => flag,
            Err(err) => {
                tracing::warn!(%err, "could not read a summary turn");
                return;
            }
        };
    let Some(reply) = reply.filter(|_| saves == Some(true)) else {
        return;
    };
    let saved = sqlx::query(
        "INSERT INTO artifacts (workspace_id, thread_id, title, kind, content, created_by)
         SELECT th.workspace_id, t.thread_id, $2, 'document', $3, t.created_by
         FROM turns t JOIN threads th ON th.id = t.thread_id WHERE t.id = $1",
    )
    .bind(turn_id)
    .bind(document_title(&reply))
    .bind(&reply)
    .execute(&state.pool)
    .await;
    if let Err(err) = saved {
        tracing::warn!(%err, "could not save the summary as a document");
    }
}

/// Commits and pushes what a finished code turn changed, to the session's own branch. A failure is
/// logged; it does not fail the turn, and the person can still commit from the chat.
pub(super) async fn auto_commit_turn(state: &AppState, turn: &TurnRow, repo_id: Uuid) {
    let Some(user_id) = turn.created_by else {
        return;
    };
    let result: Result<(String, String), crate::code::CodeError> = async {
        let (name, email) = crate::code::author(&state.pool, user_id).await?;
        let auth = crate::code::user_auth(&state.code, &state.pool, user_id).await?;
        let message = crate::code::auto_message(&turn.input);
        crate::code::commit_and_push(
            &state.code,
            &state.pool,
            repo_id,
            turn.thread_id,
            &message,
            &name,
            &email,
            auth,
        )
        .await
    }
    .await;
    match result {
        Ok((sha, branch)) => tracing::info!(%sha, %branch, "code turn committed"),
        Err(crate::code::CodeError::NothingToCommit) => {}
        Err(err) => tracing::warn!(%err, "code turn was not committed"),
    }
}
