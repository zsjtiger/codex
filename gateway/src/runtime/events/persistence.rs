use super::*;
/// Stores the startup status codex reports for an MCP server as the workspace connector's status.
/// Unknown status values are ignored.
pub(super) async fn record_connector_status(pool: &PgPool, thread_id: Uuid, params: &Value) {
    let (Some(name), Some(status)) = (
        params.get("name").and_then(Value::as_str),
        params.get("status").and_then(Value::as_str),
    ) else {
        return;
    };
    if !matches!(status, "starting" | "ready" | "failed" | "cancelled") {
        return;
    }
    let error = params
        .get("error")
        .and_then(Value::as_str)
        .map(|e| truncate(e, 2000));
    let result = sqlx::query(
        "UPDATE connectors SET status = $3, status_error = $4, status_at = now()
         WHERE workspace_id = (SELECT workspace_id FROM threads WHERE id = $1) AND key = $2",
    )
    .bind(thread_id)
    .bind(name)
    .bind(status)
    .bind(error)
    .execute(pool)
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, "could not record connector status");
    }
}

/// Appends the text of a completed assistant message to its turn, so the reply survives a reload.
impl Hub {
    /// Appends a completed message to its turn. The turn learns its codex turn id a moment after the
    /// first events can arrive; a message that finds no turn waits in `unplaced_replies` until the
    /// turn is linked, so it is neither lost nor written twice (see `link_replies`).
    pub(super) async fn record_reply(&self, pool: &PgPool, thread_id: Uuid, params: &Value) {
        let item = match params.get("item") {
            Some(item) if item.get("type").and_then(Value::as_str) == Some("agentMessage") => item,
            _ => return,
        };
        let (Some(codex_turn_id), Some(text)) = (
            params.get("turnId").and_then(Value::as_str),
            item.get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty()),
        ) else {
            return;
        };
        let text = truncate(text, 200_000);
        let mut unplaced = self.unplaced_replies.lock().await;
        match append_reply(pool, thread_id, codex_turn_id, &text).await {
            Ok(0) => unplaced
                .entry(codex_turn_id.to_string())
                .or_insert_with(|| (thread_id, Vec::new()))
                .1
                .push(text),
            Ok(_) => {}
            Err(err) => tracing::warn!(%err, "could not record assistant reply"),
        }
    }

    /// Writes the replies that arrived before their turn was linked to `codex_turn_id`. Called once
    /// the turn's codex turn id is stored.
    pub async fn link_replies(&self, pool: &PgPool, codex_turn_id: &str) {
        let mut unplaced = self.unplaced_replies.lock().await;
        let Some((thread_id, texts)) = unplaced.remove(codex_turn_id) else {
            return;
        };
        for text in texts {
            if let Err(err) = append_reply(pool, thread_id, codex_turn_id, &text).await {
                tracing::warn!(%err, "could not record assistant reply");
            }
        }
    }
}

/// Appends `text` to the reply of the turn with this codex turn id; returns how many turns matched.
async fn append_reply(
    pool: &PgPool,
    thread_id: Uuid,
    codex_turn_id: &str,
    text: &str,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE turns SET reply = CASE WHEN reply IS NULL THEN $3
                                       ELSE left(reply || E'\n\n' || $3, 200000) END
         WHERE thread_id = $1 AND codex_turn_id = $2",
    )
    .bind(thread_id)
    .bind(codex_turn_id)
    .bind(text)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Stores a completed tool, search, or file action so the conversation can list what Codex used.
/// Re-delivered items are ignored.
/// Largest output or diff kept per item, in bytes. The end of a long output is what is kept.
const WORK_TEXT_LIMIT: usize = 64 * 1024;

fn capped(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("[earlier output cut]\n{}", &text[start..])
}

/// Largest diff kept per turn, in bytes. The end of a very long diff is what is kept.
const TURN_DIFF_LIMIT: usize = 256 * 1024;

/// Keeps the latest diff of everything a turn changed. Codex sends the whole turn's diff each time,
/// so a new report replaces the one before.
pub(super) async fn record_turn_diff(pool: &PgPool, thread_id: Uuid, params: &Value) {
    let (Some(codex_turn_id), Some(diff)) = (
        params.get("turnId").and_then(Value::as_str),
        params.get("diff").and_then(Value::as_str),
    ) else {
        return;
    };
    let result = sqlx::query(
        "INSERT INTO turn_diffs (thread_id, codex_turn_id, diff) VALUES ($1, $2, $3)
         ON CONFLICT (thread_id, codex_turn_id) DO UPDATE SET diff = EXCLUDED.diff, updated_at = now()",
    )
    .bind(thread_id)
    .bind(codex_turn_id)
    .bind(capped(diff, TURN_DIFF_LIMIT))
    .execute(pool)
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, "could not record a turn's diff");
    }
}

