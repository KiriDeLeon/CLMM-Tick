use anyhow::Result;
use log::{error, info, warn};
use tokio::time::{sleep, Duration};

use crate::carbon::CarbonDecoder;
use crate::config::PredictorConfig;
use crate::csv_logger::{CsvEvent, CsvLogger};
use crate::hedge::HedgeClient;
use crate::jupiter::swap::JupiterSwapper;
use crate::notif::{
    HedgeNotification, LowVolatilityNotification, NotificationManager, NotificationType,
    PositionNotification,
};
use crate::predictor::VolatilityPredictor;
use crate::raydium::open_position::WsolInstructionBuilder;
use crate::raydium::structures::{CLMMOperations, PriceRange};
use solana_client::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Keypair;
use solana_sdk::signer::Signer;
use solana_sdk::transaction::Transaction;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq)]
pub enum OrchestratorState {
    Init,
    Deposit,
    Wait,
    Withdraw,
    Rebalance,
}

#[derive(Debug, Clone)]
pub struct PositionData {
    pub nft_mint: Pubkey,
    pub range: (i32, i32),
    pub liquidity: u128,
    pub created_at_slot: u64,
}

pub struct TenTickOrchestrator {
    state: OrchestratorState,
    position: Option<PositionData>,
    hedge_closed_for_low_volatility: bool,

    pool_id: Pubkey,
    rpc_url: String,
    liquidity_amount: f64,
    tick_range: i32,
    hold_blocks: u64,
    balance_buffer: f64,
    priority_fee_lamports: u64,
    buffer_solana_tx: f64,

    pub notification_manager: NotificationManager,
    jupiter_swapper: JupiterSwapper,
    clmm_operations: CLMMOperations,
    rpc_client: RpcClient,
    hedge_client: Option<HedgeClient>,
    predictor: Option<VolatilityPredictor>,
    csv_logger: Option<CsvLogger>,
}
impl TenTickOrchestrator {
    pub fn new(
        pool_id: Pubkey,
        rpc_url: String,
        notification_manager: NotificationManager,
        liquidity_amount: f64,
        tick_range: i32,
        hold_blocks: u64,
        balance_buffer: f64,
        priority_fee_lamports: u64,
        buffer_solana_tx: f64,
        hedge_url: Option<String>,
        predictor_config: Option<PredictorConfig>,
        log_dir: Option<String>,
    ) -> Self {
        let jupiter_swapper = JupiterSwapper::new(rpc_url.clone());
        let rpc_client = RpcClient::new(rpc_url.clone());
        let clmm_operations = CLMMOperations::new(rpc_url.clone());

        let hedge_client = hedge_url.map(|url| {
            info!("Hedge enabled: {}", url);
            HedgeClient::new(url)
        });

        let predictor = predictor_config.map(|cfg| {
            info!(
                "Predictor enabled: {} window={}d",
                cfg.api_url, cfg.rolling_window_days
            );
            VolatilityPredictor::new(cfg)
        });

        let csv_logger = log_dir.and_then(|dir| match CsvLogger::new(&dir) {
            Ok(logger) => {
                info!("CSV logger enabled: {}", dir);
                Some(logger)
            }
            Err(e) => {
                warn!("Failed to create CSV logger: {}", e);
                None
            }
        });

        Self {
            state: OrchestratorState::Init,
            position: None,
            pool_id,
            rpc_url,
            liquidity_amount,
            tick_range,
            hold_blocks,
            balance_buffer,
            priority_fee_lamports,
            buffer_solana_tx,
            notification_manager,
            jupiter_swapper,
            clmm_operations,
            rpc_client,
            hedge_client,
            predictor,
            csv_logger,
            hedge_closed_for_low_volatility: false,
        }
    }

    pub async fn run_main_loop(&mut self, payer: &Keypair) -> Result<()> {
        loop {
            let result = match self.state {
                OrchestratorState::Init => self.handle_init(payer).await,
                OrchestratorState::Deposit => self.handle_deposit(payer).await,
                OrchestratorState::Wait => self.handle_wait(payer).await,
                OrchestratorState::Withdraw => self.handle_withdraw(payer).await,
                OrchestratorState::Rebalance => self.handle_rebalance(payer).await,
            };

            if let Err(e) = result {
                error!("Error in {:?}: {}", self.state, e);
                warn!("Retrying...");
                continue;
            }

            sleep(Duration::from_secs(2)).await;
        }
    }

