//! Routes app-server traffic to browser sessions.
//!
//! One pump per app-server connection reads its notifications and server requests.
//! Events go to the browsers subscribed to the gateway thread they belong to.
//! Approval requests wait for a subscriber's answer; with no subscriber, or after
//! `APPROVAL_TIMEOUT`, they are declined so the turn can continue.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};

/// The event a chat's browsers get when the gateway changes the chat: see `Hub::notify_thread`.
pub const CHAT_CHANGED: &str = "baize/thread/changed";
use sqlx::PgPool;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::rpc::{RpcConnection, ServerRequest};

mod approvals;
mod persistence;
use approvals::decline;
use persistence::*;
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const METHOD_NOT_SUPPORTED: i64 = -32601;

pub type Outbound = mpsc::UnboundedSender<Value>;

struct Pending {
    thread_id: Uuid,
    connection: Arc<RpcConnection>,
    id: Value,
    method: String,
}

/// Notices codex sends for an environment as a whole, which browsers watching its chats are told about.
const ENVIRONMENT_NOTICES: &[&str] = &[
    "account/rateLimits/updated",
    "skills/changed",
    "warning",
    "configWarning",
    "deprecationNotice",
];

/// Most output kept for each stream of a command run from a chat.
pub const RUN_OUTPUT_LIMIT: usize = 256 * 1024;

/// A command run from a code chat that is still going: its chat, and the output codex has sent so far.
#[derive(Default)]
struct ProcessOutput {
    thread_id: Uuid,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Whether the run was started with its standard input open, so text can be written to it.
    stdin: bool,
    /// Whether the run has a terminal, so its size can be set.
    tty: bool,
}

/// What a command run was started with, for the requests that follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMode {
    pub thread_id: Uuid,
    pub stdin: bool,
    pub tty: bool,
}

#[derive(Default)]
pub struct Hub {
    pub(super) publisher: std::sync::OnceLock<super::relay::Publisher>,
    subscribers: Mutex<HashMap<Uuid, Vec<(u64, Outbound)>>>,
    /// Browsers following a workspace's chat list, by workspace. See `notify_workspace`.
    workspace_subscribers: Mutex<HashMap<Uuid, Vec<(u64, Outbound)>>>,
    /// Command runs in progress, by process id. Their output is collected here and sent to the chat.
    processes: Mutex<HashMap<String, ProcessOutput>>,
    /// File watches a chat has open, by watch id. Changes to the files are sent to the chat.
    watches: Mutex<HashMap<String, Uuid>>,
    pending: Mutex<HashMap<Uuid, Pending>>,
    codex_threads: Mutex<HashMap<String, Uuid>>,
    /// Reply text whose turn is not yet linked to its codex turn, by codex turn id. See `record_reply`.
    unplaced_replies: tokio::sync::Mutex<HashMap<String, (Uuid, Vec<String>)>>,
    next_subscription: AtomicU64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    Unknown,
    NotSubscribed,
}

impl Hub {
    /// Forward only to the original handle. Never publish received frames again.
    pub(super) fn deliver(&self, topic: Uuid, handle: u64, workspace: bool, frame: Value) {
        let map = if workspace {
            &self.workspace_subscribers
        } else {
            &self.subscribers
        };
        if let Some((_, tx)) = map
            .lock()
            .unwrap()
            .get(&topic)
            .and_then(|v| v.iter().find(|(id, _)| *id == handle))
        {
            let _ = tx.send(frame);
        }
    }

    fn publish(&self, topic: Uuid, workspace: bool, frame: &Value) {
        if let Some(tx) = self.publisher.get() {
            tx.send(topic, workspace, frame);
        }
    }

    /// Registers a browser for a thread's events. Returns a handle for `unsubscribe`.
    pub fn subscribe(&self, thread_id: Uuid, outbound: Outbound) -> u64 {
        let handle = self.next_subscription.fetch_add(1, Ordering::Relaxed);
        self.subscribers
            .lock()
            .expect("subscribers lock poisoned")
            .entry(thread_id)
            .or_default()
            .push((handle, outbound));
        handle
    }

    /// Registers a browser for a workspace's chat list. Returns a handle for `unsubscribe_workspace`.
    pub fn subscribe_workspace(&self, workspace_id: Uuid, outbound: Outbound) -> u64 {
        let handle = self.next_subscription.fetch_add(1, Ordering::Relaxed);
        self.workspace_subscribers
            .lock()
            .expect("workspace subscribers lock poisoned")
            .entry(workspace_id)
            .or_default()
            .push((handle, outbound));
        handle
    }

    pub fn unsubscribe_workspace(&self, workspace_id: Uuid, handle: u64) {
        let mut subscribers = self
            .workspace_subscribers
            .lock()
            .expect("workspace subscribers lock poisoned");
        if let Some(list) = subscribers.get_mut(&workspace_id) {
            list.retain(|(h, _)| *h != handle);
            if list.is_empty() {
                subscribers.remove(&workspace_id);
            }
        }
    }

