use crate::{AppState, api, cors, ws};

use axum::{Router, routing::get};

pub fn app(state: AppState) -> Router {
    let origins = cors::allowed_origins_from_env();
    Router::new()
        .merge(api::router())
        .route("/healthz", get(|| async { "ok" }))
        .route("/ws", get(ws::ws_handler))
        .with_state(state)
        .layer(axum::middleware::from_fn_with_state(
            origins.clone(),
            cors::cors,
        ))
        .layer(axum::Extension(origins))
}
