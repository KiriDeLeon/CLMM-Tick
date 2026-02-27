use anyhow::Result;
use log::info;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
struct AdjustShortRequest {
    sol_balance: f64,
}

#[derive(Debug, Deserialize)]
pub struct AdjustShortResponse {
    pub success: bool,
    pub message: String,
    pub adjusted: bool,
    pub order_id: Option<u64>,
    pub executed_qty: Option<String>,
    pub current_short_volume: f64,
    pub target_short_volume: f64,
}

#[derive(Debug, Deserialize)]
pub struct HealthResponse {
    pub status: String,
}

pub struct HedgeClient {
    base_url: String,
    client: reqwest::Client,
}

impl HedgeClient {
    pub fn new(base_url: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("Failed to create HTTP client");

        Self { base_url, client }
    }

    pub async fn health(&self) -> Result<bool> {
        let url = format!("{}/health", self.base_url);
        let resp = self.client.get(&url).send().await?;

        if resp.status().is_success() {
            let health: HealthResponse = resp.json().await?;
            Ok(health.status == "healthy")
        } else {
            Ok(false)
        }
    }

    pub async fn adjust_short(&self, sol_balance: f64) -> Result<AdjustShortResponse> {
        let url = format!("{}/adjust-short", self.base_url);

        info!("Hedge: adjust_short sol_balance={:.4}", sol_balance);

        let request = AdjustShortRequest { sol_balance };

        let resp = self
            .client
            .post(&url)
            .json(&request)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!("Hedge API error {}: {}", status, text));
        }

        let response: AdjustShortResponse = resp.json().await?;

        if response.adjusted {
            info!(
                "Hedge: adjusted SHORT {:.4} -> {:.4}",
                response.current_short_volume, response.target_short_volume
            );
        } else {
            info!("Hedge: no adjustment needed");
        }

        Ok(response)
    }
}
