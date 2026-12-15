//! Outbound worker sessions. Each authenticated app-server offers one execution slot.
use super::{Lease, RpcConnection, dispatch};
use crate::{AppState, auth, error::ApiError};
use axum::{
    extract::{
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::HeaderMap,
    response::Response,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
use uuid::Uuid;

pub const POOL: &str = "worker://pool";
type Key = (Uuid, String);
struct Slot {
    connection: Option<Arc<RpcConnection>>,
    job: Option<Uuid>,
}
#[derive(Default)]
pub struct Registry(Mutex<BTreeMap<Key, Slot>>);
fn lease(connection: Arc<RpcConnection>) -> Lease {
    let usage = Arc::new(super::Usage::default());
    usage.busy.store(1, std::sync::atomic::Ordering::Relaxed);
    Lease { connection, usage }
}
impl Registry {
    pub fn snapshot(&self) -> Value {
        let mut pools = json!({});
        for ((env, name), slot) in self.0.lock().unwrap().iter() {
            let group = &mut pools[env.to_string()];
            if group.is_null() {
                *group = json!([]);
            }
            group
                .as_array_mut()
                .unwrap()
                .push(json!({"name":name,"job":slot.job}));
        }
        pools
    }
    pub(super) fn running(&self, id: Uuid) -> Option<Lease> {
        self.0
            .lock()
            .unwrap()
            .values()
            .find(|s| s.job == Some(id))
            .and_then(|s| s.connection.clone().map(lease))
    }
}

pub async fn connect(
    State(state): State<AppState>,
    Path((pool, name)): Path<(Uuid, String)>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    {
        return Err(ApiError::BadRequest("invalid worker name".into()));
    }
    let token = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .filter(|t| t.starts_with("exec_"))
        .ok_or(ApiError::Unauthorized)?;
    let hash = auth::hash_token(token);
    let (env, private): (Uuid,bool) = sqlx::query_as(
        "SELECT id, private_sandboxes FROM environments WHERE executor_hash=$1 AND id=$2 AND endpoint='worker://pool'",
    )
    .bind(&hash)
    .bind(pool)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(ApiError::Unauthorized)?;
    let isolated = headers
        .get("x-baize-sandbox")
        .is_some_and(|v| v == "turn-v1");
    if isolated != private {
        return Err(ApiError::BadRequest("sandbox mode mismatch".into()));
    }
    if private {
        return Ok(ws.on_upgrade(move |socket| serve_private(state, (env, name), hash, socket)));
    }
    Ok(ws.on_upgrade(move |socket| serve(state, (env, name), hash, socket)))
}

// The worker sends a ping every 10s. A silent or blocked transport expires.
async fn bridge(
    ws: &mut WebSocket,
    input: mpsc::Sender<String>,
    mut output: mpsc::Receiver<String>,
) {
    let mut last = tokio::time::Instant::now();
    loop {
        let message = tokio::select! {
            _ = tokio::time::sleep_until(last + Duration::from_secs(35)) => break,
            frame = ws.recv() => {
                last = tokio::time::Instant::now();
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        if input.try_send(text.to_string()).is_err() { break; }
                        continue;
                    }
                    Some(Ok(Message::Ping(p))) => Message::Pong(p),
                    Some(Ok(Message::Pong(_))) => continue,
                    _ => break,
                }
            }
            out = output.recv() => match out {
                Some(text) => Message::Text(text.into()),
                None => break,
            }
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(10), ws.send(message)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}

// An idle private slot has a control socket but no running container.
async fn serve_private(state: AppState, key: Key, hash: String, mut socket: WebSocket) {
    let registry = &state.runtime.workers;
    {
        let mut slots = registry.0.lock().unwrap();
        if slots.contains_key(&key) {
            return;
        }
        slots.insert(
            key.clone(),
            Slot {
                connection: None,
                job: None,
            },
        );
    }
    let mut last = tokio::time::Instant::now();
    loop {
        match claim(&state, &key, &hash).await {
            Err(_) => break,
            Ok(Some((id, read_only))) => {
                registry.0.lock().unwrap().get_mut(&key).unwrap().job = Some(id);
                let done = tokio::select! {
                    _=authorized_until_revoked(&state,key.0,&hash)=>false,
                    result=private_turn(&state,&key,id,read_only,socket)=>result,
                };
                if !done {
                    if let Err(e) = dispatch::mark_failed(
                        &state.pool,
                        id,
                        "isolated sandbox unavailable or owner mismatch; execution not replayed",
                    )
                    .await
                    {
                        tracing::error!(%id,%e,"failed to record sandbox failure");
                    }
                }
                break;
            }
            Ok(None) => {}
        }
        tokio::select! {
            _=tokio::time::sleep(Duration::from_millis(750))=>{},
            msg=socket.recv()=>match msg {
                Some(Ok(Message::Ping(p)))=>{
                    last=tokio::time::Instant::now();
                    if !matches!(tokio::time::timeout(Duration::from_secs(5),socket.send(Message::Pong(p))).await,Ok(Ok(()))){break;}
                }
                _=>break,
            }
        }
        if last.elapsed() > Duration::from_secs(35) {
            break;
        }
    }
    registry.0.lock().unwrap().remove(&key);
}

async fn private_turn(
    state: &AppState,
    key: &Key,
    id: Uuid,
    read_only: bool,
    mut socket: WebSocket,
) -> bool {
    let Ok((owner, thread)) = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT t.created_by,t.thread_id FROM turns t JOIN threads th ON th.id=t.thread_id
         WHERE t.id=$1 AND t.created_by=th.created_by AND t.status='queued'",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await
    else {
        return false;
    };
    let frame = json!({"owner":owner,"thread":thread});
    if !matches!(
        tokio::time::timeout(
            Duration::from_secs(5),
            socket.send(Message::Text(frame.to_string().into()))
        )
        .await,
        Ok(Ok(()))
    ) {
        return false;
    }
    let (tx, rx) = mpsc::channel(256);
    let (input, frames) = mpsc::channel(4096);
    let stream = Box::pin(futures_util::stream::unfold(frames, |mut rx| async move {
        rx.recv().await.map(|v| (v, rx))
    }));
    let done = {
        let io = bridge(&mut socket, input, rx);
        tokio::pin!(io);
        let conn = tokio::select! {
            _=&mut io=>return false,
            result=tokio::time::timeout(Duration::from_secs(45),RpcConnection::from_frames(tx,stream))=>{
                let Ok(Ok(conn))=result else{return false;};
                conn
            }
        };
        state
            .runtime
            .workers
            .0
            .lock()
            .unwrap()
            .get_mut(key)
            .unwrap()
            .connection = Some(conn.clone());
        tokio::spawn(state.runtime.hub().clone().pump_scoped(
            state.pool.clone(),
            conn.clone(),
            key.0,
            true,
        ));
        tokio::select! {
            _=&mut io=>false,
            _=dispatch::run_worker_turn(state,id,read_only,lease(conn))=>true,
        }
    };
    if done {
        let _ =
            tokio::time::timeout(Duration::from_secs(2), socket.send(Message::Close(None))).await;
    }
    done
}

async fn serve(state: AppState, key: Key, hash: String, mut socket: WebSocket) {
    let (tx, rx) = mpsc::channel(256);
    let (input, frames) = mpsc::channel(4096);
    let stream = Box::pin(futures_util::stream::unfold(frames, |mut rx| async move {
        rx.recv().await.map(|v| (v, rx))
    }));
    let io = bridge(&mut socket, input, rx);
    tokio::pin!(io);
    let conn = tokio::select! {
        _ = &mut io => return,
        result = tokio::time::timeout(Duration::from_secs(15), RpcConnection::from_frames(tx, stream)) => {
            let Ok(Ok(connection)) = result else { return; };
            connection
        }
    };
    let registry = &state.runtime.workers;
    {
        let mut slots = registry.0.lock().unwrap();
        if slots.contains_key(&key) {
            return;
        }
        slots.insert(
            key.clone(),
            Slot {
                connection: Some(conn.clone()),
                job: None,
            },
        );
    }
    tokio::spawn(state.runtime.hub().clone().pump_scoped(
        state.pool.clone(),
        conn.clone(),
        key.0,
        true,
    ));
    // Never cancel a SQL claim mid-commit: finish it, then fence the disconnected slot.
    loop {
        let claim = claim(&state, &key, &hash).await;
        let Ok(job) = claim else {
            break;
        };
        if let Some((id, read_only)) = job {
            registry.0.lock().unwrap().get_mut(&key).unwrap().job = Some(id);
            let done = tokio::select! {
                biased;
                _ = &mut io => false,
                _ = authorized_until_revoked(&state, key.0, &hash) => false,
                _ = dispatch::run_worker_turn(&state, id, read_only, lease(conn.clone())) => true,
            };
            if !done {
                if let Err(e) = dispatch::mark_failed(
                    &state.pool,
                    id,
                    "worker disconnected or revoked; execution not replayed",
                )
                .await
                {
                    tracing::error!(%id,%e,"failed to record lost execution");
                }
                break;
            }
            registry.0.lock().unwrap().get_mut(&key).unwrap().job = None;
        } else {
            tokio::select! {
                _ = &mut io => break,
                _ = tokio::time::sleep(Duration::from_millis(750)) => {}
            }
        }
    }
    registry.0.lock().unwrap().remove(&key);
}

async fn authorized_until_revoked(state: &AppState, env: Uuid, hash: &str) {
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM environments WHERE id=$1 AND executor_hash=$2)",
        )
        .bind(env)
        .bind(hash)
        .fetch_one(&state.pool)
        .await;
        if !matches!(ok, Ok(true)) {
            return;
        }
    }
}

