#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    codex_gateway::app::bootstrap::run().await
}
