use super::*;
impl Hub {
    pub(super) async fn handle_server_request(
        self: &Arc<Self>,
        pool: &PgPool,
        connection: &Arc<RpcConnection>,
        request: ServerRequest,
    ) {
        // The clock needs no one's answer: codex asks what time it is, and the gateway's clock is the answer.
        if request.method == "currentTime/read" {
            let now = chrono::Utc::now().timestamp();
            let _ = connection
                .respond(request.id.clone(), json!({ "currentTimeAt": now }))
                .await;
            return;
        }
        let codex_thread_id = request
            .params
            .get("threadId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let thread_id = match self.gateway_thread(pool, codex_thread_id).await {
            Some(thread_id) if self.has_subscribers(thread_id) || (self.publisher.get().is_some() &&
                sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM gateway_watches WHERE topic=$1 AND NOT workspace AND expires_at>now())")
                    .bind(thread_id).fetch_one(pool).await.unwrap_or(false)) => thread_id,
            found => {
                // Nobody is watching this chat (for example a scheduled run), so the request is declined
                // at once. The decline is recorded so the task's history can say what was skipped.
                if let Some(thread_id) = found {
                    record_unattended_decline(pool, thread_id, &request.method).await;
                }
                decline(connection, &request.id, &request.method).await;
                return;
            }
        };

        let request_id = Uuid::new_v4();
        if let Some(bus) = self.publisher.get() {
            if let Err(error) = sqlx::query(
                "INSERT INTO gateway_approvals(request_id,gateway,thread_id,expires_at)
                VALUES($1,$2,$3,now()+make_interval(secs=>$4))",
            )
            .bind(request_id)
            .bind(bus.gateway)
            .bind(thread_id)
            .bind(APPROVAL_TIMEOUT.as_secs_f64())
            .execute(pool)
            .await
            {
                tracing::warn!(%error,"could not register approval");
                decline(connection, &request.id, &request.method).await;
                return;
            }
        }
        self.pending.lock().expect("pending lock poisoned").insert(
            request_id,
            Pending {
                thread_id,
                connection: Arc::clone(connection),
                id: request.id.clone(),
                method: request.method.clone(),
            },
        );
        self.send_to(
            thread_id,
            &json!({
                "type": "approvalRequest",
                "requestId": request_id,
                "threadId": thread_id,
                "method": request.method,
                "params": request.params,
            }),
        );

        let hub = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(APPROVAL_TIMEOUT).await;
            let expired = hub
                .pending
                .lock()
                .expect("pending lock poisoned")
                .remove(&request_id);
            if let Some(pending) = expired {
                decline(&pending.connection, &pending.id, &pending.method).await;
            }
        });
    }

    /// Delivers a browser's answer to a pending approval. `subscribed` lists the
    /// threads the answering session is subscribed to.
    pub async fn resolve(
        &self,
        request_id: Uuid,
        subscribed: &[Uuid],
        result: Value,
    ) -> Result<(), ResolveError> {
        let pending = {
            let mut map = self.pending.lock().expect("pending lock poisoned");
            match map.get(&request_id) {
                None => return Err(ResolveError::Unknown),
                Some(p) if !subscribed.contains(&p.thread_id) => {
                    return Err(ResolveError::NotSubscribed);
                }
                Some(_) => map.remove(&request_id).expect("checked above"),
            }
        };
        pending
            .connection
            .respond(pending.id, result)
            .await
            .map_err(|_| ResolveError::Unknown)
    }
}
/// Writes an audit entry for an approval that was declined because no one was watching the chat.
async fn record_unattended_decline(pool: &PgPool, thread_id: Uuid, method: &str) {
    let result = sqlx::query(
        "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, metadata)
         SELECT workspace_id, NULL, 'approval.declined_unattended', 'thread', id::text, $2
         FROM threads WHERE id = $1",
    )
    .bind(thread_id)
    .bind(json!({ "method": method }))
    .execute(pool)
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, "could not record a declined approval");
    }
}

/// The answer that means "do not run this" for each request kind. Unknown kinds get an error.
pub(super) async fn decline(connection: &RpcConnection, id: &Value, method: &str) {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Some(json!({ "decision": "decline" }))
        }
        "item/permissions/requestApproval" => Some(json!({ "permissions": {}, "scope": "turn" })),
        "item/tool/requestUserInput" => Some(json!({ "answers": {} })),
        "item/tool/call" => Some(json!({ "contentItems": [], "success": false })),
        "mcpServer/elicitation/request" => Some(json!({ "action": "decline" })),
        _ => None,
    };
    match result {
        Some(result) => {
            let _ = connection.respond(id.clone(), result).await;
        }
        None => {
            let _ = connection
                .respond_error(
                    id.clone(),
                    METHOD_NOT_SUPPORTED,
                    "not supported by codex-gateway",
                )
                .await;
        }
    }
}
