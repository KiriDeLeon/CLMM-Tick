use anyhow::Result;
use log::info;
use native_tls::TlsConnector;
use postgres_native_tls::MakeTlsConnector;
use serde::Deserialize;

use crate::config::PredictorConfig;

#[derive(Debug, Deserialize)]
pub struct PredictionResponse {
    pub id: i64,
    pub prediction: f64,
    pub timestamp: String,
    pub data_points: i32,
    pub model_iteration: i32,
    pub created_at: String,
    pub symbol: String,
    pub timeframe: String,
    pub annualized_volatility: f64,
}

pub struct VolatilityPredictor {
    config: PredictorConfig,
    http_client: reqwest::Client,
}

impl VolatilityPredictor {
    pub fn new(config: PredictorConfig) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("Failed to create HTTP client");

        Self {
            config,
            http_client,
        }
    }

    pub async fn get_current_volatility(&self) -> Result<f64> {
        let url = format!("{}/predict5m/{}", self.config.api_url, self.config.symbol);

        let resp: PredictionResponse = self.http_client.get(&url).send().await?.json().await?;

        Ok(resp.prediction)
    }

    pub async fn get_rolling_average(&self) -> Result<f64> {
        let connector = TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .build()?;
        let connector = MakeTlsConnector::new(connector);

        let conn_str = format!(
            "host={} port={} user={} password={} dbname={} sslmode=require",
            self.config.db_host,
            self.config.db_port,
            self.config.db_user,
            self.config.db_password,
            self.config.db_name
        );

        let (client, connection) = tokio_postgres::connect(&conn_str, connector).await?;

        tokio::spawn(async move {
            if let Err(e) = connection.await {
                log::error!("Predictor DB connection error: {}", e);
            }
        });

        let row = client
            .query_one(
                "SELECT AVG(prediction) as avg_vol FROM volatility_predictions
                 WHERE symbol = $1 AND created_at > NOW() - ($2 || ' days')::INTERVAL",
                &[
                    &self.config.symbol,
                    &self.config.rolling_window_days.to_string(),
                ],
            )
            .await?;

        let avg_vol: f64 = row.get(0);
        Ok(avg_vol)
    }

    pub async fn should_provide_liquidity(&self) -> Result<bool> {
        let current = self.get_current_volatility().await?;
        let average = self.get_rolling_average().await?;

        let ratio = current / average;
        let should_provide = current > average;

        info!(
            "Volatility: current={:.6} avg={:.6} ratio={:.2} -> {}",
            current,
            average,
            ratio,
            if should_provide { "PROVIDE" } else { "SKIP" }
        );

        Ok(should_provide)
    }

    pub async fn get_volatility_info(&self) -> Result<(f64, f64, f64)> {
        let current = self.get_current_volatility().await?;
        let average = self.get_rolling_average().await?;
        let ratio = current / average;

        Ok((current, average, ratio))
    }
}
