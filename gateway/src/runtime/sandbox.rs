//! Bind an execution target once. A pooled task must never fall back to a local process.
use super::{Lease, Runtime, workers};
use uuid::Uuid;

pub(super) enum SandboxExecutor {
    Direct,
    Worker(Lease),
}

impl SandboxExecutor {
    pub(super) async fn acquire(
        self,
        runtime: &Runtime,
        env: Uuid,
        endpoint: Option<&str>,
        repository: bool,
    ) -> Result<Lease, String> {
        match self {
            Self::Worker(lease) if endpoint == Some(workers::POOL) && !repository => Ok(lease),
            Self::Worker(_) => Err("pool requires a chat without a gateway repository".into()),
            Self::Direct if endpoint == Some(workers::POOL) => {
                Err("pool requires an assigned worker".into())
            }
            Self::Direct => runtime
                .lease(env, endpoint)
                .await
                .map_err(|e| e.to_string()),
        }
    }
}
