use super::*;
use log::warn;
use solana_client::rpc_config::RpcSimulateTransactionConfig;
use solana_sdk::commitment_config::CommitmentConfig;
use solana_sdk::compute_budget::ComputeBudgetInstruction;
use spl_associated_token_account::get_associated_token_address;
use std::str::FromStr;

#[derive(Debug, Clone)]
pub struct OpenPositionSimulationResult {
    pub amount_0: u64, 
    pub amount_1: u64, 
}

impl CLMMOperations {
    pub async fn simulate_open_position(
        &self,
        pool_id: &Pubkey,
        price_range: &PriceRange,
        sol_amount_lamports: u64, 
        payer: &Keypair,
    ) -> Result<OpenPositionSimulationResult> {
        info!(
            "Simulating open position: {:.4} SOL in range {} to {}",
            sol_amount_lamports as f64 / 1e9,
            price_range.lower_tick,
            price_range.upper_tick
        );

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let carbon_pool_state = carbon_decoder.get_pool_state(pool_id).await?;
        let pool_state = convert_carbon_to_local_pool_state(&carbon_pool_state);

        let position_nft_mint = Keypair::new();
        let position_nft_owner = payer.pubkey();

        let position_nft_account = get_associated_token_address_with_program_id(
            &position_nft_owner,
            &position_nft_mint.pubkey(),
            &TOKEN_2022_ID,
        );
        let (personal_position, _) = self.derive_personal_position_pda(&position_nft_mint.pubkey());

        let (protocol_position, _) = self.derive_protocol_position_pda(
            pool_id,
            price_range.lower_tick,
            price_range.upper_tick,
        );

        let user_token_0_account =
            get_associated_token_address(&payer.pubkey(), &pool_state.token_mint_0);
        let user_token_1_account =
            get_associated_token_address(&payer.pubkey(), &pool_state.token_mint_1);

        let tick_spacing = pool_state.tick_spacing as i32;
        let ticks_per_array = tick_spacing * 60;
        let tick_array_lower_start =
            price_range.lower_tick.div_euclid(ticks_per_array) * ticks_per_array;
        let tick_array_upper_start =
            price_range.upper_tick.div_euclid(ticks_per_array) * ticks_per_array;

        let (tick_array_lower, _) = self.derive_tick_array_pda(pool_id, tick_array_lower_start);
        let (tick_array_upper, _) = self.derive_tick_array_pda(pool_id, tick_array_upper_start);

        let vault0_mint = pool_state.token_mint_0;
        let vault1_mint = pool_state.token_mint_1;

        let mut accounts = vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new_readonly(position_nft_owner, false),
            AccountMeta::new(position_nft_mint.pubkey(), true),
            AccountMeta::new(position_nft_account, false),
            AccountMeta::new(*pool_id, false),
            AccountMeta::new_readonly(protocol_position, false),
            AccountMeta::new(tick_array_lower, false),
            AccountMeta::new(tick_array_upper, false),
            AccountMeta::new(personal_position, false),
            AccountMeta::new(user_token_0_account, false),
            AccountMeta::new(user_token_1_account, false),
            AccountMeta::new(pool_state.token_vault_0, false),
            AccountMeta::new(pool_state.token_vault_1, false),
            AccountMeta::new_readonly(solana_sdk::sysvar::rent::id(), false),
            AccountMeta::new_readonly(solana_sdk::system_program::id(), false),
            AccountMeta::new_readonly(SPL_TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(ata_program_id(), false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
            AccountMeta::new_readonly(vault0_mint, false),
            AccountMeta::new_readonly(vault1_mint, false),
        ];

        let (tick_array_bitmap_extension, _) = self.derive_tick_array_bitmap_pda(pool_id);
        accounts.push(AccountMeta::new(tick_array_bitmap_extension, false));

        let instruction_discriminator: [u8; 8] = [77, 255, 174, 82, 125, 29, 201, 46];

        let args = OpenPositionWithToken22NftArgs {
            tick_lower_index: price_range.lower_tick,
            tick_upper_index: price_range.upper_tick,
            tick_array_lower_start_index: tick_array_lower_start,
            tick_array_upper_start_index: tick_array_upper_start,
            liquidity: 0, 
            amount_0_max: sol_amount_lamports, 
            amount_1_max: u64::MAX / 2,
            with_metadata: true,
            base_flag: Some(true),
        };

        let args_serialized = to_vec(&args)?;
        let mut instruction_data = instruction_discriminator.to_vec();
        instruction_data.extend_from_slice(&args_serialized);

        let instruction = Instruction {
            program_id: self.program_id,
            accounts,
            data: instruction_data,
        };

        let balance_0_before = self
            .rpc_client
            .get_token_account_balance(&user_token_0_account)
            .map(|b| b.amount.parse::<u64>().unwrap_or(0))
            .unwrap_or(0);
        let balance_1_before = self
            .rpc_client
            .get_token_account_balance(&user_token_1_account)
            .map(|b| b.amount.parse::<u64>().unwrap_or(0))
            .unwrap_or(0);

        let mut transaction = Transaction::new_with_payer(&[instruction], Some(&payer.pubkey()));
        let recent_blockhash = self.rpc_client.get_latest_blockhash()?;
        transaction.sign(&[payer, &position_nft_mint], recent_blockhash);

        // Simulate transaction
        let config = RpcSimulateTransactionConfig {
            sig_verify: false,
            replace_recent_blockhash: true,
            commitment: Some(CommitmentConfig::processed()),
            accounts: Some(solana_client::rpc_config::RpcSimulateTransactionAccountsConfig {
                encoding: Some(solana_account_decoder::UiAccountEncoding::Base64),
                addresses: vec![
                    user_token_0_account.to_string(),
                    user_token_1_account.to_string(),
                ],
            }),
            ..Default::default()
        };

        let sim_result = self.rpc_client.simulate_transaction_with_config(&transaction, config)?;

        if let Some(err) = sim_result.value.err {
            return Err(anyhow::anyhow!("Open position simulation failed: {:?}", err));
        }

        let mut amount_0: u64 = 0;
        let mut amount_1: u64 = 0;

        if let Some(accounts) = sim_result.value.accounts {
            if let Some(Some(account_0)) = accounts.get(0) {
                if let Some(data) = &account_0.data.decode() {
                    if data.len() >= 72 {
                        let balance_after = u64::from_le_bytes(data[64..72].try_into().unwrap());
                        amount_0 = balance_0_before.saturating_sub(balance_after);
                    }
                }
            }
            if let Some(Some(account_1)) = accounts.get(1) {
                if let Some(data) = &account_1.data.decode() {
                    if data.len() >= 72 {
                        let balance_after = u64::from_le_bytes(data[64..72].try_into().unwrap());
                        amount_1 = balance_1_before.saturating_sub(balance_after);
                    }
                }
            }
        }

        info!(
            "Open position simulation: wSOL={} lamports ({:.4} SOL), USDC={} micro ({:.2} USDC)",
            amount_0,
            amount_0 as f64 / 1e9,
            amount_1,
            amount_1 as f64 / 1e6
        );

        Ok(OpenPositionSimulationResult { amount_0, amount_1 })
    }

    pub async fn open_position(
        &self,
        pool_id: &Pubkey,
        price_range: &PriceRange,
        liquidity_amount: u128,
        amount_0_max: u64,
        amount_1_max: u64,
        payer: &Keypair,
        priority_fee_lamports: u64,
    ) -> Result<(Signature, Pubkey)> {
        info!(
            "Opening position: liquidity {} in range {} to {}",
            liquidity_amount, price_range.lower_tick, price_range.upper_tick
        );

        OpenPositionValidator::validate_open_position_params(
            price_range,
            liquidity_amount,
            amount_0_max,
            amount_1_max,
        )?;

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let carbon_pool_state = carbon_decoder.get_pool_state(pool_id).await?;
        let pool_state = convert_carbon_to_local_pool_state(&carbon_pool_state);

        let position_nft_mint = Keypair::new();
        let position_nft_owner = payer.pubkey();

        let position_nft_account = get_associated_token_address_with_program_id(
            &position_nft_owner,
            &position_nft_mint.pubkey(),
            &TOKEN_2022_ID,
        );
        let (personal_position, _) = self.derive_personal_position_pda(&position_nft_mint.pubkey());

        let (protocol_position, _) = self.derive_protocol_position_pda(
            pool_id,
            price_range.lower_tick,
            price_range.upper_tick,
        );

        let user_token_0_account =
            get_associated_token_address(&payer.pubkey(), &pool_state.token_mint_0);
        let user_token_1_account =
            get_associated_token_address(&payer.pubkey(), &pool_state.token_mint_1);

        let _usdc_account_info = self.rpc_client.get_account(&user_token_1_account);

        let tick_spacing = pool_state.tick_spacing as i32;
        let ticks_per_array = tick_spacing * 60;
        let tick_array_lower_start =
            price_range.lower_tick.div_euclid(ticks_per_array) * ticks_per_array;
        let tick_array_upper_start =
            price_range.upper_tick.div_euclid(ticks_per_array) * ticks_per_array;

        let (tick_array_lower, _) = self.derive_tick_array_pda(pool_id, tick_array_lower_start);
        let (tick_array_upper, _) = self.derive_tick_array_pda(pool_id, tick_array_upper_start);

        let vault0_mint = pool_state.token_mint_0;
        let vault1_mint = pool_state.token_mint_1;

        let mut accounts = vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new_readonly(position_nft_owner, false),
            AccountMeta::new(position_nft_mint.pubkey(), true),
            AccountMeta::new(position_nft_account, false),
            AccountMeta::new(*pool_id, false),
            AccountMeta::new_readonly(protocol_position, false),
            AccountMeta::new(tick_array_lower, false),
            AccountMeta::new(tick_array_upper, false),
            AccountMeta::new(personal_position, false),
            AccountMeta::new(user_token_0_account, false),
            AccountMeta::new(user_token_1_account, false),
            AccountMeta::new(pool_state.token_vault_0, false),
            AccountMeta::new(pool_state.token_vault_1, false),
            AccountMeta::new_readonly(solana_sdk::sysvar::rent::id(), false),
            AccountMeta::new_readonly(solana_sdk::system_program::id(), false),
            AccountMeta::new_readonly(SPL_TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(ata_program_id(), false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
            AccountMeta::new_readonly(vault0_mint, false),
            AccountMeta::new_readonly(vault1_mint, false),
        ];

        let (tick_array_bitmap_extension, _) = self.derive_tick_array_bitmap_pda(pool_id);
        accounts.push(AccountMeta::new(tick_array_bitmap_extension, false));

        if price_range.lower_tick >= price_range.upper_tick {
            return Err(anyhow::anyhow!(
                "Invalid tick range: {} >= {}",
                price_range.lower_tick,
                price_range.upper_tick
            ));
        }

        let instruction_discriminator: [u8; 8] = [77, 255, 174, 82, 125, 29, 201, 46];

        let args = OpenPositionWithToken22NftArgs {
            tick_lower_index: price_range.lower_tick,
            tick_upper_index: price_range.upper_tick,
            tick_array_lower_start_index: tick_array_lower_start,
            tick_array_upper_start_index: tick_array_upper_start,
            liquidity: liquidity_amount,
            amount_0_max: amount_0_max,
            amount_1_max: amount_1_max,
            with_metadata: true,
            base_flag: Some(true),
        };

        let args_serialized = to_vec(&args)?;
        let mut instruction_data = instruction_discriminator.to_vec();
        instruction_data.extend_from_slice(&args_serialized);

        let main_instruction = Instruction {
            program_id: self.program_id,
            accounts,
            data: instruction_data,
        };

        let priority_fee_ix = ComputeBudgetInstruction::set_compute_unit_price(
            if priority_fee_lamports > 0 { priority_fee_lamports } else { 100_000 }
        );
        let compute_limit_ix = ComputeBudgetInstruction::set_compute_unit_limit(400_000);  

        let all_instructions = vec![priority_fee_ix, compute_limit_ix, main_instruction];

        let recent_blockhash = self.rpc_client.get_latest_blockhash()?;

        let mut transaction = Transaction::new_with_payer(&all_instructions, Some(&payer.pubkey()));
        transaction.sign(&[payer, &position_nft_mint], recent_blockhash);

        match self.rpc_client.send_and_confirm_transaction(&transaction) {
            Ok(signature) => Ok((signature, position_nft_mint.pubkey())),
            Err(error) => {
                let error_string = error.to_string();

                if error_string.contains("custom program error: 0x1785")
                    && error_string.contains("Left:")
                    && error_string.contains("Right:")
                {
                    if let Some(exact_usdc) = Self::extract_right_value_from_error(&error_string) {
                        let buffered_usdc = (exact_usdc as f64 * 1.01) as u64;

                        let usdc_mint = Pubkey::from_str("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v").unwrap();
                        let usdc_ata = get_associated_token_address(&payer.pubkey(), &usdc_mint);
                        if let Ok(Some(usdc_account)) = self.rpc_client.get_token_account(&usdc_ata) {
                            let usdc_balance: u64 = usdc_account.token_amount.amount.parse().unwrap_or(0);
                            if usdc_balance < buffered_usdc {
                                return Err(anyhow::anyhow!(
                                    "Insufficient USDC: have {:.2}, need {:.2}",
                                    usdc_balance as f64 / 1e6,
                                    buffered_usdc as f64 / 1e6
                                ));
                            }
                        }

                        return self
                            .retry_open_position_with_exact_amount(
                                pool_id,
                                price_range,
                                liquidity_amount,
                                amount_0_max,
                                buffered_usdc,
                                payer,
                                priority_fee_lamports,
                            )
                            .await;
                    }
                }

                Err(error.into())
            }
        }
    }

    fn extract_right_value_from_error(error_message: &str) -> Option<u64> {
        for line in error_message.lines() {
            if line.contains("Program log: Right:") {
                if let Some(right_part) = line.split("Right:").nth(1) {
                    if let Ok(value) = right_part.trim().parse::<u64>() {
                        return Some(value);
                    }
                }
            }
        }
        None
    }

    async fn retry_open_position_with_exact_amount(
        &self,
        pool_id: &Pubkey,
        price_range: &PriceRange,
        liquidity_amount: u128,
        amount_0_max: u64,
        exact_amount_1_max: u64,
        payer: &Keypair,
        priority_fee_lamports: u64,
    ) -> Result<(Signature, Pubkey)> {
        OpenPositionValidator::validate_open_position_params(
            price_range,
            liquidity_amount,
            amount_0_max,
            exact_amount_1_max,
        )?;

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let carbon_pool_state = carbon_decoder.get_pool_state(pool_id).await?;
        let pool_state = convert_carbon_to_local_pool_state(&carbon_pool_state);

        let position_nft_mint = Keypair::new();
        let position_nft_owner = payer.pubkey();

        let position_nft_account = get_associated_token_address_with_program_id(
            &position_nft_owner,
            &position_nft_mint.pubkey(),
            &TOKEN_2022_ID,
        );
        let (personal_position, _) = self.derive_personal_position_pda(&position_nft_mint.pubkey());

        let (protocol_position, _) = self.derive_protocol_position_pda(
            pool_id,
            price_range.lower_tick,
            price_range.upper_tick,
        );

        let user_token_0_account =
            get_associated_token_address(&payer.pubkey(), &pool_state.token_mint_0);
        let user_token_1_account =
            get_associated_token_address(&payer.pubkey(), &pool_state.token_mint_1);

        let tick_spacing = pool_state.tick_spacing as i32;
        let ticks_per_array = tick_spacing * 60;
        let tick_array_lower_start =
            price_range.lower_tick.div_euclid(ticks_per_array) * ticks_per_array;
        let tick_array_upper_start =
            price_range.upper_tick.div_euclid(ticks_per_array) * ticks_per_array;

        let (tick_array_lower, _) = self.derive_tick_array_pda(pool_id, tick_array_lower_start);
        let (tick_array_upper, _) = self.derive_tick_array_pda(pool_id, tick_array_upper_start);

        let vault0_mint = pool_state.token_mint_0;
        let vault1_mint = pool_state.token_mint_1;

        let mut accounts = vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new_readonly(position_nft_owner, false),
            AccountMeta::new(position_nft_mint.pubkey(), true),
            AccountMeta::new(position_nft_account, false),
            AccountMeta::new(*pool_id, false),
            AccountMeta::new_readonly(protocol_position, false),
            AccountMeta::new(tick_array_lower, false),
            AccountMeta::new(tick_array_upper, false),
            AccountMeta::new(personal_position, false),
            AccountMeta::new(user_token_0_account, false),
            AccountMeta::new(user_token_1_account, false),
            AccountMeta::new(pool_state.token_vault_0, false),
            AccountMeta::new(pool_state.token_vault_1, false),
            AccountMeta::new_readonly(solana_sdk::sysvar::rent::id(), false),
            AccountMeta::new_readonly(solana_sdk::system_program::id(), false),
            AccountMeta::new_readonly(SPL_TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(ata_program_id(), false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
            AccountMeta::new_readonly(vault0_mint, false),
            AccountMeta::new_readonly(vault1_mint, false),
        ];

        let (tick_array_bitmap_extension, _) = self.derive_tick_array_bitmap_pda(pool_id);
        accounts.push(AccountMeta::new(tick_array_bitmap_extension, false));

        let instruction_discriminator: [u8; 8] = [77, 255, 174, 82, 125, 29, 201, 46];

        let args = OpenPositionWithToken22NftArgs {
            tick_lower_index: price_range.lower_tick,
            tick_upper_index: price_range.upper_tick,
            tick_array_lower_start_index: tick_array_lower_start,
            tick_array_upper_start_index: tick_array_upper_start,
            liquidity: liquidity_amount,
            amount_0_max: amount_0_max,
            amount_1_max: exact_amount_1_max,
            with_metadata: true,
            base_flag: Some(true),
        };

        let args_serialized = to_vec(&args)?;
        let mut instruction_data = instruction_discriminator.to_vec();
        instruction_data.extend_from_slice(&args_serialized);

        let main_instruction = Instruction {
            program_id: self.program_id,
            accounts,
            data: instruction_data,
        };

        let mut all_instructions = vec![];

        if priority_fee_lamports > 0 {
            all_instructions.push(
                ComputeBudgetInstruction::set_compute_unit_price(priority_fee_lamports)
            );

            all_instructions.push(
                ComputeBudgetInstruction::set_compute_unit_limit(200_000) 
            );
        }

        all_instructions.push(main_instruction);

        let recent_blockhash = self.rpc_client.get_latest_blockhash()?;
        let mut transaction = Transaction::new_with_payer(&all_instructions, Some(&payer.pubkey()));
        transaction.sign(&[payer, &position_nft_mint], recent_blockhash);

        let result = self.rpc_client.send_and_confirm_transaction(&transaction);

        match result {
            Ok(signature) => Ok((signature, position_nft_mint.pubkey())),
            Err(error) => {
                let error_string = error.to_string();
                if error_string.contains("custom program error: 0x1785") {
                    warn!("Retry failed with PriceSlippageCheck - protocol requirements changed during retry");
                } else {
                    warn!("Retry failed with different error: {}", error_string);
                }
                Err(error.into())
            }
        }
    }
}
