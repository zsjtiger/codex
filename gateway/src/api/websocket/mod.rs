//! Browser WebSocket: authenticated, subscription-based event and approval channel.
//!
//! Get a ticket with `POST /api/v1/ws-tickets`, then connect to `/ws?ticket=<ticket>`.
//! Tickets last 60 seconds and work once. Then send JSON messages:
//!
//! - `{"type":"subscribe","threadId":"..."}`: start receiving the thread's events.
//! - `{"type":"unsubscribe","threadId":"..."}`
//! - `{"type":"subscribeWorkspace","workspaceId":"..."}`: start receiving the chat-list changes of a workspace
//!   (`workspaceChanged` frames: created, title, archived, project, deleted).
//! - `{"type":"approvalResponse","requestId":"...","result":{...}}`: answer an
//!   `approvalRequest`. `result` is the app-server response for that request kind.
//!
//! The server sends `event` frames (app-server notifications for the thread),
//! `approvalRequest` frames, and `subscribed` / `error` acknowledgements.

use axum::{
    extract::{
        Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    auth::CurrentUser,
    authz::{Role, require_role},
    error::ApiError,
    runtime::{Lease, events::ResolveError, relay},
    state::AppState,
};

#[derive(Deserialize)]
pub struct WsQuery {
    ticket: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ClientMessage {
    Subscribe {
        thread_id: Uuid,
    },
    Unsubscribe {
        thread_id: Uuid,
    },
    /// Follow a workspace's chat list: chats added, renamed, moved or removed reach this browser.
    SubscribeWorkspace {
        workspace_id: Uuid,
    },
    ApprovalResponse {
        request_id: Uuid,
        result: Value,
    },
}

struct Subscription {
    workspace_id: Uuid,
    thread_id: Uuid,
    handle: u64,
    /// Keeps the environment's app-server alive while the browser is watching it.
    _lease: Option<Lease>,
}

pub async fn ws_handler(
    State(state): State<AppState>,
    axum::Extension(origins): axum::Extension<std::sync::Arc<Vec<String>>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if !crate::cors::websocket_origin_allowed(&headers, &origins) {
        return Err(ApiError::Forbidden);
    }
    let ticket = query.ticket.ok_or(ApiError::Unauthorized)?;
    let user = state
        .tickets
        .redeem(&ticket)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    if !crate::auth::live_session(&state.pool, &user).await? {
        return Err(ApiError::Unauthorized);
    }
    Ok(ws
        .on_upgrade(move |socket| session(socket, state, user))
        .into_response())
}

async fn session(socket: WebSocket, state: AppState, user: CurrentUser) {
    let (mut sink, mut stream) = socket.split();
    let (outbound, mut outbound_rx) = mpsc::unbounded_channel::<Value>();
    let mut subscriptions: Vec<Subscription> = Vec::new();
    let mut workspaces: Vec<(Uuid, u64)> = Vec::new();

    let mut recheck = tokio::time::interval(std::time::Duration::from_secs(10));
    loop {
        tokio::select! {
            _ = recheck.tick() => {
                let handles=handles(&subscriptions,&workspaces);
                let mut scopes:Vec<_>=subscriptions.iter().map(|s|s.workspace_id).chain(workspaces.iter().map(|w|w.0)).collect();
                scopes.sort_unstable();
                scopes.dedup();
                if !crate::auth::live_session(&state.pool, &user).await.unwrap_or(false)
                    || (!scopes.is_empty() && sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_members WHERE user_id=$1 AND workspace_id=ANY($2)")
                        .bind(user.id).bind(&scopes).fetch_one(&state.pool).await.unwrap_or(-1)!=scopes.len() as i64)
                    || relay::refresh(&state,&handles).await.is_err() {
                    break;
                }
            }
            incoming = stream.next() => {
                let Some(Ok(message)) = incoming else {
                    break;
                };
                let Message::Text(text) = message else {
                    if matches!(message, Message::Close(_)) { break; }
                    continue;
                };
                let reply = match serde_json::from_str::<ClientMessage>(text.as_str()) {
                    Ok(message) => handle(&state, &user, &outbound, &mut subscriptions, &mut workspaces, message).await,
                    Err(err) => error_frame(&format!("invalid message: {err}")),
                };
                if sink.send(Message::Text(reply.to_string().into())).await.is_err() {
                    break;
                }
            }
            frame = outbound_rx.recv() => {
                let Some(frame) = frame else {
                    break;
                };
                if sink.send(Message::Text(frame.to_string().into())).await.is_err() {
                    break;
                }
            }
        }
    }

    relay::unwatch(&state, &handles(&subscriptions, &workspaces)).await;
    for subscription in subscriptions {
        state
            .runtime
            .hub()
            .unsubscribe(subscription.thread_id, subscription.handle);
    }
    for (workspace_id, handle) in workspaces {
        state
            .runtime
            .hub()
            .unsubscribe_workspace(workspace_id, handle);
    }
}

async fn handle(
    state: &AppState,
    user: &CurrentUser,
    outbound: &mpsc::UnboundedSender<Value>,
    subscriptions: &mut Vec<Subscription>,
    workspaces: &mut Vec<(Uuid, u64)>,
    message: ClientMessage,
) -> Value {
    match message {
        ClientMessage::SubscribeWorkspace { workspace_id } => {
            if workspaces.iter().any(|(id, _)| *id == workspace_id) {
                return json!({ "type": "subscribedWorkspace", "workspaceId": workspace_id });
            }
            match require_role(&state.pool, workspace_id, user.id, Role::Member).await {
                Ok(_) => {
                    let handle = state
                        .runtime
                        .hub()
                        .subscribe_workspace(workspace_id, outbound.clone());
                    if relay::watch(state, handle, workspace_id, true)
                        .await
                        .is_err()
                    {
                        state
                            .runtime
                            .hub()
                            .unsubscribe_workspace(workspace_id, handle);
                        return error_frame("could not register subscription");
                    }
                    workspaces.push((workspace_id, handle));
                    json!({ "type": "subscribedWorkspace", "workspaceId": workspace_id })
                }
                Err(_) => error_frame("workspace not found"),
            }
        }
        ClientMessage::Subscribe { thread_id } => {
            match subscribe(state, user, outbound, subscriptions, thread_id).await {
                Ok(()) => json!({ "type": "subscribed", "threadId": thread_id }),
                Err(message) => error_frame(&message),
            }
        }
        ClientMessage::Unsubscribe { thread_id } => {
            if let Some(sub) = subscriptions.iter().find(|s| s.thread_id == thread_id) {
                relay::unwatch(state, &[sub.handle as i64]).await;
            }
            subscriptions.retain(|sub| {
                if sub.thread_id == thread_id {
                    state.runtime.hub().unsubscribe(sub.thread_id, sub.handle);
                    false
                } else {
                    true
                }
            });
            json!({ "type": "unsubscribed", "threadId": thread_id })
        }
        ClientMessage::ApprovalResponse { request_id, result } => {
            match answer(state, user, subscriptions, request_id, result).await {
                Ok(()) => json!({ "type": "approvalAccepted", "requestId": request_id }),
                Err(ResolveError::Unknown) => {
                    error_frame("unknown or already answered approval request")
                }
                Err(ResolveError::NotSubscribed) => {
                    error_frame("not subscribed to the thread of this approval")
                }
            }
        }
    }
}

async fn subscribe(
    state: &AppState,
    user: &CurrentUser,
    outbound: &mpsc::UnboundedSender<Value>,
    subscriptions: &mut Vec<Subscription>,
    thread_id: Uuid,
) -> Result<(), String> {
    if subscriptions.iter().any(|sub| sub.thread_id == thread_id) {
        return Ok(());
    }
    let row: Option<(Uuid, Option<Uuid>, Option<String>)> = sqlx::query_as(
        "SELECT th.workspace_id, th.environment_id, e.endpoint
         FROM threads th
         LEFT JOIN environments e ON e.id = th.environment_id
         WHERE th.id = $1",
    )
    .bind(thread_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| "internal error".to_string())?;
    let Some((workspace_id, environment_id, endpoint)) = row else {
        return Err("thread not found".to_string());
    };
    require_role(&state.pool, workspace_id, user.id, Role::Member)
        .await
        .map_err(|_| "thread not found".to_string())?;
    let environment_id = environment_id.ok_or_else(|| "thread has no environment".to_string())?;

    // Pool connections are held by the worker registry, even without subscribers.
    let lease = if endpoint.as_deref() == Some(crate::runtime::workers::POOL) {
        None
    } else if relay::enabled(state) {
        // A browser can be on a different host from the executor. Subscribing
        // must not launch a second app-server or require a local checkout.
        state
            .runtime
            .existing_lease(environment_id, endpoint.as_deref())
            .await
    } else {
        Some(
            state
                .runtime
                .lease(environment_id, endpoint.as_deref())
                .await
                .map_err(|err| err.to_string())?,
        )
    };
    let handle = state.runtime.hub().subscribe(thread_id, outbound.clone());
    if relay::watch(state, handle, thread_id, false).await.is_err() {
        state.runtime.hub().unsubscribe(thread_id, handle);
        return Err("could not register subscription".into());
    }
    subscriptions.push(Subscription {
        workspace_id,
        thread_id,
        handle,
        _lease: lease,
    });
    Ok(())
}

fn error_frame(message: &str) -> Value {
    json!({ "type": "error", "message": message })
}

pub mod tickets;

fn handles(subs: &[Subscription], workspaces: &[(Uuid, u64)]) -> Vec<i64> {
    subs.iter()
        .map(|s| s.handle as i64)
        .chain(workspaces.iter().map(|s| s.1 as i64))
        .collect()
}

async fn answer(
    state: &AppState,
    user: &CurrentUser,
    subs: &[Subscription],
    request: Uuid,
    result: Value,
) -> Result<(), ResolveError> {
    if !crate::auth::live_session(&state.pool, user)
        .await
        .unwrap_or(false)
    {
        return Err(ResolveError::NotSubscribed);
    }
    let route: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT gateway,thread_id FROM gateway_approvals WHERE request_id=$1 AND expires_at>now()",
    )
    .bind(request)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| ResolveError::Unknown)?;
    if relay::enabled(state) && route.is_none() {
        return Err(ResolveError::Unknown);
    }
    if let Some((owner, thread)) = route {
        let sub = subs
            .iter()
            .find(|s| s.thread_id == thread)
            .ok_or(ResolveError::NotSubscribed)?;
        require_role(&state.pool, sub.workspace_id, user.id, Role::Member)
            .await
            .map_err(|_| ResolveError::NotSubscribed)?;
        if owner != state.gateway_id {
            return relay::request(
                state,
                owner,
                relay::Command::Approve {
                    request,
                    thread,
                    result,
                },
            )
            .await
            .map_err(|_| ResolveError::Unknown);
        }
    }
    let subscribed: Vec<_> = subs.iter().map(|s| s.thread_id).collect();
    state
        .runtime
        .hub()
        .resolve(request, &subscribed, result)
        .await
}
