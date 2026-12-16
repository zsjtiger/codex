use axum::Router;

use crate::state::AppState;

mod admin;
mod artifacts;
mod attachments;
pub mod audit;
mod auth;
mod chat;
mod code;
pub mod connectors;
mod environments;
mod marketplace;
mod members;
mod memory;
mod plugins;
mod projects;
mod scheduled;
mod search;
mod skills;
mod thread_runtime;
pub mod usage;
pub mod websocket;
mod workspaces;

/// All REST routes, mounted under `/api/v1`.
pub fn router() -> Router<AppState> {
    let api = Router::new()
        .merge(auth::routes())
        .merge(admin::routes())
        .merge(admin::cluster::routes())
        .merge(admin::execution::routes())
        .merge(admin::operations::routes())
        .merge(admin::models::routes())
        .merge(workspaces::routes())
        .merge(members::routes())
        .merge(environments::routes())
        .merge(environments::codex_config::routes())
        .merge(chat::routes())
        .merge(thread_runtime::routes())
        .merge(code::routes())
        .merge(code::checkout::routes())
        .merge(code::github::routes())
        .merge(attachments::routes())
        .merge(usage::routes())
        .merge(projects::routes())
        .merge(skills::routes())
        .merge(artifacts::routes())
        .merge(search::routes())
        .merge(scheduled::routes())
        .merge(connectors::routes())
        .merge(plugins::routes())
        .merge(marketplace::routes())
        .merge(memory::routes())
        .merge(audit::routes());
    Router::new().nest("/api/v1", api)
}