    async fn handle_init(&mut self, payer: &Keypair) -> Result<()> {
        let sol = self
            .jupiter_swapper
            .get_sol_balance(&payer.pubkey())
            .await? as f64
            / 1e9;

        if sol < self.buffer_solana_tx {
            warn!(
                "Native SOL low: have {:.4}, target {:.4} -> Rebalance will fix",
                sol, self.buffer_solana_tx
            );
        } else {
            info!("Init OK, native SOL={:.4}", sol);
        }

        self.state = OrchestratorState::Rebalance;
        Ok(())
    }

    async fn handle_deposit(&mut self, payer: &Keypair) -> Result<()> {
        if let Some(ref predictor) = self.predictor {
            match predictor.should_provide_liquidity().await {
                Ok(true) => {
                    info!("Volatility check passed - proceeding with deposit");
                    self.hedge_closed_for_low_volatility = false;
                }
                Ok(false) => {
                    let current = predictor.get_current_volatility().await.unwrap_or(0.0);
                    let avg = predictor.get_rolling_average().await.unwrap_or(0.0);
                    let ratio = if avg > 0.0 { current / avg } else { 0.0 };

                    info!(
                        "Volatility: current={:.6} avg={:.6} ratio={:.2} -> SKIP",
                        current, avg, ratio
                    );

                    let _ = self
                        .notification_manager
                        .send(NotificationType::LowVolatility(LowVolatilityNotification {
                            current_volatility: current,
                            average_volatility: avg,
                            ratio,
                        }))
                        .await;

                    if !self.hedge_closed_for_low_volatility {
                        info!("Volatility below average - closing hedge");

                        if let Some(ref hedge) = self.hedge_client {
                            match hedge.adjust_short(0.0).await {
                                Ok(resp) => {
                                    if resp.adjusted {
                                        info!("Hedge closed: {} -> 0", resp.current_short_volume);
                                        let _ = self
                                            .notification_manager
                                            .send(NotificationType::HedgeAdjusted(
                                                HedgeNotification {
                                                    success: true,
                                                    from_volume: resp.current_short_volume,
                                                    to_volume: 0.0,
                                                    error_message: None,
                                                },
                                            ))
                                            .await;

                                        if let Some(ref logger) = self.csv_logger {
                                            let price = self
                                                .jupiter_swapper
                                                .get_sol_price_usdc()
                                                .await
                                                .unwrap_or(0.0);
                                            let _ = logger.log(CsvEvent::HedgeClosed {
                                                price,
                                                volume: resp.current_short_volume,
                                            });
                                        }
                                    }
                                }
                                Err(e) => {
                                    warn!("Failed to close hedge: {}", e);
                                }
                            }
                        }
                        self.hedge_closed_for_low_volatility = true;
                    }

                    info!("Waiting 60s for volatility to increase...");
                    sleep(Duration::from_secs(60)).await;
                    return Ok(());
                }
                Err(e) => {
                    warn!("Predictor error: {} - proceeding anyway", e);
                }
            }
        }

        let carbon_decoder = CarbonDecoder::new(self.rpc_url.clone());
        let pool_state = carbon_decoder.get_pool_state(&self.pool_id).await?;
        let current_tick = pool_state.tick_current;

        let half_range = self.tick_range / 2;
        let lower_tick = current_tick - half_range;
        let upper_tick = current_tick + half_range;

        info!(
            "Open position: tick={} range=[{},{}]",
            current_tick, lower_tick, upper_tick
        );

        let price_range = PriceRange {
            lower_tick,
            upper_tick,
            lower_price: 1.0,
            upper_price: 2.0,
        };

        let sol_amount_lamports = (self.liquidity_amount * 1e9) as u64;
        let wallet = payer.pubkey();

        let current_wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await?;
        if current_wsol < sol_amount_lamports {
            let native_sol = self.jupiter_swapper.get_sol_balance(&wallet).await?;
            let need_to_wrap = sol_amount_lamports - current_wsol;
            let min_native_for_gas = (self.buffer_solana_tx * 1e9) as u64;

            if native_sol < need_to_wrap + min_native_for_gas {
                warn!(
                    "Insufficient native SOL for wrap: have {:.4}, need {:.4} + {:.4} gas -> Rebalance",
                    native_sol as f64 / 1e9,
                    need_to_wrap as f64 / 1e9,
                    min_native_for_gas as f64 / 1e9
                );
                self.state = OrchestratorState::Rebalance;
                return Ok(());
            }

            let wsol_mint =
                Pubkey::from_str("So11111111111111111111111111111111111111112").unwrap();
            let instructions = WsolInstructionBuilder::create_wsol_instructions(
                payer,
                &wsol_mint,
                sol_amount_lamports,
                &self.rpc_client,
            )
            .await?;

            if !instructions.is_empty() {
                info!(
                    "Pre-simulation wrap: need {:.4} wSOL, have {:.4}",
                    sol_amount_lamports as f64 / 1e9,
                    current_wsol as f64 / 1e9
                );
                let blockhash = self.rpc_client.get_latest_blockhash()?;
                let mut tx = Transaction::new_with_payer(&instructions, Some(&wallet));
                tx.sign(&[payer], blockhash);
                self.rpc_client.send_and_confirm_transaction(&tx)?;
                sleep(Duration::from_secs(2)).await;
            }
        }

        let simulation = match self
            .clmm_operations
            .simulate_open_position(&self.pool_id, &price_range, sol_amount_lamports, payer)
            .await
        {
            Ok(sim) => sim,
            Err(e) => {
                let err_str = e.to_string();
                if err_str.contains("Custom(1)") || err_str.contains("insufficient") {
                    warn!("Simulation failed (insufficient funds) -> Rebalance: {}", e);
                    self.state = OrchestratorState::Rebalance;
                    return Ok(());
                }
                return Err(e);
            }
        };

        info!(
            "Simulation: for {:.4} SOL need {:.2} USDC",
            sol_amount_lamports as f64 / 1e9,
            simulation.amount_1 as f64 / 1e6
        );

        let amount_0_max = sol_amount_lamports;
        let amount_1_max = (simulation.amount_1 as f64 * (1.0 + self.balance_buffer)) as u64;

        info!(
            "Opening with: wSOL={:.4}, USDC={:.2} (buffer={:.0}%)",
            amount_0_max as f64 / 1e9,
            amount_1_max as f64 / 1e6,
            self.balance_buffer * 100.0
        );

        let current_wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await?;
        let current_usdc = self.jupiter_swapper.get_usdc_balance(&wallet).await?;

        if current_wsol < amount_0_max {
            warn!(
                "Insufficient wSOL: have {:.4}, need {:.4} -> Rebalance",
                current_wsol as f64 / 1e9,
                amount_0_max as f64 / 1e9
            );
            self.state = OrchestratorState::Rebalance;
            return Ok(());
        }

        if current_usdc < amount_1_max {
            warn!(
                "Insufficient USDC: have {:.2}, need {:.2} -> Rebalance",
                current_usdc as f64 / 1e6,
                amount_1_max as f64 / 1e6
            );
            self.state = OrchestratorState::Rebalance;
            return Ok(());
        }

        let (signature, nft_mint) = self
            .clmm_operations
            .open_position(
                &self.pool_id,
                &price_range,
                0,
                amount_0_max,
                amount_1_max,
                payer,
                self.priority_fee_lamports,
            )
            .await?;

        info!("Position opened: {} sig={}", nft_mint, signature);

        let sol_price = self
            .jupiter_swapper
            .get_sol_price_usdc()
            .await
            .unwrap_or(0.0);
        let _ = self
            .notification_manager
            .send(NotificationType::PositionOpened(PositionNotification {
                position_type: "CLMM".to_string(),
                inner_ticks: Some((lower_tick, upper_tick)),
                outer_ticks: None,
                inner_volume: Some(self.liquidity_amount),
                outer_volume: None,
                current_price: sol_price,
            }))
            .await;

        if let Some(ref logger) = self.csv_logger {
            let native_sol = self
                .jupiter_swapper
                .get_sol_balance(&wallet)
                .await
                .unwrap_or(0) as f64
                / 1e9;
            let wsol_bal = current_wsol as f64 / 1e9;
            let usdc_bal = current_usdc as f64 / 1e6;
            let _ = logger.log(CsvEvent::LpOpened {
                sol_balance: native_sol,
                wsol_balance: wsol_bal,
                usdc_balance: usdc_bal,
                tick_lower: lower_tick,
                tick_upper: upper_tick,
                sol_deposited: amount_0_max as f64 / 1e9,
                usdc_deposited: amount_1_max as f64 / 1e6,
            });
        }

        let current_slot = self.rpc_client.get_slot()?;
        self.position = Some(PositionData {
            nft_mint,
            range: (lower_tick, upper_tick),
            liquidity: 0,
            created_at_slot: current_slot,
        });

        self.state = OrchestratorState::Wait;
        Ok(())
    }

