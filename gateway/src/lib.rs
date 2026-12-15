//! HTTP and WebSocket gateway for Codex.
pub mod api;
pub mod app;
pub mod infrastructure;
pub mod middleware;
pub mod repositories;
pub mod runtime;
pub mod services;
pub mod shared;

pub use app::{router::app, state::AppState};

// Keep existing library imports working as modules move into their owning layers.
pub use api as routes;
pub use api::websocket::{self as ws, tickets};
pub use app::{config, state};
pub use infrastructure::{github, password, providers as models, storage};
pub use middleware::{auth, authz, cors, ratelimit};
pub use services::code;
pub use shared::{error, extract, serde_helpers, validate};

pub mod audit {
    pub use crate::api::audit::*;
    pub use crate::services::audit::record;
}