async fn claim(
    state: &AppState,
    key: &Key,
    hash: &str,
) -> Result<Option<(Uuid, bool)>, sqlx::Error> {
    let mut tx = state.pool.begin().await?;
    let (paused, read_only): (bool, bool) = sqlx::query_as(
        "SELECT dispatch_paused,turn_read_only FROM environments
         WHERE id=$1 AND executor_hash=$2 FOR SHARE",
    )
    .bind(key.0)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    if paused {
        return Ok(None);
    }
    let next: Option<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT t.id,th.id,t.created_by FROM threads th JOIN turns t ON th.id=t.thread_id
  WHERE th.environment_id=$1 AND t.status='queued' AND t.dispatch_started_at IS NULL
    AND (t.created_by IS NULL OR sandbox_available(t.created_by))
    AND (th.executor_name IS NULL OR th.executor_name=$2)
    AND NOT EXISTS (SELECT FROM turns prev WHERE prev.thread_id=th.id AND prev.seq<t.seq
                    AND prev.status IN ('queued','running'))
  ORDER BY t.created_at,t.id LIMIT 1 FOR UPDATE OF th,t SKIP LOCKED",
    )
    .bind(key.0)
    .bind(&key.1)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, thread, user)) = next else {
        return Ok(None);
    };
    // A second statement after the account lock sees other workers' committed claims.
    if let Some(user) = user {
        if sqlx::query("SELECT id FROM users WHERE id=$1 FOR NO KEY UPDATE SKIP LOCKED")
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?
            .is_none()
        {
            return Ok(None);
        }
        if !sqlx::query_scalar::<_, bool>("SELECT sandbox_available($1)")
            .bind(user)
            .fetch_one(&mut *tx)
            .await?
        {
            return Ok(None);
        }
    }
    sqlx::query("UPDATE threads SET executor_name=$2 WHERE id=$1")
        .bind(thread)
        .bind(&key.1)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE turns SET dispatch_started_at=now(),executor_name=$2 WHERE id=$1")
        .bind(id)
        .bind(&key.1)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some((id, read_only)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RuntimeConfig;

    #[sqlx::test(migrations = "./migrations")]
    async fn one_claim_per_thread_and_sticky_followups(pool: sqlx::PgPool) {
        let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
        let ws: Uuid = sqlx::query_scalar(
            "INSERT INTO workspaces(slug,name) VALUES('test','Test') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let env:Uuid=sqlx::query_scalar("INSERT INTO environments(workspace_id,name,endpoint,executor_hash) VALUES($1,'pool','worker://pool','hash') RETURNING id").bind(ws).fetch_one(&pool).await.unwrap();
        let a = (env, "a".into());
        let b = (env, "b".into());
        let thread: Uuid = sqlx::query_scalar(
            "INSERT INTO threads(workspace_id,environment_id) VALUES($1,$2) RETURNING id",
        )
        .bind(ws)
        .bind(env)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO turns(thread_id,seq,input) VALUES($1,1,'first'),($1,2,'second')")
            .bind(thread)
            .execute(&pool)
            .await
            .unwrap();
        let (one, two) = tokio::join!(claim(&state, &a, "hash"), claim(&state, &b, "hash"));
        let (one, two) = (one.unwrap(), two.unwrap());
        assert_ne!(one.is_some(), two.is_some());
        let (owner, other) = if one.is_some() { (&a, &b) } else { (&b, &a) };
        assert!(claim(&state, owner, "hash").await.unwrap().is_none());
        sqlx::query("UPDATE turns SET status='completed' WHERE seq=1")
            .execute(&pool)
            .await
            .unwrap();
        assert!(claim(&state, other, "hash").await.unwrap().is_none());
        sqlx::query("UPDATE environments SET dispatch_paused=true")
            .execute(&pool)
            .await
            .unwrap();
        assert!(claim(&state, owner, "hash").await.unwrap().is_none());
        sqlx::query("UPDATE environments SET dispatch_paused=false")
            .execute(&pool)
            .await
            .unwrap();
        assert!(claim(&state, owner, "hash").await.unwrap().is_some());
        assert_eq!(dispatch::recover(&state).await.unwrap(), 1);
        assert!(claim(&state, owner, "hash").await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn sandbox_limits_serialize_claims_and_preserve_history(pool: sqlx::PgPool) {
        let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
        let user:Uuid=sqlx::query_scalar("INSERT INTO users(email,display_name,plan_id) VALUES('one@example.org','One','free') RETURNING id").fetch_one(&pool).await.unwrap();
        sqlx::query("UPDATE account_plans SET max_sandboxes=1 WHERE id='free'")
            .execute(&pool)
            .await
            .unwrap();
        let ws: Uuid = sqlx::query_scalar(
            "INSERT INTO workspaces(slug,name) VALUES('test','Test') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let env:Uuid=sqlx::query_scalar("INSERT INTO environments(workspace_id,name,endpoint,executor_hash) VALUES($1,'pool','worker://pool','hash') RETURNING id").bind(ws).fetch_one(&pool).await.unwrap();
        for _ in 0..2 {
            sqlx::query("WITH th AS (INSERT INTO threads(workspace_id,environment_id,created_by) VALUES($1,$2,$3) RETURNING id)
                INSERT INTO turns(thread_id,created_by,seq,input) SELECT id,$3,1,'test' FROM th")
                .bind(ws).bind(env).bind(user).execute(&pool).await.unwrap();
        }
        let a = (env, "one".into());
        let b = (env, "two".into());
        let (one, two) = tokio::join!(claim(&state, &a, "hash"), claim(&state, &b, "hash"));
        assert_ne!(one.unwrap().is_some(), two.unwrap().is_some());
        sqlx::query("UPDATE turns SET status='completed',completed_at=now() WHERE executor_name IS NOT NULL").execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM turns WHERE status='completed'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE sandbox_intervals SET started=date_trunc('day',now(),'UTC')-interval '1 hour',finished=date_trunc('day',now(),'UTC')+interval '30 seconds'").execute(&pool).await.unwrap();
        let usage: (i64, i64) =
            sqlx::query_as("SELECT active,seconds::bigint FROM sandbox_usage($1)")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(usage, (0, 30));
        sqlx::query("UPDATE account_plans SET daily_sandbox_seconds=30 WHERE id='free'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(claim(&state, &a, "hash").await.unwrap().is_none());
        sqlx::query("UPDATE users SET daily_sandbox_seconds=60 WHERE id=$1")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        assert!(claim(&state, &a, "hash").await.unwrap().is_some());
    }
}
