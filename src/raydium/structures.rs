use serde::{Deserialize, Serialize};
use solana_client::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;
use std::str::FromStr;
pub use carbon_raydium_clmm_decoder::accounts::personal_position_state::PersonalPositionState;

#[derive(Debug, Clone)]
pub struct LocalPoolState {
    pub amm_config: Pubkey,
    pub pool_creator: Pubkey,
    pub token_mint_0: Pubkey,
    pub token_mint_1: Pubkey,
    pub token_vault_0: Pubkey,
    pub token_vault_1: Pubkey,
    pub vaults: [Pubkey; 2],
    pub mint_decimals: [u8; 2],
    pub tick_spacing: u16,
    pub liquidity: u128,
    pub sqrt_price_x64: u128,
    pub tick_current: i32,
    pub protocol_fees_token_0: u64,
    pub protocol_fees_token_1: u64,
    pub swap_in_amount_token_0: u128,
    pub swap_out_amount_token_1: u128,
    pub swap_in_amount_token_1: u128,
    pub swap_out_amount_token_0: u128,
    pub status: u8,
    pub reward_infos: [LocalRewardInfo; 3],
}

#[derive(Debug, Clone, Copy)]
pub struct LocalRewardInfo {
    pub reward_state: u8,
    pub open_time: u64,
    pub end_time: u64,
    pub last_update_time: u64,
    pub emissions_per_second_x64: u128,
    pub reward_total_emissioned: u64,
    pub reward_claimed: u64,
    pub token_mint: Pubkey,
    pub token_vault: Pubkey,
    pub authority: Pubkey,
    pub reward_growth_global_x64: u128,
}

pub type PoolState = LocalPoolState;
pub type RewardInfo = LocalRewardInfo;

pub fn get_program_id() -> Pubkey {
    Pubkey::from_str("CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK").unwrap()
}

pub fn get_token_program_2022() -> Pubkey {
    Pubkey::from_str("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb").unwrap()
}

