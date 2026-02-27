use anyhow::Result;
use log::{info, warn};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use solana_client::rpc_client::RpcClient;
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signer},
    transaction::VersionedTransaction,
};
use std::str::FromStr;

const SOL_MINT: &str = "So11111111111111111111111111111111111111112";
const USDC_MINT: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UltraOrderRequest {
    #[serde(rename = "inputMint")]
    pub input_mint: String,
    #[serde(rename = "outputMint")]
    pub output_mint: String,
    pub amount: String,
    pub taker: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UltraOrderResponse {
    pub transaction: String,
    #[serde(rename = "requestId")]
    pub request_id: String,
    #[serde(rename = "outAmount")]
    pub out_amount: String,
    #[serde(rename = "inAmount")]
    pub in_amount: String,
    #[serde(rename = "inputMint")]
    pub input_mint: String,
    #[serde(rename = "outputMint")]
    pub output_mint: String,
    #[serde(flatten)]
    pub extra: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UltraExecuteRequest {
    #[serde(rename = "signedTransaction")]
    pub signed_transaction: String,
    #[serde(rename = "requestId")]
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UltraExecuteResponse {
    pub status: String,
    pub signature: Option<String>,
    pub slot: Option<String>,
    pub code: Option<u32>,
    #[serde(rename = "totalInputAmount")]
    pub total_input_amount: Option<String>,
    #[serde(rename = "totalOutputAmount")]
    pub total_output_amount: Option<String>,
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Value,
}

pub struct JupiterSwapper {
    http_client: Client,
    rpc_client: RpcClient,
    base_url: String,
}

impl JupiterSwapper {
    pub fn new(rpc_url: String) -> Self {
        Self {
            http_client: Client::new(),
            rpc_client: RpcClient::new(rpc_url),
            base_url: "https://lite-api.jup.ag/ultra/v1".to_string(),
        }
    }

    async fn execute_ultra_swap(
        &self,
        input_mint: &str,
        output_mint: &str,
        amount: u64,
        payer: &Keypair,
        swap_type: &str,
    ) -> Result<String> {
        let order_request = UltraOrderRequest {
            input_mint: input_mint.to_string(),
            output_mint: output_mint.to_string(),
            amount: amount.to_string(),
            taker: payer.pubkey().to_string(),
        };

        let url = format!("{}/order", self.base_url);
        let response = self
            .http_client
            .get(&url)
            .query(&order_request)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let error_text = response.text().await?;
            info!("Jup Err: {} order error status: {}", swap_type, status);
            info!("Jup Err: {} order error body: {}", swap_type, error_text);
            return Err(anyhow::anyhow!(
                "{} order failed: {}",
                swap_type,
                error_text
            ));
        }

        info!("Jup: {} order response status: {}", swap_type, status);
        let response_text = response.text().await?;
        info!("Jup: {} order response body: {}", swap_type, response_text);

        let order_response: UltraOrderResponse = match serde_json::from_str(&response_text) {
            Ok(response) => response,
            Err(e) => {
                info!("Jup ERR: {} JSON deserialization error: {}", swap_type, e);
                return Err(anyhow::anyhow!(
                    "Failed to parse {} order response: {}",
                    swap_type,
                    e
                ));
            }
        };

        use base64::Engine;
        let transaction_bytes =
            base64::engine::general_purpose::STANDARD.decode(&order_response.transaction)?;
        let mut versioned_transaction: VersionedTransaction =
            bincode::deserialize(&transaction_bytes)?;

        let message = &versioned_transaction.message;
        let message_bytes = message.serialize();
        let signature = payer.sign_message(&message_bytes);

        let payer_pubkey = payer.pubkey();
        let static_keys = message.static_account_keys();

        let signer_index = static_keys
            .iter()
            .position(|key| key == &payer_pubkey);

        match signer_index {
            Some(idx) => {
                info!("Jup: Found payer at index {} in transaction", idx);
                if idx < versioned_transaction.signatures.len() {
                    versioned_transaction.signatures[idx] = signature;
                } else {
                    return Err(anyhow::anyhow!(
                        "Payer index {} >= signatures length {}",
                        idx,
                        versioned_transaction.signatures.len()
                    ));
                }
            }
            None => {
                info!("Jup: Payer not found in account keys, using index 0");
                if versioned_transaction.signatures.is_empty() {
                    versioned_transaction.signatures = vec![signature];
                } else {
                    versioned_transaction.signatures[0] = signature;
                }
            }
        }

        let signed_transaction_bytes = bincode::serialize(&versioned_transaction)?;
        let signed_transaction_b64 =
            base64::engine::general_purpose::STANDARD.encode(&signed_transaction_bytes);

        let execute_request = UltraExecuteRequest {
            signed_transaction: signed_transaction_b64,
            request_id: order_response.request_id,
        };

        let execute_url = format!("{}/execute", self.base_url);
        let execute_response = self
            .http_client
            .post(&execute_url)
            .json(&execute_request)
            .send()
            .await?;

        let execute_status = execute_response.status();
        if !execute_status.is_success() {
            let error_text = execute_response.text().await?;
            return Err(anyhow::anyhow!(
                "{} execute failed: {}",
                swap_type,
                error_text
            ));
        }

        info!(
            "Jup: {} Execute response status: {}",
            swap_type, execute_status
        );
        let execute_text = execute_response.text().await?;
        info!("Jup: {} Execute response body: {}", swap_type, execute_text);

        let result: UltraExecuteResponse = match serde_json::from_str(&execute_text) {
            Ok(response) => response,
            Err(e) => {
                info!(
                    "Jup err: {} Execute JSON deserialization error: {}",
                    swap_type, e
                );
                return Err(anyhow::anyhow!(
                    "Failed to parse {} execute response: {}",
                    swap_type,
                    e
                ));
            }
        };

        if result.status != "Success" {
            return Err(anyhow::anyhow!(
                "{} swap failed: {}",
                swap_type,
                result.error.unwrap_or_else(|| "Unknown error".to_string())
            ));
        }

        let signature = result
            .signature
            .unwrap_or_else(|| "No signature".to_string());
        info!("Jup: {} swap success! Signature: {}", swap_type, signature);

        Ok(signature)
    }

    pub async fn swap_usdc_to_sol(
        &self,
        usdc_amount_micro: u64,
        payer: &Keypair,
        _slippage_bps: u32,
        _priority_fee_lamports: u64,
    ) -> Result<String> {
        info!(
            "Jup: Ultra USDC->SOL: {:.6} USDC",
            usdc_amount_micro as f64 / 1e6
        );

        const MAX_RETRIES: u32 = 3;
        let mut last_error = None;

        for attempt in 1..=MAX_RETRIES {
            match self.execute_ultra_swap(USDC_MINT, SOL_MINT, usdc_amount_micro, payer, "USDC->SOL").await {
                Ok(sig) => return Ok(sig),
                Err(e) => {
                    warn!("⚠️ USDC->SOL swap failed (attempt {}/{}): {}", attempt, MAX_RETRIES, e);
                    last_error = Some(e);
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("USDC->SOL swap failed")))
    }

    pub async fn swap_sol_to_usdc(
        &self,
        sol_amount_lamports: u64,
        payer: &Keypair,
        _slippage_bps: u32,
        _priority_fee_lamports: u64,
    ) -> Result<String> {
        info!(
            "Jup: Ultra SOL->USDC: {:.6} SOL",
            sol_amount_lamports as f64 / 1e9
        );

        const MAX_RETRIES: u32 = 3;
        let mut last_error = None;

        for attempt in 1..=MAX_RETRIES {
            match self.execute_ultra_swap(SOL_MINT, USDC_MINT, sol_amount_lamports, payer, "SOL->USDC").await {
                Ok(sig) => return Ok(sig),
                Err(e) => {
                    warn!("⚠️ SOL->USDC swap failed (attempt {}/{}): {}", attempt, MAX_RETRIES, e);
                    last_error = Some(e);
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("SOL->USDC swap failed")))
    }

    pub async fn get_usdc_balance(&self, wallet: &Pubkey) -> Result<u64> {
        use spl_associated_token_account::get_associated_token_address;

        let usdc_mint = Pubkey::from_str(USDC_MINT)?;
        let usdc_ata = get_associated_token_address(wallet, &usdc_mint);

        match self.rpc_client.get_token_account(&usdc_ata) {
            Ok(Some(account)) => {
                let balance: u64 = account.token_amount.amount.parse().unwrap_or(0);
                Ok(balance)
            }
            _ => Ok(0),
        }
    }

    pub async fn get_sol_balance(&self, wallet: &Pubkey) -> Result<u64> {
        match self.rpc_client.get_balance(wallet) {
            Ok(balance) => Ok(balance),
            Err(_) => Ok(0),
        }
    }

    pub async fn get_wsol_balance(&self, wallet: &Pubkey) -> Result<u64> {
        use spl_associated_token_account::get_associated_token_address;

        let wsol_mint = Pubkey::from_str(SOL_MINT)?;
        let wsol_ata = get_associated_token_address(wallet, &wsol_mint);

        match self.rpc_client.get_token_account(&wsol_ata) {
            Ok(Some(account)) => {
                let balance: u64 = account.token_amount.amount.parse().unwrap_or(0);
                Ok(balance)
            }
            _ => Ok(0),
        }
    }

    pub async fn get_sol_price_usdc(&self) -> Result<f64> {
        let sol_amount = 1_000_000_000u64;

        let order_request = UltraOrderRequest {
            input_mint: SOL_MINT.to_string(),
            output_mint: USDC_MINT.to_string(),
            amount: sol_amount.to_string(),
            taker: "11111111111111111111111111111111".to_string(),
        };

        let url = format!("{}/order", self.base_url);
        let response = self
            .http_client
            .get(&url)
            .query(&order_request)
            .send()
            .await?;

        if !response.status().is_success() {
            return Err(anyhow::anyhow!("Failed to get SOL price quote"));
        }

        let response_text = response.text().await?;
        let order_response: UltraOrderResponse = serde_json::from_str(&response_text)?;

        let usdc_micro: f64 = order_response.out_amount.parse().unwrap_or(0.0);
        let sol_lamports: f64 = order_response.in_amount.parse().unwrap_or(1_000_000_000.0);

        let price = (usdc_micro / 1e6) / (sol_lamports / 1e9);

        info!("Jupiter SOL price: ${:.2} USDC", price);
        Ok(price)
    }
}
