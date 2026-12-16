//! Optional metrics in authenticated WebSocket pings. Plain keepalive pings
//! remain valid. Only the current session may update its own slot.
use super::Key;
use serde_json::json;
use sqlx::PgPool;
use tokio::time::{Duration, Instant};
use uuid::Uuid;

pub(super) struct Samples<'a> {
    pool: &'a PgPool,
    key: &'a Key,
    session: Uuid,
    last: Option<Instant>,
}

impl<'a> Samples<'a> {
    pub fn new(pool: &'a PgPool, key: &'a Key, session: Uuid) -> Self {
        Self {
            pool,
            key,
            session,
            last: None,
        }
    }

    pub fn observe(&mut self, payload: &[u8]) {
        if self
            .last
            .is_some_and(|last| last.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        let Some(body) = payload.strip_prefix(b"bz1:") else {
            return;
        };
        let Ok((cores, load, total, available, disk)) =
            serde_json::from_slice::<(u32, f64, u64, u64, u64)>(body)
        else {
            return;
        };
        if cores == 0 || !load.is_finite() || load < 0. || total == 0 || available > total {
            return;
        }
        self.last = Some(Instant::now());
        let metrics =
            json!({"cores":cores,"load":load,"total":total,"available":available,"disk":disk});
        let (env, name) = self.key.clone();
        let pool = self.pool.clone();
        let session = self.session;
        tokio::spawn(async move {
            if let Err(error) = sqlx::query(
                "UPDATE worker_sessions SET metrics=$4,sampled_at=now()
                WHERE environment_id=$1 AND name=$2 AND session_id=$3 AND lease_until>now()",
            )
            .bind(env)
            .bind(name)
            .bind(session)
            .bind(metrics)
            .execute(&pool)
            .await
            {
                tracing::warn!(%error,"could not save worker sample");
            }
        });
    }
}