    /// Tells the browsers following a workspace's chat list that a chat was added, changed or removed. `change` is
    /// created, title, archived, project or deleted. Every browser in the workspace gets it, watching the chat or not.
    pub fn notify_workspace(&self, workspace_id: Uuid, thread_id: Uuid, change: &str) {
        let frame = json!({ "type": "workspaceChanged", "workspaceId": workspace_id, "threadId": thread_id, "change": change });
        self.publish(workspace_id, true, &frame);
        let mut subscribers = self
            .workspace_subscribers
            .lock()
            .expect("workspace subscribers lock poisoned");
        if let Some(list) = subscribers.get_mut(&workspace_id) {
            list.retain(|(_, outbound)| outbound.send(frame.clone()).is_ok());
        }
    }

    pub fn unsubscribe(&self, thread_id: Uuid, handle: u64) {
        let mut subscribers = self.subscribers.lock().expect("subscribers lock poisoned");
        if let Some(list) = subscribers.get_mut(&thread_id) {
            list.retain(|(h, _)| *h != handle);
            if list.is_empty() {
                subscribers.remove(&thread_id);
            }
        }
    }

    fn has_subscribers(&self, thread_id: Uuid) -> bool {
        self.subscribers
            .lock()
            .expect("subscribers lock poisoned")
            .get(&thread_id)
            .is_some_and(|list| !list.is_empty())
    }

    /// Tells the browsers watching a chat that something about it changed made through the gateway, so the
    /// other tabs can reload what they show. `change` is one of title, archived, project, deleted, reverted or feedback.
    pub fn notify_thread(&self, thread_id: Uuid, change: &str) {
        self.send_to(
            thread_id,
            &json!({ "type": "event", "threadId": thread_id, "method": CHAT_CHANGED, "params": { "change": change } }),
        );
    }

    fn send_to(&self, thread_id: Uuid, frame: &Value) {
        self.publish(thread_id, false, frame);
        let mut subscribers = self.subscribers.lock().expect("subscribers lock poisoned");
        if let Some(list) = subscribers.get_mut(&thread_id) {
            list.retain(|(_, outbound)| outbound.send(frame.clone()).is_ok());
        }
    }

