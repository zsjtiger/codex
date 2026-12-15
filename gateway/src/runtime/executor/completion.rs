use super::*;
pub(super) struct Outcome {
    pub(super) status: String,
    pub(super) error: Option<String>,
    pub(super) usage: (i64, i64),
    /// The assistant messages this turn streamed, joined the way the turn's stored reply is.
    pub(super) reply: Option<String>,
}

/// Waits for `turn/completed` for this turn, summing per-call token usage and collecting the
/// assistant text on the way.
pub(super) async fn wait_for_completion(
    events: &mut broadcast::Receiver<Notification>,
    codex_thread_id: &str,
    codex_turn_id: &str,
) -> Result<Outcome, DispatchError> {
    let mut usage = (0_i64, 0_i64);
    let mut reply: Option<String> = None;
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(_)) => return Err(DispatchError::Lagged),
            Err(broadcast::error::RecvError::Closed) => return Err(DispatchError::Disconnected),
        };
        let params = &event.params;
        if params.get("threadId").and_then(Value::as_str) != Some(codex_thread_id) {
            continue;
        }
        match event.method.as_str() {
            "thread/tokenUsage/updated"
                if params.get("turnId").and_then(Value::as_str) == Some(codex_turn_id) =>
            {
                usage.0 += params
                    .pointer("/tokenUsage/last/inputTokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                usage.1 += params
                    .pointer("/tokenUsage/last/outputTokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
            }
            "item/completed"
                if params.get("turnId").and_then(Value::as_str) == Some(codex_turn_id) =>
            {
                let text = params
                    .pointer("/item/type")
                    .and_then(Value::as_str)
                    .filter(|kind| *kind == "agentMessage")
                    .and_then(|_| params.pointer("/item/text").and_then(Value::as_str))
                    .filter(|text| !text.is_empty());
                if let Some(text) = text {
                    reply = Some(match reply.take() {
                        Some(so_far) => format!("{so_far}\n\n{text}"),
                        None => text.to_string(),
                    });
                }
            }
            "turn/completed"
                if params.pointer("/turn/id").and_then(Value::as_str) == Some(codex_turn_id) =>
            {
                let status = match params.pointer("/turn/status").and_then(Value::as_str) {
                    Some("completed") => "completed",
                    Some("interrupted") => "interrupted",
                    _ => "failed",
                };
                let error = params
                    .pointer("/turn/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                return Ok(Outcome {
                    status: status.to_string(),
                    error,
                    usage,
                    reply,
                });
            }
            _ => {}
        }
    }
}
