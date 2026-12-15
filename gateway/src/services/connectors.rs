/// Where the provider sends the browser after sign-in. The gateway forwards it to codex.
pub const CALLBACK_PATH: &str = "/api/v1/connectors/oauth/callback";

/// The gateway's public address, from `GATEWAY_PUBLIC_URL`. Without it, OAuth sign-in is off.
pub fn public_base() -> Option<String> {
    std::env::var("GATEWAY_PUBLIC_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
}

/// The fixed port codex's local OAuth listener uses on the runtime host.
pub fn callback_port() -> u16 {
    std::env::var("GATEWAY_OAUTH_CALLBACK_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(17600)
}