    async fn handle_wait(&mut self, _payer: &Keypair) -> Result<()> {
        let position = self
            .position
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No position"))?;

        let target_slot = position.created_at_slot + self.hold_blocks;

        loop {
            let current = self.rpc_client.get_slot()?;
            if current >= target_slot {
                break;
            }
            sleep(Duration::from_secs(1)).await;
        }

        self.state = OrchestratorState::Withdraw;
        Ok(())
    }

    async fn handle_withdraw(&mut self, payer: &Keypair) -> Result<()> {
        let position = self
            .position
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No position"))?;
        let nft_mint = position.nft_mint;

        let carbon_decoder = CarbonDecoder::new(self.rpc_url.clone());
        let position_state = carbon_decoder.get_position_info(&nft_mint).await?;
        let liquidity = position_state.liquidity;

        info!("Withdraw: NFT={} liq={}", nft_mint, liquidity);

        let sol_price = self.jupiter_swapper.get_sol_price_usdc().await?;
        if liquidity > 0 {
            if let Ok(sim) = self
                .clmm_operations
                .simulate_decrease_liquidity(&nft_mint, liquidity, payer)
                .await
            {
                let sol_amount = sim.amount_0 as f64 / 1e9;
                let total = sol_amount + (sim.amount_1 as f64 / 1e6 / sol_price);
                info!(
                    "Simulated: SOL={:.4} USDC={:.2} total={:.4}",
                    sol_amount,
                    sim.amount_1 as f64 / 1e6,
                    total
                );

                if let Some(ref hedge) = self.hedge_client {
                    match hedge.adjust_short(sol_amount).await {
                        Ok(resp) => {
                            if resp.adjusted {
                                info!(
                                    "Hedge adjusted: {} -> {} SOL",
                                    resp.current_short_volume, resp.target_short_volume
                                );
                                let _ = self
                                    .notification_manager
                                    .send(NotificationType::HedgeAdjusted(HedgeNotification {
                                        success: true,
                                        from_volume: resp.current_short_volume,
                                        to_volume: resp.target_short_volume,
                                        error_message: None,
                                    }))
                                    .await;

                                if let Some(ref logger) = self.csv_logger {
                                    let _ = logger.log(CsvEvent::HedgeAdjusted {
                                        price: sol_price,
                                        from_volume: resp.current_short_volume,
                                        to_volume: resp.target_short_volume,
                                    });
                                }
                            }
                        }
                        Err(e) => {
                            warn!("Hedge adjust failed: {}", e);
                            let _ = self
                                .notification_manager
                                .send(NotificationType::HedgeAdjusted(HedgeNotification {
                                    success: false,
                                    from_volume: 0.0,
                                    to_volume: 0.0,
                                    error_message: Some(e.to_string()),
                                }))
                                .await;
                        }
                    }
                }

                if let Some(ref logger) = self.csv_logger {
                    let native_sol = self
                        .jupiter_swapper
                        .get_sol_balance(&payer.pubkey())
                        .await
                        .unwrap_or(0) as f64
                        / 1e9;
                    let wsol_bal = self
                        .jupiter_swapper
                        .get_wsol_balance(&payer.pubkey())
                        .await
                        .unwrap_or(0) as f64
                        / 1e9;
                    let usdc_bal = self
                        .jupiter_swapper
                        .get_usdc_balance(&payer.pubkey())
                        .await
                        .unwrap_or(0) as f64
                        / 1e6;
                    let _ = logger.log(CsvEvent::LpClosed {
                        sol_balance: native_sol,
                        wsol_balance: wsol_bal,
                        usdc_balance: usdc_bal,
                        sol_withdrawn: sol_amount,
                        usdc_withdrawn: sim.amount_1 as f64 / 1e6,
                    });
                }
            }
        }

        if liquidity > 0 {
            let sig = self
                .clmm_operations
                .decrease_and_close_position(&nft_mint, liquidity, 0, 0, payer)
                .await?;
            info!("Decreased and closed: {}", sig);
        } else {
            let sig = self
                .clmm_operations
                .close_position(&nft_mint, payer)
                .await?;
            info!("Closed: {}", sig);
        }

        sleep(Duration::from_secs(2)).await;

        self.position = None;
        self.state = OrchestratorState::Rebalance;
        Ok(())
    }

