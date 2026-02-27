use crate::notif::{telegram::TelegramConfig, NotificationLevel};
use serde::{Deserialize, Serialize};
use solana_sdk::signature::Keypair;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcConfig {
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramYamlConfig {
    pub bot_key: Option<String>,
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeConfig {
    pub k_width: f64,
    pub inner: f64,
    pub outer: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrategyConfig {
    pub tick_range: i32,
    pub hold_blocks: u64,
    pub rebalance_threshold: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BalanceConfig {
    pub volume: f64,
    pub balance_buffer: f64,
    pub buffer_solana_tx: f64, 
    pub base_fee: f64,
    pub priority_fee: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HedgeConfig {
    pub enabled: bool,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PredictorConfig {
    pub enabled: bool,
    pub api_url: String,
    pub db_host: String,
    pub db_port: u16,
    pub db_user: String,
    pub db_password: String,
    pub db_name: String,
    pub symbol: String,
    pub rolling_window_days: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub rpc: RpcConfig,
    pub wallet: String,
    pub pool: String,
    pub trade: Option<TradeConfig>,
    pub strategy: StrategyConfig,
    pub balance: BalanceConfig,
    pub telegram: Option<TelegramYamlConfig>,
    pub hedge: Option<HedgeConfig>,
    pub predictor: Option<PredictorConfig>,
}

impl Config {
    pub fn load_from_file(path: &str) -> anyhow::Result<Self> {
        let config_content = fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("Err: Failed read config {}: {}", path, e))?;

        let config: Config = serde_yaml::from_str(&config_content)
            .map_err(|e| anyhow::anyhow!("Er: Failed to parse YAML config: {}", e))?;

        Ok(config)
    }

    pub fn create_keypair(&self) -> anyhow::Result<Keypair> {
        let private_key_bytes = bs58::decode(&self.wallet)
            .into_vec()
            .map_err(|e| anyhow::anyhow!("Er: Invalid base58 private key: {}", e))?;

        if private_key_bytes.len() != 64 {
            return Err(anyhow::anyhow!(
                "Err: Invalid private key: {}",
                private_key_bytes.len()
            ));
        }

        let keypair = Keypair::from_bytes(&private_key_bytes)
            .map_err(|e| anyhow::anyhow!("Err: Failed to create keypair: {}", e))?;

        Ok(keypair)
    }

    pub fn rpc_url(&self) -> &str {
        &self.rpc.url
    }

    pub fn pool_id(&self) -> &str {
        &self.pool
    }

    pub fn volume(&self) -> f64 {
        self.balance.volume
    }

    pub fn trade_config(&self) -> Option<&TradeConfig> {
        self.trade.as_ref()
    }

    pub fn balance_config(&self) -> &BalanceConfig {
        &self.balance
    }

    pub fn strategy_config(&self) -> &StrategyConfig {
        &self.strategy
    }

    pub fn tick_range(&self) -> i32 {
        self.strategy.tick_range
    }

    pub fn hold_blocks(&self) -> u64 {
        self.strategy.hold_blocks
    }

    pub fn rebalance_threshold(&self) -> f64 {
        self.strategy.rebalance_threshold
    }

    pub fn k_width(&self) -> f64 {
        self.trade.as_ref().map(|t| t.k_width).unwrap_or(3.0)
    }

    pub fn base_fee_lamports(&self) -> u64 {
        (self.balance.base_fee * 1_000_000_000.0) as u64
    }

    pub fn priority_fee_lamports(&self) -> u64 {
        (self.balance.priority_fee * 1_000_000_000.0) as u64
    }

    pub fn get_telegram_config(&self) -> Option<TelegramConfig> {
        if let Some(telegram_yaml) = &self.telegram {
            if let (Some(bot_key), Some(channel_id)) =
                (&telegram_yaml.bot_key, &telegram_yaml.channel_id)
            {
                if !bot_key.is_empty() && !channel_id.is_empty() {
                    return Some(TelegramConfig {
                        bot_token: bot_key.clone(),
                        chat_id: channel_id.clone(),
                        enabled: true,
                        min_level: NotificationLevel::Important,
                        timeout_secs: 30,
                    });
                }
            }
        }
        None
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.rpc.url.is_empty() {
            return Err(anyhow::anyhow!("Err: RPC empty"));
        }

        if self.wallet.len() < 32 {
            return Err(anyhow::anyhow!("Err: PKey short"));
        }

        if self.pool.len() != 44 {
            return Err(anyhow::anyhow!("Err: Pool ID invalid"));
        }

        if self.volume() <= 0.0 {
            return Err(anyhow::anyhow!("Err: Volume must be > 0"));
        }

        self.create_keypair()?;

        log::info!("Configuration validation passed");
        Ok(())
    }

    pub fn get_hedge_config(&self) -> Option<&HedgeConfig> {
        self.hedge.as_ref()
    }

    pub fn get_predictor_config(&self) -> Option<&PredictorConfig> {
        self.predictor.as_ref()
    }
}

pub fn load_and_validate_config(config_path: &str) -> anyhow::Result<Config> {
    let config = Config::load_from_file(config_path)?;
    config.validate()?;
    Ok(config)
}
