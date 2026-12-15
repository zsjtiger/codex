//! Optional local Responses relay. Provider credentials stay in the gateway.
use crate::{AppState, auth, code, services::models::providers};
use axum::{
    Router,
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, OnceLock},
    time::Duration,
};
use uuid::Uuid;

struct Relay {
    base: String,
    seed: String,
}
static RELAY: OnceLock<Relay> = OnceLock::new();
static ACTIVE: LazyLock<Mutex<HashMap<Uuid, (String, String)>>> = LazyLock::new(Default::default);
pub fn enabled() -> bool {
    RELAY.get().is_some()
}
pub async fn start(state: AppState) -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("GATEWAY_MANAGED_MODELS").as_deref() != Ok("1") {
        return Ok(());
    }
    if state.code.key.is_none() || providers().is_empty() {
        return Err("managed models need GATEWAY_SECRET_KEY and HTTPS provider bases".into());
    }
    let mut builder = reqwest::Client::builder();
    if let Some(path) = std::env::var_os("GATEWAY_MODEL_CA") {
        let cert = reqwest::Certificate::from_pem(&std::fs::read(path)?)?;
        builder = builder.add_root_certificate(cert);
    }
    let client = builder
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(180))
        .build()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let relay = Relay {
        base: format!("http://{}/v1", listener.local_addr()?),
        seed: auth::new_token(),
    };
    RELAY.set(relay).map_err(|_| "relay already running")?;
    let app = Router::new()
        .route("/v1/responses", post(forward))
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .with_state((state, client));
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(%e,"model relay stopped");
        }
    });
    Ok(())
}
fn token(env: Uuid) -> String {
    auth::hash_token(&format!("{}:{env}", RELAY.get().unwrap().seed))
}
pub fn configure(command: &mut tokio::process::Command, env: Uuid) {
    if let Some(relay) = RELAY.get() {
        command.env("BAIZE_RELAY_TOKEN", token(env));
        for setting in [
            "model_provider=\"baize\"".to_string(),
            format!(
                "model_providers.baize={{name=\"Baize\",base_url=\"{}\",wire_api=\"responses\",env_key=\"BAIZE_RELAY_TOKEN\"}}",
                relay.base
            ),
        ] {
            command.arg("-c").arg(setting);
        }
    }
}

pub struct Grant(Uuid);
impl Drop for Grant {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().remove(&self.0);
    }
}
pub fn grant(turn: Uuid, env: Uuid, model: &str) -> Grant {
    ACTIVE
        .lock()
        .unwrap()
        .insert(turn, (format!("Bearer {}", token(env)), model.into()));
    Grant(turn)
}

#[derive(sqlx::FromRow)]
struct Credential {
    id: Uuid,
    provider: String,
    encrypted: Vec<u8>,
    nonce: Vec<u8>,
}
async fn forward(
    State((state, client)): State<(AppState, reqwest::Client)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, StatusCode> {
    let bearer = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    #[derive(serde::Deserialize)]
    struct Request {
        model: String,
    }
    let Request { model } = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !ACTIVE
        .lock()
        .unwrap()
        .values()
        .any(|(t, m)| t == bearer && m == &model)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let rows: Vec<Credential> = sqlx::query_as(
        "SELECT k.id,k.provider,k.encrypted,k.nonce FROM model_keys k
         JOIN managed_models m USING(model)
         WHERE k.model=$1 AND m.enabled AND k.provider=ANY($2) ORDER BY k.created_at,k.id",
    )
    .bind(&model)
    .bind(providers())
    .fetch_all(&state.pool)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let secret = state
        .code
        .key
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    send(&client, secret, model, body, rows).await
}

async fn send(
    client: &reqwest::Client,
    secret: &[u8; 32],
    model: String,
    body: axum::body::Bytes,
    rows: Vec<Credential>,
) -> Result<Response, StatusCode> {
    let mut failure = StatusCode::SERVICE_UNAVAILABLE;
    for row in rows {
        let Ok(plain) = code::open(secret, &row.encrypted, &row.nonce) else {
            continue;
        };
        let Ok((id, name, base, key)) =
            serde_json::from_str::<(Uuid, String, String, String)>(&plain)
        else {
            continue;
        };
        if (id, &name, &base) != (row.id, &model, &row.provider) {
            continue;
        }
        let response = client
            .post(format!("{base}/responses"))
            .bearer_auth(key)
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await;
        let upstream = match response {
            Ok(r) => r,
            Err(e) if e.is_connect() => {
                failure = StatusCode::BAD_GATEWAY;
                continue;
            }
            Err(_) => return Err(StatusCode::BAD_GATEWAY),
        };
        let status = upstream.status();
        if status.is_server_error() || matches!(status.as_u16(), 401 | 403 | 429) {
            failure = if status.as_u16() == 429 {
                status
            } else {
                StatusCode::BAD_GATEWAY
            };
            continue;
        }
        if !status.is_success() {
            return Err(if status.is_client_error() {
                status
            } else {
                StatusCode::BAD_GATEWAY
            });
        }
        let mut builder = Response::builder().status(status);
        if let Some(content) = upstream.headers().get("content-type") {
            builder = builder.header("content-type", content);
        }
        let chunks = futures_util::stream::try_unfold(upstream, |mut r| async move {
            r.chunk().await.map(|b| b.map(|bytes| (bytes, r)))
        });
        return builder
            .body(Body::from_stream(chunks))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
    }
    Err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn retries_rate_limit_then_streams_second_key() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/responses",
            post(|headers: HeaderMap| async move {
                match headers["authorization"].to_str().unwrap() {
                    "Bearer first" => (StatusCode::TOO_MANY_REQUESTS, "not forwarded"),
                    "Bearer second" => (StatusCode::OK, "data: ok\n\n"),
                    _ => panic!(),
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = code::CodeConfig {
            key: Some([7; 32]),
            ..Default::default()
        };
        let rows = ["first", "second"]
            .into_iter()
            .map(|key| {
                let id = Uuid::new_v4();
                let (encrypted, nonce) = code::encrypt_token(
                    &config,
                    &serde_json::json!([id, "demo", provider, key]).to_string(),
                )
                .unwrap();
                Credential {
                    id,
                    encrypted,
                    nonce,
                    provider: provider.clone(),
                }
            })
            .collect();
        let response = send(
            &reqwest::Client::builder().no_proxy().build().unwrap(),
            &[7; 32],
            "demo".into(),
            "{}".into(),
            rows,
        )
        .await
        .unwrap();
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 100)
                .await
                .unwrap(),
            "data: ok\n\n"
        );
        server.abort();
    }
}
