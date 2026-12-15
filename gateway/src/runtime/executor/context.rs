use super::*;
/// Puts the instructions of the skills chosen for a turn in front of the message, so the model follows
/// them for this request. The stored message stays as the user typed it.
pub(super) async fn with_skills(
    pool: &PgPool,
    skill_ids: &[Uuid],
    input: &str,
) -> Result<String, sqlx::Error> {
    if skill_ids.is_empty() {
        return Ok(input.to_string());
    }
    let skills: Vec<(String, String)> =
        sqlx::query_as("SELECT name, instructions FROM skills WHERE id = ANY($1) ORDER BY name")
            .bind(skill_ids)
            .fetch_all(pool)
            .await?;
    let mut text = String::from("Follow these skills for this request.\n");
    for (name, instructions) in skills {
        text.push_str(&format!("\n## Skill: {name}\n{instructions}\n"));
    }
    text.push_str("\n## Request\n");
    text.push_str(input);
    Ok(text)
}

/// Most saved memory text added to one turn, in bytes.
const MEMORY_BUDGET: usize = 8_000;

/// The user's saved memory notes, when memory is on. `None` when there is nothing to add.
pub(super) async fn memory_context(pool: &PgPool, user_id: Option<Uuid>) -> Option<String> {
    let user_id = user_id?;
    let enabled: Option<bool> =
        sqlx::query_scalar("SELECT memory_enabled FROM user_settings WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .ok()?;
    if !enabled.unwrap_or(true) {
        return None;
    }
    let notes: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM user_memories WHERE user_id = $1 ORDER BY created_at",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .ok()?;
    let mut out = String::new();
    for note in notes {
        if out.len() + note.len() + 3 > MEMORY_BUDGET {
            break;
        }
        out.push_str(&format!("\n- {note}"));
    }
    (!out.is_empty()).then(|| format!("Saved memory about the user (use it when relevant):{out}"))
}

/// Most project memory text added to one turn, in bytes.
const PROJECT_MEMORY_BUDGET: usize = 4_000;

/// The notes saved for the thread's project, when there are any.
pub(super) async fn project_memory_context(pool: &PgPool, thread_id: Uuid) -> Option<String> {
    let notes: Vec<String> = sqlx::query_scalar(
        "SELECT m.content FROM project_memories m JOIN threads th ON th.project_id = m.project_id
         WHERE th.id = $1 ORDER BY m.created_at",
    )
    .bind(thread_id)
    .fetch_all(pool)
    .await
    .ok()?;
    let mut out = String::new();
    for note in notes {
        if out.len() + note.len() + 3 > PROJECT_MEMORY_BUDGET {
            break;
        }
        out.push_str(&format!("\n- {note}"));
    }
    (!out.is_empty()).then(|| format!("Project memory (use it when relevant):{out}"))
}

/// Most earlier-chat text added to one turn, in bytes.
const PAST_CHATS_BUDGET: usize = 4_000;

/// Excerpts from the user's earlier chats in the workspace that match words in the new message,
/// when the user has turned on "Search and reference chats". `None` when off or nothing matches.
pub(super) async fn past_chats_context(
    pool: &PgPool,
    user_id: Option<Uuid>,
    workspace_id: Uuid,
    thread_id: Uuid,
    input: &str,
) -> Option<String> {
    let user_id = user_id?;
    let on: Option<bool> =
        sqlx::query_scalar("SELECT search_chats FROM user_settings WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .ok()?;
    if !on.unwrap_or(false) {
        return None;
    }
    // Words of three or more characters, longest first, a few at most.
    let mut words: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 3)
        .map(str::to_lowercase)
        .collect();
    words.sort_by_key(|word| std::cmp::Reverse(word.len()));
    words.dedup();
    words.truncate(4);
    if words.is_empty() {
        return None;
    }
    let patterns: Vec<String> = words
        .iter()
        .map(|word| {
            format!(
                "%{}%",
                word.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        })
        .collect();
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT th.title, t.input, t.reply FROM turns t JOIN threads th ON th.id = t.thread_id
         WHERE th.workspace_id = $1 AND t.created_by = $2 AND th.id <> $3
           AND EXISTS (SELECT 1 FROM unnest($4::text[]) AS p WHERE t.input ILIKE p OR t.reply ILIKE p)
         ORDER BY t.created_at DESC LIMIT 5",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(thread_id)
    .bind(&patterns)
    .fetch_all(pool)
    .await
    .ok()?;
    let mut out = String::new();
    for (title, input, reply) in rows {
        let excerpt = format!(
            "\n- {title}: user: {} / assistant: {}",
            clip(&input, 300),
            clip(reply.as_deref().unwrap_or(""), 300)
        );
        if out.len() + excerpt.len() > PAST_CHATS_BUDGET {
            break;
        }
        out.push_str(&excerpt);
    }
    (!out.is_empty()).then(|| format!("Earlier chats that may be relevant (for reference):{out}"))
}

/// The first `max` characters of a text, with a marker when cut.
fn clip(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push_str("…");
    }
    out.replace('\n', " ")
}

/// Most project file text added to one turn, in bytes.
const PROJECT_FILE_BUDGET: usize = 60_000;

/// The text read from the thread's project files, for the model. Files that were cut off or left
/// out are named, so the model can say what it could not see. `None` when there are no files.
pub(super) async fn project_files_context(state: &AppState, thread_id: Uuid) -> Option<String> {
    let rows: Vec<(uuid::Uuid, String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT a.id, a.filename, a.content_type, a.storage_key, a.extracted_text
         FROM attachments a JOIN threads th ON th.project_id = a.project_id
         WHERE th.id = $1 AND a.uploaded
         ORDER BY a.created_at",
    )
    .bind(thread_id)
    .fetch_all(&state.pool)
    .await
    .ok()?;
    let mut out = String::new();
    let mut not_fully_read = Vec::new();
    for (file_id, name, content_type, key, stored) in rows {
        // Files uploaded before their text was kept are read once, now, and the text is saved.
        let text = match stored {
            Some(text) if text.is_empty() => continue,
            Some(text) => text,
            None => {
                let Ok(bytes) = state.storage.get(&key).await else {
                    continue;
                };
                let Some(text) = crate::extract::extract(&name, &content_type, &bytes).await else {
                    continue;
                };
                let _ = sqlx::query("UPDATE attachments SET extracted_text = $2 WHERE id = $1")
                    .bind(file_id)
                    .bind(&text)
                    .execute(&state.pool)
                    .await;
                text
            }
        };
        let remaining = PROJECT_FILE_BUDGET.saturating_sub(out.len());
        if remaining == 0 {
            not_fully_read.push(format!(
                "{name} (not read: the project text limit is reached)"
            ));
            continue;
        }
        let mut end = remaining.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end < text.len() {
            not_fully_read.push(format!("{name} (cut off after {end} bytes)"));
        }
        out.push_str(&format!("\n## {name}\n{}\n", &text[..end]));
    }
    if out.is_empty() && not_fully_read.is_empty() {
        return None;
    }
    let mut context = format!("Files in this project (for reference):{out}");
    if !not_fully_read.is_empty() {
        context.push_str(&format!(
            "\nNot fully included: {}.",
            not_fully_read.join("; ")
        ));
    }
    Some(context)
}

/// The enabled skills of a workspace, for the skill files a local environment reads.
pub(super) async fn skill_rows(
    pool: &PgPool,
    workspace_id: Uuid,
) -> Result<Vec<crate::runtime::native_skills::SkillRow>, DispatchError> {
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, name, description, instructions FROM skills WHERE workspace_id = $1 AND enabled ORDER BY name",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, name, description, instructions)| crate::runtime::native_skills::SkillRow {
                id,
                name,
                description,
                instructions,
            },
        )
        .collect())
}