    async fn handle_rebalance(&mut self, payer: &Keypair) -> Result<()> {
        info!("Rebalance: normalizing balances...");

        let wallet = payer.pubkey();
        let volume = self.liquidity_amount;
        let gas_reserve = self.buffer_solana_tx;

        let native_sol = self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;
        let wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await? as f64 / 1e9;
        let usdc = self.jupiter_swapper.get_usdc_balance(&wallet).await? as f64 / 1e6;
        let sol_price = self.jupiter_swapper.get_sol_price_usdc().await?;

        let total_sol_value = native_sol + wsol + (usdc / sol_price);
        let min_required = volume + gas_reserve + (volume * sol_price * 0.5 / sol_price);

        info!(
            "Balances: native={:.4} wSOL={:.4} USDC={:.2} | total={:.4} SOL equiv",
            native_sol, wsol, usdc, total_sol_value
        );

        if total_sol_value < min_required {
            return Err(anyhow::anyhow!(
                "Insufficient total balance: {:.4} SOL equiv, need {:.4}",
                total_sol_value,
                min_required
            ));
        }

        let target_wsol = volume;
        let target_native = gas_reserve;
        let target_usdc_approx = volume * sol_price * (1.0 + self.balance_buffer * 2.0);

        info!(
            "Targets: wSOL={:.4}, native={:.4}, USDC~={:.2}",
            target_wsol, target_native, target_usdc_approx
        );

        let min_native_threshold = gas_reserve * 0.9;
        if native_sol < min_native_threshold {
            let sol_deficit = gas_reserve - native_sol;

            if wsol > 0.05 {
                info!(
                    "Rebalance: native SOL below buffer ({:.4} < {:.4}), unwrapping wSOL",
                    native_sol, min_native_threshold
                );
                let unwrap_ix = WsolInstructionBuilder::create_unwrap_wsol_instruction(payer)?;
                let blockhash = self.rpc_client.get_latest_blockhash()?;
                let mut tx = Transaction::new_with_payer(&[unwrap_ix], Some(&wallet));
                tx.sign(&[payer], blockhash);
                match self.rpc_client.send_and_confirm_transaction(&tx) {
                    Ok(sig) => {
                        info!("Unwrap for gas done: {}", sig);
                        sleep(Duration::from_secs(2)).await;
                    }
                    Err(e) => {
                        warn!("Unwrap for gas failed: {}", e);
                    }
                }
            } else if usdc > sol_deficit * sol_price * 1.1 {
                let usdc_to_swap = sol_deficit * sol_price * 1.1;
                info!(
                    "Rebalance: native SOL below buffer ({:.4} < {:.4}), swapping {:.2} USDC -> SOL",
                    native_sol, min_native_threshold, usdc_to_swap
                );
                match self
                    .jupiter_swapper
                    .swap_usdc_to_sol((usdc_to_swap * 1e6) as u64, payer, 100, 0)
                    .await
                {
                    Ok(sig) => {
                        info!("Swap USDC->SOL for gas done: {}", sig);
                        sleep(Duration::from_secs(2)).await;
                    }
                    Err(e) => {
                        warn!("Swap USDC->SOL for gas failed: {}", e);
                    }
                }
            } else {
                warn!(
                    "Rebalance: native SOL low ({:.4}) but no wSOL/USDC to replenish!",
                    native_sol
                );
            }

            let native_sol = self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;
            let wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await? as f64 / 1e9;
            info!(
                "After gas replenish: native={:.4} wSOL={:.4}",
                native_sol, wsol
            );
        }

        let usdc_deficit = target_usdc_approx - usdc;
        if usdc_deficit > 1.0 && wsol > target_wsol + 0.02 {
            let swap_amount = (usdc_deficit / sol_price * 1.1).min(wsol - target_wsol - 0.02);
            if swap_amount > 0.005 {
                info!("Rebalance: swap {:.4} wSOL -> USDC", swap_amount);
                match self
                    .jupiter_swapper
                    .swap_sol_to_usdc((swap_amount * 1e9) as u64, payer, 100, 0)
                    .await
                {
                    Ok(sig) => info!("Swap done: {}", sig),
                    Err(e) => warn!("Swap failed: {}", e),
                }
                sleep(Duration::from_secs(2)).await;
            }
        }

        let current_wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await? as f64 / 1e9;
        let current_native = self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;
        let current_usdc = self.jupiter_swapper.get_usdc_balance(&wallet).await? as f64 / 1e6;

        let need_wrap = current_wsol < target_wsol;
        let wrap_amount_needed = if need_wrap {
            target_wsol - current_wsol
        } else {
            0.0
        };
        let native_needed_for_wrap_and_gas = wrap_amount_needed + target_native;
        let need_more_native = current_native < native_needed_for_wrap_and_gas;

        if need_more_native && current_usdc > target_usdc_approx + 5.0 {
            let sol_deficit = native_needed_for_wrap_and_gas - current_native + 0.01;
            let usdc_to_swap =
                (sol_deficit * sol_price * 1.05).min(current_usdc - target_usdc_approx);

            if usdc_to_swap > 1.0 {
                info!(
                    "Rebalance: swap {:.2} USDC -> ~{:.4} SOL (need {:.4} for wrap+gas)",
                    usdc_to_swap,
                    usdc_to_swap / sol_price,
                    sol_deficit
                );
                match self
                    .jupiter_swapper
                    .swap_usdc_to_sol((usdc_to_swap * 1e6) as u64, payer, 100, 0)
                    .await
                {
                    Ok(sig) => info!("Swap USDC->SOL done: {}", sig),
                    Err(e) => warn!("Swap USDC->SOL failed: {}", e),
                }
                sleep(Duration::from_secs(2)).await;
            }
        }

        let current_wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await? as f64 / 1e9;
        let current_native = self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;

        if current_wsol < target_wsol && current_native > target_native + 0.005 {
            let wrap_amount =
                (target_wsol - current_wsol).min(current_native - target_native - 0.005);
            if wrap_amount > 0.01 {
                info!("Rebalance: wrap {:.4} SOL -> wSOL", wrap_amount);
                let wsol_mint =
                    Pubkey::from_str("So11111111111111111111111111111111111111112").unwrap();
                let target_wsol_lamports = (current_wsol + wrap_amount) * 1e9;
                let instructions = WsolInstructionBuilder::create_wsol_instructions(
                    payer,
                    &wsol_mint,
                    target_wsol_lamports as u64,
                    &self.rpc_client,
                )
                .await?;

                if !instructions.is_empty() {
                    let blockhash = self.rpc_client.get_latest_blockhash()?;
                    let mut tx = Transaction::new_with_payer(&instructions, Some(&wallet));
                    tx.sign(&[payer], blockhash);
                    match self.rpc_client.send_and_confirm_transaction(&tx) {
                        Ok(sig) => info!("Wrap done: {}", sig),
                        Err(e) => warn!("Wrap failed: {}", e),
                    }
                    sleep(Duration::from_secs(2)).await;
                }
            }
        }

        let current_native = self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;
        let current_wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await? as f64 / 1e9;

        if current_native < target_native && current_wsol > target_wsol + 0.02 {
            info!(
                "Rebalance: unwrap wSOL for gas (native={:.4})",
                current_native
            );
            let unwrap_ix = WsolInstructionBuilder::create_unwrap_wsol_instruction(payer)?;
            let blockhash = self.rpc_client.get_latest_blockhash()?;
            let mut tx = Transaction::new_with_payer(&[unwrap_ix], Some(&wallet));
            tx.sign(&[payer], blockhash);
            match self.rpc_client.send_and_confirm_transaction(&tx) {
                Ok(sig) => {
                    info!("Unwrap done: {}", sig);
                    sleep(Duration::from_secs(2)).await;
                    let new_native =
                        self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;
                    if new_native > target_native + target_wsol {
                        let wsol_mint =
                            Pubkey::from_str("So11111111111111111111111111111111111111112")
                                .unwrap();
                        let instructions = WsolInstructionBuilder::create_wsol_instructions(
                            payer,
                            &wsol_mint,
                            (target_wsol * 1e9) as u64,
                            &self.rpc_client,
                        )
                        .await?;
                        if !instructions.is_empty() {
                            let blockhash = self.rpc_client.get_latest_blockhash()?;
                            let mut tx = Transaction::new_with_payer(&instructions, Some(&wallet));
                            tx.sign(&[payer], blockhash);
                            let _ = self.rpc_client.send_and_confirm_transaction(&tx);
                            sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
                Err(e) => warn!("Unwrap failed: {}", e),
            }
        }

        let final_native = self.jupiter_swapper.get_sol_balance(&wallet).await? as f64 / 1e9;
        let final_wsol = self.jupiter_swapper.get_wsol_balance(&wallet).await? as f64 / 1e9;
        let final_usdc = self.jupiter_swapper.get_usdc_balance(&wallet).await? as f64 / 1e6;

        info!(
            "Rebalance done: native={:.4} wSOL={:.4} USDC={:.2}",
            final_native, final_wsol, final_usdc
        );

        self.state = OrchestratorState::Deposit;
        Ok(())
    }
}
