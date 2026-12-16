use crate::{AppState, app, config::Config, runtime::executor};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tracing::info;
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "codex_gateway=info,tower_http=info".into()),
        )
        .init();

    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    let storage = crate::storage::ObjectStore::from_config(&config.storage).await;
    let state = AppState::new(pool, config.dev_login, config.runtime_config())
        .with_turn_limit(config.turns_per_minute)
        .with_object_store(storage)
        .with_code(config.code.clone());
    let _relay = crate::runtime::relay::start(&state).await?;
    crate::models::start(state.clone()).await?;
    state.runtime.spawn_reaper();
    crate::runtime::scheduler::spawn_scheduler(state.clone());
    let interrupted = executor::recover(&state).await?;
    executor::spawn_recovery(state.clone());
    info!(interrupted, gateway_id=%state.gateway_id, "checked execution leases");

    let listener = TcpListener::bind(&config.addr).await?;
    crate::runtime::cluster::start(&state).await?;
    info!(addr = %config.addr, dev_login = config.dev_login, local_runtime = config.codex_bin.is_some(), "gateway listening");
    axum::serve(listener, app(state)).await?;
    Ok(())
}
