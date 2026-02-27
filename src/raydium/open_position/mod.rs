pub mod open_position;

pub use open_position::OpenPositionSimulationResult;

use crate::carbon::CarbonDecoder;
pub use crate::raydium::structures::*;
use anyhow::Result;
use borsh::{to_vec, BorshSerialize};
use log::info;
use solana_client::rpc_client::RpcClient;
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::{Keypair, Signature},
    signer::Signer,
    system_instruction,
    transaction::Transaction,
};
use std::str::FromStr;

use spl_associated_token_account::{
    get_associated_token_address, get_associated_token_address_with_program_id,
    id as ata_program_id,
};
use spl_token::{instruction::sync_native, ID as SPL_TOKEN_PROGRAM_ID};
use spl_token_2022::ID as TOKEN_2022_ID;

pub const SOL_MINT: &str = "So11111111111111111111111111111111111111112";
pub const WSOL_RENT_LAMPORTS: u64 = 2039280;

#[derive(BorshSerialize)]
pub struct OpenPositionWithToken22NftArgs {
    pub tick_lower_index: i32,
    pub tick_upper_index: i32,
    pub tick_array_lower_start_index: i32,
    pub tick_array_upper_start_index: i32,
    pub liquidity: u128,
    pub amount_0_max: u64,
    pub amount_1_max: u64,
    pub with_metadata: bool,
    pub base_flag: Option<bool>,
}
pub struct WsolInstructionBuilder;

impl WsolInstructionBuilder {
    pub async fn create_wsol_instructions(
        payer: &Keypair,
        token_mint: &Pubkey,
        wsol_amount: u64,
        rpc_client: &RpcClient,
    ) -> Result<Vec<Instruction>> {
        let mut instructions = Vec::new();

        if token_mint.to_string() != SOL_MINT {
            return Ok(instructions);
        }

        let wsol_account = get_associated_token_address(&payer.pubkey(), token_mint);

        let current_wsol_balance = match rpc_client.get_token_account(&wsol_account) {
            Ok(Some(token_account)) => {
                let balance = token_account
                    .token_amount
                    .amount
                    .parse::<u64>()
                    .unwrap_or(0);
                balance
            }
            _ => {
                info!("WSOL: Balance WSOL 0");

                0
            }
        };

        if current_wsol_balance >= wsol_amount {
            info!("WSOL: Balance OK");
            return Ok(instructions);
        }

        let amount_to_swap = wsol_amount - current_wsol_balance;

        let create_ata_ix =
            spl_associated_token_account::instruction::create_associated_token_account_idempotent(
                &payer.pubkey(),
                &payer.pubkey(),
                token_mint,
                &spl_token::id(),
            );
        instructions.push(create_ata_ix);

        let transfer_ix =
            system_instruction::transfer(&payer.pubkey(), &wsol_account, amount_to_swap);
        instructions.push(transfer_ix);

        let sync_ix = sync_native(&SPL_TOKEN_PROGRAM_ID, &wsol_account)?;
        instructions.push(sync_ix);

        Ok(instructions)
    }

    pub fn create_unwrap_wsol_instruction(
        payer: &Keypair,
    ) -> Result<Instruction> {
        let wsol_mint = Pubkey::from_str(SOL_MINT).unwrap();
        let wsol_account = get_associated_token_address(&payer.pubkey(), &wsol_mint);

        let close_ix = spl_token::instruction::close_account(
            &SPL_TOKEN_PROGRAM_ID,
            &wsol_account,
            &payer.pubkey(), 
            &payer.pubkey(), 
            &[],
        )?;

        Ok(close_ix)
    }
}

pub struct OpenPositionValidator;

impl OpenPositionValidator {
    pub fn validate_price_range(price_range: &PriceRange) -> Result<()> {
        if price_range.lower_tick >= price_range.upper_tick {
            return Err(anyhow::anyhow!(
                "Invalid tick range: lower_tick ({}) >= upper_tick ({})",
                price_range.lower_tick,
                price_range.upper_tick
            ));
        }

        if price_range.lower_price >= price_range.upper_price {
            return Err(anyhow::anyhow!(
                "Invalid price range: lower_price ({}) >= upper_price ({})",
                price_range.lower_price,
                price_range.upper_price
            ));
        }

        Ok(())
    }

    pub fn validate_liquidity_params(
        liquidity_amount: u128,
        amount_0_max: u64,
        amount_1_max: u64,
    ) -> Result<()> {
        if liquidity_amount == 0 && amount_0_max == 0 && amount_1_max == 0 {
            return Err(anyhow::anyhow!(
                "Cannot have liquidity = 0 with both amount_0_max and amount_1_max = 0"
            ));
        }

        Ok(())
    }

    pub fn validate_open_position_params(
        price_range: &PriceRange,
        liquidity_amount: u128,
        amount_0_max: u64,
        amount_1_max: u64,
    ) -> Result<()> {
        Self::validate_price_range(price_range)?;
        Self::validate_liquidity_params(liquidity_amount, amount_0_max, amount_1_max)?;
        Ok(())
    }
}

pub use crate::raydium::decrease::convert_carbon_to_local_pool_state;
