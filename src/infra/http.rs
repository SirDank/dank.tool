use anyhow::Result;
use reqwest::Client;
use std::time::Duration;

pub fn build_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(format!("dank-tool/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()?)
}
