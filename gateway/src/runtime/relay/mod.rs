//! PostgreSQL routes live frames to individual subscriptions. LISTEN wakes
//! the consumer, while periodic drains cover reconnects and missed notifications.
use crate::AppState;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgListener};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{self, Duration},
};
use uuid::Uuid;

mod commands;
pub(crate) use commands::{Command, request};

pub struct Relay(Vec<JoinHandle<()>>);
impl Drop for Relay {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

pub(super) struct Publisher {
    pub gateway: Uuid,
    tx: mpsc::Sender<Value>,
}

impl Publisher {
    pub fn send(&self, topic: Uuid, workspace: bool, frame: &Value) {
        if self
            .tx
            .try_send(json!({"topic":topic,"workspace":workspace,"frame":frame}))
            .is_err()
        {
            tracing::warn!("realtime publisher unavailable or saturated");
        }
    }
}

pub async fn start(state: &AppState) -> Result<Relay, sqlx::Error> {
    let mut listener = PgListener::connect_with(&state.pool).await?;
    listener
        .listen(&format!("gw_{}", state.gateway_id.simple()))
        .await?;
    let (tx, rx) = mpsc::channel(1024);
    state
        .runtime
        .hub()
        .publisher
        .set(Publisher {
            gateway: state.gateway_id,
            tx,
        })
        .map_err(|_| sqlx::Error::Protocol("relay already running".into()))?;
    Ok(Relay(vec![
        tokio::spawn(publish(state.pool.clone(), state.gateway_id, rx)),
        tokio::spawn(receive(state.clone(), listener)),
        tokio::spawn(cleanup(state.pool.clone())),
    ]))
}

async fn publish(pool: PgPool, origin: Uuid, mut rx: mpsc::Receiver<Value>) {
    let mut frames = Vec::with_capacity(64);
    while rx.recv_many(&mut frames, 64).await > 0 {
        // One writer per origin preserves event order. Only route to already
        // registered handles, never to all browsers on a receiving gateway.
        let result=sqlx::query(
            "WITH sent AS (
               INSERT INTO gateway_frames(gateway,handle,topic,workspace,frame)
               SELECT w.gateway,w.handle,w.topic,w.workspace,f.value->'frame'
               FROM jsonb_array_elements($1) WITH ORDINALITY AS f
               JOIN gateway_watches w ON w.topic=(f.value->>'topic')::uuid
                 AND w.workspace=(f.value->>'workspace')::boolean
               WHERE w.gateway<>$2 AND w.expires_at>now()
               ORDER BY f.ordinality RETURNING gateway)
             SELECT pg_notify('gw_'||replace(gateway::text,'-',''),'') FROM (SELECT DISTINCT gateway FROM sent) AS targets")
            .bind(sqlx::types::Json(&frames)).bind(origin).execute(&pool).await;
        if let Err(error) = result {
            tracing::warn!(%error,"realtime batch failed");
        }
        frames.clear();
    }
}

async fn receive(state: AppState, mut listener: PgListener) {
    loop {
        if let Err(error) = drain(&state).await {
            tracing::warn!(%error,"realtime inbox failed");
        }
        if let Ok(Err(error)) = time::timeout(Duration::from_secs(1), listener.recv()).await {
            tracing::warn!(%error,"realtime listener reconnecting");
            time::sleep(Duration::from_millis(300)).await;
        }
    }
}

async fn drain(state: &AppState) -> Result<(), sqlx::Error> {
    loop {
        commands::dispatch(state).await?;
        let mut rows:Vec<(i64,i64,Uuid,bool,Value)>=sqlx::query_as(
          "DELETE FROM gateway_frames WHERE seq IN (
             SELECT seq FROM gateway_frames WHERE gateway=$1 AND expires_at>now() ORDER BY seq LIMIT 256)
           RETURNING seq,handle,topic,workspace,frame")
          .bind(state.gateway_id).fetch_all(&state.pool).await?;
        let full = rows.len() == 256;
        rows.sort_unstable_by_key(|r| r.0);
        for (_, handle, topic, workspace, frame) in rows {
            state
                .runtime
                .hub()
                .deliver(topic, handle as u64, workspace, frame);
        }
        if !full {
            return Ok(());
        }
    }
}

pub fn enabled(state: &AppState) -> bool {
    state.runtime.hub().publisher.get().is_some()
}

pub async fn watch(
    state: &AppState,
    handle: u64,
    topic: Uuid,
    workspace: bool,
) -> Result<(), sqlx::Error> {
    if !enabled(state) {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO gateway_watches(gateway,handle,topic,workspace,expires_at)
        VALUES($1,$2,$3,$4,now()+interval '35 seconds')",
    )
    .bind(state.gateway_id)
    .bind(handle as i64)
    .bind(topic)
    .bind(workspace)
    .execute(&state.pool)
    .await?;
    Ok(())
}

pub async fn refresh(state: &AppState, handles: &[i64]) -> Result<(), sqlx::Error> {
    if handles.is_empty() || !enabled(state) {
        return Ok(());
    }
    let count = sqlx::query(
        "UPDATE gateway_watches SET expires_at=now()+interval '35 seconds'
        WHERE gateway=$1 AND handle=ANY($2)",
    )
    .bind(state.gateway_id)
    .bind(handles)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if count != handles.len() as u64 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

pub async fn unwatch(state: &AppState, handles: &[i64]) {
    if handles.is_empty() || !enabled(state) {
        return;
    }
    if let Err(error) =
        sqlx::query("DELETE FROM gateway_watches WHERE gateway=$1 AND handle=ANY($2)")
            .bind(state.gateway_id)
            .bind(handles)
            .execute(&state.pool)
            .await
    {
        tracing::warn!(%error,"subscription cleanup deferred");
    }
}

async fn cleanup(pool: PgPool) {
    loop {
        time::sleep(Duration::from_secs(30)).await;
        for table in [
            "gateway_frames",
            "gateway_commands",
            "gateway_approvals",
            "gateway_watches",
            "ws_tickets",
        ] {
            if let Err(error) = sqlx::query(&format!("DELETE FROM {table} WHERE expires_at<=now()"))
                .execute(&pool)
                .await
            {
                tracing::warn!(%error,"realtime cleanup failed");
            }
        }
    }
}