pub fn get_memo_program() -> Pubkey {
    Pubkey::from_str("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr").unwrap()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceRange {
    pub lower_tick: i32,
    pub upper_tick: i32,
    pub lower_price: f64,
    pub upper_price: f64,
}

pub struct CLMMOperations {
    pub rpc_client: RpcClient,
    pub program_id: Pubkey,
}

impl CLMMOperations {
    pub fn new(rpc_url: String) -> Self {
        let rpc_client = RpcClient::new(rpc_url);
        Self {
            rpc_client,
            program_id: get_program_id(),
        }
    }

    pub fn derive_personal_position_pda(&self, position_mint: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(&[b"position", position_mint.as_ref()], &self.program_id)
    }

    pub fn derive_protocol_position_pda(
        &self,
        pool_id: &Pubkey,
        tick_lower: i32,
        tick_upper: i32,
    ) -> (Pubkey, u8) {
        Pubkey::find_program_address(
            &[
                b"position",
                pool_id.as_ref(),
                &tick_lower.to_le_bytes(),
                &tick_upper.to_le_bytes(),
            ],
            &self.program_id,
        )
    }

    pub fn derive_tick_array_pda(&self, pool_id: &Pubkey, start_index: i32) -> (Pubkey, u8) {
        Pubkey::find_program_address(
            &[b"tick_array", pool_id.as_ref(), &start_index.to_be_bytes()],
            &self.program_id,
        )
    }

    pub fn derive_tick_array_bitmap_pda(&self, pool_id: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(
            &[b"pool_tick_array_bitmap_extension", pool_id.as_ref()],
            &self.program_id,
        )
    }
}

pub mod tick_utils {
    pub fn get_tick_array_start_index(tick_index: i32, tick_spacing: i32) -> i32 {
        let ticks_per_array = tick_spacing * 60;
        tick_index.div_euclid(ticks_per_array) * ticks_per_array
    }

    pub fn tick_to_price(tick: i32) -> f64 {
        1.0001_f64.powi(tick)
    }

    pub fn tick_to_sqrt_price(tick: i32) -> f64 {
        1.0001_f64.powf(tick as f64 / 2.0)
    }

    pub fn sqrt_price_to_real_price(
        sqrt_price_x64: u128,
        token0_decimals: u8,
        token1_decimals: u8,
    ) -> f64 {
        if sqrt_price_x64 == 0 {
            return 0.0;
        }
        let sqrt_price = sqrt_price_x64 as f64 / (2_u128.pow(64) as f64);
        let price = sqrt_price * sqrt_price;
        let decimal_adjustment = 10_f64.powi(token0_decimals as i32 - token1_decimals as i32);
        price * decimal_adjustment
    }

    #[derive(Debug, Clone)]
    pub struct PositionAmounts {
        pub amount0: f64,      // token0 amount (SOL)
        pub amount1: f64,      // token1 amount (USDC) 
        pub amount0_raw: u64,  // token0 amount in lamports
        pub amount1_raw: u64,  // token1 amount in micro-USDC
    }


    pub fn calculate_position_amounts(
        liquidity: u128,
        tick_lower: i32,
        tick_upper: i32,
        tick_current: i32,
        sqrt_price_x64: u128,
        token0_decimals: u8,
        token1_decimals: u8,
    ) -> PositionAmounts {
        if liquidity == 0 {
            return PositionAmounts {
                amount0: 0.0,
                amount1: 0.0,
                amount0_raw: 0,
                amount1_raw: 0,
            };
        }

        let liquidity_f64 = liquidity as f64;

        let sqrt_price_current = sqrt_price_x64 as f64 / (2_u128.pow(64) as f64);
        let sqrt_price_lower = tick_to_sqrt_price(tick_lower);
        let sqrt_price_upper = tick_to_sqrt_price(tick_upper);

        let (amount0_raw_f64, amount1_raw_f64) = if tick_current < tick_lower {
            let amount0 = liquidity_f64 * (1.0 / sqrt_price_lower - 1.0 / sqrt_price_upper);
            (amount0, 0.0)
        } else if tick_current >= tick_upper {
            let amount1 = liquidity_f64 * (sqrt_price_upper - sqrt_price_lower);
            (0.0, amount1)
        } else {
            let amount0 = liquidity_f64 * (1.0 / sqrt_price_current - 1.0 / sqrt_price_upper);
            let amount1 = liquidity_f64 * (sqrt_price_current - sqrt_price_lower);
            (amount0, amount1)
        };

        let amount0 = amount0_raw_f64 / 10_f64.powi(token0_decimals as i32);
        let amount1 = amount1_raw_f64 / 10_f64.powi(token1_decimals as i32);

        PositionAmounts {
            amount0,
            amount1,
            amount0_raw: amount0_raw_f64.max(0.0) as u64,
            amount1_raw: amount1_raw_f64.max(0.0) as u64,
        }
    }
}

pub fn convert_carbon_to_local_pool_state(
    carbon_pool_state: &carbon_raydium_clmm_decoder::accounts::pool_state::PoolState,
) -> PoolState {
    PoolState {
        amm_config: carbon_pool_state.amm_config,
        pool_creator: carbon_pool_state.owner,
        token_mint_0: carbon_pool_state.token_mint0,
        token_mint_1: carbon_pool_state.token_mint1,
        token_vault_0: carbon_pool_state.token_vault0,
        token_vault_1: carbon_pool_state.token_vault1,
        vaults: [
            carbon_pool_state.token_vault0,
            carbon_pool_state.token_vault1,
        ],
        mint_decimals: [9, 6], // SOL=9, USDC=6
        tick_spacing: carbon_pool_state.tick_spacing,
        liquidity: carbon_pool_state.liquidity,
        sqrt_price_x64: carbon_pool_state.sqrt_price_x64,
        tick_current: carbon_pool_state.tick_current,
        protocol_fees_token_0: 0,
        protocol_fees_token_1: 0,
        swap_in_amount_token_0: 0,
        swap_out_amount_token_1: 0,
        swap_in_amount_token_1: 0,
        swap_out_amount_token_0: 0,
        status: 1,
        reward_infos: [
            LocalRewardInfo {
                reward_state: carbon_pool_state.reward_infos[0].reward_state,
                open_time: carbon_pool_state.reward_infos[0].open_time,
                end_time: carbon_pool_state.reward_infos[0].end_time,
                last_update_time: carbon_pool_state.reward_infos[0].last_update_time,
                emissions_per_second_x64: carbon_pool_state.reward_infos[0]
                    .emissions_per_second_x64,
                reward_total_emissioned: carbon_pool_state.reward_infos[0].reward_total_emissioned,
                reward_claimed: carbon_pool_state.reward_infos[0].reward_claimed,
                token_mint: carbon_pool_state.reward_infos[0].token_mint,
                token_vault: carbon_pool_state.reward_infos[0].token_vault,
                authority: carbon_pool_state.reward_infos[0].authority,
                reward_growth_global_x64: carbon_pool_state.reward_infos[0]
                    .reward_growth_global_x64,
            },
            LocalRewardInfo {
                reward_state: carbon_pool_state.reward_infos[1].reward_state,
                open_time: carbon_pool_state.reward_infos[1].open_time,
                end_time: carbon_pool_state.reward_infos[1].end_time,
                last_update_time: carbon_pool_state.reward_infos[1].last_update_time,
                emissions_per_second_x64: carbon_pool_state.reward_infos[1]
                    .emissions_per_second_x64,
                reward_total_emissioned: carbon_pool_state.reward_infos[1].reward_total_emissioned,
                reward_claimed: carbon_pool_state.reward_infos[1].reward_claimed,
                token_mint: carbon_pool_state.reward_infos[1].token_mint,
                token_vault: carbon_pool_state.reward_infos[1].token_vault,
                authority: carbon_pool_state.reward_infos[1].authority,
                reward_growth_global_x64: carbon_pool_state.reward_infos[1]
                    .reward_growth_global_x64,
            },
            LocalRewardInfo {
                reward_state: carbon_pool_state.reward_infos[2].reward_state,
                open_time: carbon_pool_state.reward_infos[2].open_time,
                end_time: carbon_pool_state.reward_infos[2].end_time,
                last_update_time: carbon_pool_state.reward_infos[2].last_update_time,
                emissions_per_second_x64: carbon_pool_state.reward_infos[2]
                    .emissions_per_second_x64,
                reward_total_emissioned: carbon_pool_state.reward_infos[2].reward_total_emissioned,
                reward_claimed: carbon_pool_state.reward_infos[2].reward_claimed,
                token_mint: carbon_pool_state.reward_infos[2].token_mint,
                token_vault: carbon_pool_state.reward_infos[2].token_vault,
                authority: carbon_pool_state.reward_infos[2].authority,
                reward_growth_global_x64: carbon_pool_state.reward_infos[2]
                    .reward_growth_global_x64,
            },
        ],
    }
}
