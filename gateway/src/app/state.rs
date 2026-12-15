use std::{path::PathBuf, sync::Arc};

use sqlx::PgPool;

use crate::{
    runtime::{Runtime, RuntimeConfig},
    storage::ObjectStore,
    tickets::Tickets,
};

pub const DEFAULT_TURNS_PER_MINUTE: usize = 60;

#[derive(Clone)]
pub struct AppState {
    /// Fresh on process startup and shared by every clone.
    pub gateway_id: uuid::Uuid,
    pub pool: PgPool,
    pub dev_login: bool,
    pub runtime: Arc<Runtime>,
    pub tickets: Arc<Tickets>,
    /// Caps how many turns one user can create per minute.
    pub turns_per_minute: usize,
    /// Where attachment bytes are stored, under the keys recorded in the database.
    pub storage: Arc<ObjectStore>,
    /// Clone locations, the git host and the token key for code sessions.
    pub code: Arc<crate::code::CodeConfig>,
}

impl AppState {
    pub fn new(pool: PgPool, dev_login: bool, runtime_config: RuntimeConfig) -> Self {
        let runtime = Runtime::new(pool.clone(), runtime_config);
        Self {
            gateway_id: uuid::Uuid::new_v4(),
            tickets: Arc::new(Tickets(pool.clone())),
            pool,
            dev_login,
            runtime,
            turns_per_minute: DEFAULT_TURNS_PER_MINUTE,
            storage: Arc::new(ObjectStore::local("storage")),
            code: Arc::new(crate::code::CodeConfig::default()),
        }
    }

    pub fn with_storage(self, dir: PathBuf) -> Self {
        self.with_object_store(ObjectStore::local(dir))
    }

    pub fn with_object_store(mut self, store: ObjectStore) -> Self {
        self.storage = Arc::new(store);
        self
    }

    pub fn with_code(mut self, config: crate::code::CodeConfig) -> Self {
        self.code = Arc::new(config);
        self
    }

    pub fn with_turn_limit(mut self, turns_per_minute: usize) -> Self {
        self.turns_per_minute = turns_per_minute;
        self
    }
}
