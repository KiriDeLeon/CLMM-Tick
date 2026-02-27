pub mod decrease;

pub use decrease::DecreaseLiquidityResult;
use crate::carbon::CarbonDecoder;
pub use crate::raydium::structures::*;
use anyhow::Result;
use borsh::{to_vec, BorshSerialize};
use log::{info, warn};
use solana_sdk::{
    compute_budget::ComputeBudgetInstruction,
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::{Keypair, Signature},
    signer::Signer,
    transaction::Transaction,
};
use spl_associated_token_account::get_associated_token_address_with_program_id;
use spl_token::ID as SPL_TOKEN_PROGRAM_ID;
use spl_token_2022::ID as TOKEN_2022_ID;
const DEFAULT_PRIORITY_FEE: u64 = 100_000; 
const MAX_RETRIES: u32 = 3;

#[derive(BorshSerialize)]
pub struct DecreaseLiquidityV2Args {
    pub liquidity: u128,
    pub amount_0_min: u64,
    pub amount_1_min: u64,
}

