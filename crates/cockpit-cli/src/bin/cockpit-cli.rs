#[tokio::main]
async fn main() -> anyhow::Result<()> {
    cockpit_cli::run().await
}
