pub mod close_position;

use crate::carbon::CarbonDecoder;
pub use crate::raydium::structures::*;
use anyhow::Result;
use borsh::{to_vec, BorshSerialize};
use log::info;
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::{Keypair, Signature},
    signer::Signer,
    transaction::Transaction,
};
use spl_associated_token_account::get_associated_token_address_with_program_id;

// SPL_TOKEN_PROGRAM_ID removed - not used in close_position
use spl_token_2022::ID as TOKEN_2022_ID;

#[derive(BorshSerialize)]
pub struct ClosePositionArgs {
    // Close position has no additional args in Raydium
}