/// Project instructions followed by each enabled skill. `None` when there is nothing to add.
pub(super) async fn developer_instructions(
    pool: &PgPool,
    thread_id: Uuid,
    workspace_id: Uuid,
    include_skills: bool,
) -> Result<Option<String>, DispatchError> {
    let project: Option<String> = sqlx::query_scalar(
        "SELECT p.instructions FROM threads th JOIN projects p ON p.id = th.project_id WHERE th.id = $1",
    )
    .bind(thread_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    let skills: Vec<(String, String)> = if include_skills {
        sqlx::query_as("SELECT name, instructions FROM skills WHERE workspace_id = $1 AND enabled ORDER BY name")
            .bind(workspace_id)
            .fetch_all(pool)
            .await?
    } else {
        Vec::new()
    };

    let mut sections: Vec<String> = Vec::new();
    if let Some(instructions) = project.filter(|text| !text.trim().is_empty()) {
        sections.push(format!("Project instructions:\n{instructions}"));
    }
    for (name, instructions) in skills {
        sections.push(format!("Skill {name}:\n{instructions}"));
    }
    Ok((!sections.is_empty()).then(|| sections.join("\n\n")))
}

/// Enabled connectors as codex `mcp_servers` entries. `None` when there are none.
/// The codex configuration for a workspace's connectors: their servers, and where MCP OAuth
/// sends its callback when the gateway has a public address. `None` when there are no connectors.
pub async fn codex_mcp_config(
    pool: &PgPool,
    workspace_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let Some(servers) = mcp_servers(pool, workspace_id).await? else {
        return Ok(None);
    };
    let mut config = json!({ "mcp_servers": servers });
    if let Some(public) = crate::services::connectors::public_base() {
        config["mcp_oauth_callback_url"] = json!(format!(
            "{public}{}",
            crate::services::connectors::CALLBACK_PATH
        ));
        config["mcp_oauth_callback_port"] = json!(crate::services::connectors::callback_port());
    }
    Ok(Some(config))
}

async fn mcp_servers(pool: &PgPool, workspace_id: Uuid) -> Result<Option<Value>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, url FROM connectors WHERE workspace_id = $1 AND enabled ORDER BY key",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let servers: serde_json::Map<String, Value> = rows
        .into_iter()
        .map(|(key, url)| (key, json!({ "url": url })))
        .collect();
    Ok(Some(Value::Object(servers)))
}
