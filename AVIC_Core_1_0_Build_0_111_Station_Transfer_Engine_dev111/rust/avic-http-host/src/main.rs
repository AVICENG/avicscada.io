use avic_http_host::{serve, HostConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = HostConfig::from_env()?;
    serve(config).await?;
    Ok(())
}