/// Keeps a finished command or file change, so the code view shows it again after a reload.
pub(super) async fn record_work(pool: &PgPool, thread_id: Uuid, params: &Value) {
    let Some(item) = params.get("item") else {
        return;
    };
    if !matches!(
        item.get("type").and_then(Value::as_str),
        Some("commandExecution" | "fileChange")
    ) {
        return;
    }
    let (Some(item_id), Some(codex_turn_id)) = (
        item.get("id").and_then(Value::as_str),
        params.get("turnId").and_then(Value::as_str),
    ) else {
        return;
    };
    let mut item = item.clone();
    if let Some(output) = item
        .get("aggregatedOutput")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        item["aggregatedOutput"] = Value::String(capped(&output, WORK_TEXT_LIMIT));
    }
    if let Some(changes) = item.get_mut("changes").and_then(Value::as_array_mut) {
        for change in changes {
            if let Some(diff) = change
                .get("diff")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                change["diff"] = Value::String(capped(&diff, WORK_TEXT_LIMIT));
            }
        }
    }
    let result = sqlx::query(
        "INSERT INTO turn_work (thread_id, codex_turn_id, item_id, item) VALUES ($1, $2, $3, $4)
         ON CONFLICT (thread_id, item_id) DO UPDATE SET item = EXCLUDED.item",
    )
    .bind(thread_id)
    .bind(codex_turn_id)
    .bind(item_id)
    .bind(item)
    .execute(pool)
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, "could not record work item");
    }
}

pub(super) async fn record_tool_use(pool: &PgPool, thread_id: Uuid, params: &Value) {
    let Some((item_id, kind, label)) = params.get("item").and_then(tool_use_from_item) else {
        return;
    };
    let result = sqlx::query(
        "INSERT INTO thread_tool_uses (thread_id, item_id, kind, label) VALUES ($1, $2, $3, $4)
         ON CONFLICT (thread_id, item_id) DO NOTHING",
    )
    .bind(thread_id)
    .bind(item_id)
    .bind(kind)
    .bind(label)
    .execute(pool)
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, "could not record tool use");
    }
}

/// Maps a completed thread item to the (item id, kind, label) shown in the Used panel.
/// Ordinary messages and reasoning return `None`.
pub(crate) fn tool_use_from_item(item: &Value) -> Option<(String, &'static str, String)> {
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?;
    let field = |key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let (kind, label) = match item.get("type")?.as_str()? {
        "webSearch" => ("Web search", field("query")),
        "mcpToolCall" => ("Connector", field("server")),
        "dynamicToolCall" => ("Tool", field("tool")),
        "commandExecution" => ("Command", field("command")),
        "fileChange" => {
            let count = item
                .get("changes")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let noun = if count == 1 { "file" } else { "files" };
            ("File change", format!("{count} {noun}"))
        }
        "imageView" => ("Image", field("path")),
        "imageGeneration" => ("Image generation", field("revisedPrompt")),
        _ => return None,
    };
    Some((truncate(id, 200), kind, truncate(&label, 500)))
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::tool_use_from_item;
    use serde_json::json;

    #[test]
    fn maps_tool_items_and_ignores_messages() {
        assert_eq!(
            tool_use_from_item(&json!({"id": "a", "type": "webSearch", "query": "q"})),
            Some(("a".to_string(), "Web search", "q".to_string()))
        );
        assert_eq!(
            tool_use_from_item(&json!({"id": "b", "type": "fileChange", "changes": [{}]})),
            Some(("b".to_string(), "File change", "1 file".to_string()))
        );
        assert_eq!(
            tool_use_from_item(&json!({"id": "c", "type": "fileChange", "changes": [{}, {}]})),
            Some(("c".to_string(), "File change", "2 files".to_string()))
        );
        assert_eq!(
            tool_use_from_item(&json!({"id": "d", "type": "agentMessage", "text": "hi"})),
            None
        );
        assert_eq!(
            tool_use_from_item(&json!({"type": "webSearch", "query": "no id"})),
            None
        );
    }
}