    /// Maps a codex thread id to the gateway thread that owns it, caching the result.
    async fn gateway_thread(&self, pool: &PgPool, codex_thread_id: &str) -> Option<Uuid> {
        if let Some(found) = self
            .codex_threads
            .lock()
            .expect("codex_threads lock poisoned")
            .get(codex_thread_id)
        {
            return Some(*found);
        }
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM threads WHERE codex_thread_id = $1")
                .bind(codex_thread_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
        if let Some(thread_id) = found {
            self.codex_threads
                .lock()
                .expect("codex_threads lock poisoned")
                .insert(codex_thread_id.to_string(), thread_id);
        }
        found
    }

    /// Starts collecting the output of a command run. False if a run with that id is already going.
    pub fn start_process(&self, process_id: &str, mode: ProcessMode) -> bool {
        let mut processes = self.processes.lock().expect("processes lock poisoned");
        if processes.contains_key(process_id) {
            return false;
        }
        processes.insert(
            process_id.to_string(),
            ProcessOutput {
                thread_id: mode.thread_id,
                stdin: mode.stdin,
                tty: mode.tty,
                ..Default::default()
            },
        );
        true
    }

    /// What a command run that is going was started with.
    pub fn process_mode(&self, process_id: &str) -> Option<ProcessMode> {
        self.processes
            .lock()
            .expect("processes lock poisoned")
            .get(process_id)
            .map(|process| ProcessMode {
                thread_id: process.thread_id,
                stdin: process.stdin,
                tty: process.tty,
            })
    }

    /// Records a file watch a chat has open. Its changes are sent to that chat.
    pub fn start_watch(&self, watch_id: &str, thread_id: Uuid) {
        self.watches
            .lock()
            .expect("watches lock poisoned")
            .insert(watch_id.to_string(), thread_id);
    }

    /// Forgets a file watch; its changes are no longer sent.
    pub fn stop_watch(&self, watch_id: &str) -> Option<Uuid> {
        self.watches
            .lock()
            .expect("watches lock poisoned")
            .remove(watch_id)
    }

    /// The chat a command run belongs to, while it is going.
    pub fn process_thread(&self, process_id: &str) -> Option<Uuid> {
        self.processes
            .lock()
            .expect("processes lock poisoned")
            .get(process_id)
            .map(|process| process.thread_id)
    }

    /// Ends a command run's collection and returns the output it kept, as (stdout, stderr).
    pub fn finish_process(&self, process_id: &str) -> Option<(String, String)> {
        let process = self
            .processes
            .lock()
            .expect("processes lock poisoned")
            .remove(process_id)?;
        Some((
            String::from_utf8_lossy(&process.stdout).into_owned(),
            String::from_utf8_lossy(&process.stderr).into_owned(),
        ))
    }

    /// Keeps a chunk of a command run's output, and sends it to the chat as it arrives.
    fn record_process_output(&self, params: &Value) {
        let Some(process_id) = params.get("processId").and_then(Value::as_str) else {
            return;
        };
        let thread_id = {
            let mut processes = self.processes.lock().expect("processes lock poisoned");
            let Some(process) = processes.get_mut(process_id) else {
                return;
            };
            if let Some(bytes) = params
                .get("deltaBase64")
                .and_then(Value::as_str)
                .and_then(|d| STANDARD.decode(d).ok())
            {
                let buffer = if params.get("stream").and_then(Value::as_str) == Some("stderr") {
                    &mut process.stderr
                } else {
                    &mut process.stdout
                };
                let room = RUN_OUTPUT_LIMIT.saturating_sub(buffer.len());
                buffer.extend_from_slice(&bytes[..bytes.len().min(room)]);
            }
            process.thread_id
        };
        self.send_to(
            thread_id,
            &json!({ "type": "event", "threadId": thread_id, "method": "command/exec/outputDelta", "params": params }),
        );
    }

    /// Sends an environment-wide notice (one that names no thread) to every browser watching a chat in that environment.
    async fn forward_environment_event(
        &self,
        pool: &PgPool,
        environment_id: Uuid,
        method: &str,
        params: &Value,
    ) {
        let threads: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM threads WHERE environment_id = $1")
                .bind(environment_id)
                .fetch_all(pool)
                .await
                .unwrap_or_default();
        let frame = json!({ "type": "event", "environmentId": environment_id, "method": method, "params": params });
        let mut subscribers = self.subscribers.lock().expect("subscribers lock poisoned");
        // A browser watching several chats in the environment gets the notice once.
        let mut reached = std::collections::HashSet::new();
        for thread in threads {
            self.publish(thread, false, &frame);
            if let Some(list) = subscribers.get_mut(&thread) {
                list.retain(|(handle, outbound)| {
                    if !reached.insert(*handle) {
                        return true;
                    }
                    outbound.send(frame.clone()).is_ok()
                });
            }
        }
    }

    async fn forward_event(
        &self,
        pool: &PgPool,
        environment_id: Uuid,
        method: &str,
        params: &Value,
    ) {
        // Command output names its process, not its thread, so it is routed by the process.
        if method == "command/exec/outputDelta" {
            self.record_process_output(params);
            return;
        }
        // File changes name their watch, which belongs to one chat.
        if method == "fs/changed" {
            let thread = params
                .get("watchId")
                .and_then(Value::as_str)
                .and_then(|id| {
                    self.watches
                        .lock()
                        .expect("watches lock poisoned")
                        .get(id)
                        .copied()
                });
            if let Some(thread_id) = thread {
                self.send_to(thread_id, &json!({ "type": "event", "threadId": thread_id, "method": method, "params": params }));
            }
            return;
        }
        // Some notices name no thread but concern the whole environment's codex.
        if ENVIRONMENT_NOTICES.contains(&method) && params.get("threadId").is_none() {
            self.forward_environment_event(pool, environment_id, method, params)
                .await;
            return;
        }
        let Some(codex_thread_id) = params.get("threadId").and_then(Value::as_str) else {
            return;
        };
        let Some(thread_id) = self.gateway_thread(pool, codex_thread_id).await else {
            return;
        };
        if method == "mcpServer/startupStatus/updated" {
            record_connector_status(pool, thread_id, params).await;
        }
        if method == "item/completed" {
            record_tool_use(pool, thread_id, params).await;
            record_work(pool, thread_id, params).await;
            self.record_reply(pool, thread_id, params).await;
        }
        if method == "turn/diff/updated" {
            record_turn_diff(pool, thread_id, params).await;
        }
        self.send_to(
            thread_id,
            &json!({ "type": "event", "threadId": thread_id, "method": method, "params": params }),
        );
    }

    /// Reads one connection's traffic until the connection closes.
    pub async fn pump(
        self: Arc<Self>,
        pool: PgPool,
        connection: Arc<RpcConnection>,
        environment_id: Uuid,
    ) {
        self.pump_scoped(pool, connection, environment_id, false)
            .await;
    }

    pub(super) async fn pump_scoped(
        self: Arc<Self>,
        pool: PgPool,
        connection: Arc<RpcConnection>,
        environment_id: Uuid,
        pooled: bool,
    ) {
        // A reverse worker can emit events only for threads this connection started or resumed.
        let loaded = |params: &Value| {
            params
                .get("threadId")
                .and_then(Value::as_str)
                .is_some_and(|id| connection.is_thread_loaded(id))
        };
        let mut notifications = connection.subscribe();
        let mut requests = connection.subscribe_server_requests();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                event = notifications.recv() => match event {
                    Ok(event) if pooled && (!loaded(&event.params) ||
                        matches!(event.method.as_str(), "fs/changed" | "command/exec/outputDelta")) => continue,
                    Ok(event) => self.forward_event(&pool, environment_id, &event.method, &event.params).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                request = requests.recv() => match request {
                    Ok(request) if pooled && request.method != "currentTime/read" && !loaded(&request.params) => {
                        decline(&connection, &request.id, &request.method).await;
                    }
                    Ok(request) => self.handle_server_request(&pool, &connection, request).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                _ = tick.tick() => {
                    if connection.is_closed() {
                        break;
                    }
                }
            }
        }
    }
}
