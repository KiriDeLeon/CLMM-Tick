use super::*;
use solana_client::rpc_config::RpcSimulateTransactionConfig;
use solana_sdk::commitment_config::CommitmentConfig;

#[derive(Debug, Clone)]
pub struct DecreaseLiquidityResult {
    pub amount_0: u64,  
    pub amount_1: u64,  
}

impl CLMMOperations {
    pub async fn simulate_decrease_liquidity(
        &self,
        position_nft_mint: &Pubkey,
        liquidity: u128,
        payer: &Keypair,
    ) -> Result<DecreaseLiquidityResult> {
        info!("Simulating decrease liquidity for NFT {}", position_nft_mint);

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let (personal_position_pda, _) = self.derive_personal_position_pda(position_nft_mint);

        let position_state = carbon_decoder.get_position_info(position_nft_mint).await?;
        let pool_id = position_state.pool_id;
        let tick_lower = position_state.tick_lower_index;
        let tick_upper = position_state.tick_upper_index;

        let carbon_pool_state = carbon_decoder.get_pool_state(&pool_id).await?;
        let pool_state = convert_carbon_to_local_pool_state(&carbon_pool_state);

        let tick_spacing = pool_state.tick_spacing as i32;
        let ticks_per_array = tick_spacing * 60;
        let tick_array_lower_start = tick_lower.div_euclid(ticks_per_array) * ticks_per_array;
        let tick_array_upper_start = tick_upper.div_euclid(ticks_per_array) * ticks_per_array;

        let (tick_array_lower, _) = self.derive_tick_array_pda(&pool_id, tick_array_lower_start);
        let (tick_array_upper, _) = self.derive_tick_array_pda(&pool_id, tick_array_upper_start);

        let (protocol_position_derived, _) =
            self.derive_protocol_position_pda(&pool_id, tick_lower, tick_upper);
        let (system_protocol, _) =
            Pubkey::find_program_address(&[b"protocol_position"], &self.program_id);

        let protocol_position_to_use = match self.rpc_client.get_account(&protocol_position_derived)
        {
            Ok(_) => protocol_position_derived,
            Err(_) => system_protocol,
        };

        let nft_account = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            position_nft_mint,
            &TOKEN_2022_ID,
        );

        let recipient_token_account_0 = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            &pool_state.token_mint_0,
            &SPL_TOKEN_PROGRAM_ID,
        );
        let recipient_token_account_1 = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            &pool_state.token_mint_1,
            &SPL_TOKEN_PROGRAM_ID,
        );

        let (tick_array_bitmap_extension, _) = self.derive_tick_array_bitmap_pda(&pool_id);

        let mut accounts = vec![
            AccountMeta::new_readonly(payer.pubkey(), true),
            AccountMeta::new_readonly(nft_account, false),
            AccountMeta::new(personal_position_pda, false),
            AccountMeta::new(pool_id, false),
            AccountMeta::new_readonly(protocol_position_to_use, false),
            AccountMeta::new(pool_state.token_vault_0, false),
            AccountMeta::new(pool_state.token_vault_1, false),
            AccountMeta::new(tick_array_lower, false),
            AccountMeta::new(tick_array_upper, false),
            AccountMeta::new(recipient_token_account_0, false),
            AccountMeta::new(recipient_token_account_1, false),
            AccountMeta::new_readonly(SPL_TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
            AccountMeta::new_readonly(spl_memo::id(), false),
            AccountMeta::new_readonly(pool_state.token_mint_0, false),
            AccountMeta::new_readonly(pool_state.token_mint_1, false),
        ];

        accounts.push(AccountMeta::new(tick_array_bitmap_extension, false));

        for reward_info in pool_state.reward_infos.iter() {
            if reward_info.reward_state > 0 {
                let our_reward_ata = get_associated_token_address_with_program_id(
                    &payer.pubkey(),
                    &reward_info.token_mint,
                    &SPL_TOKEN_PROGRAM_ID,
                );

                accounts.push(AccountMeta::new(reward_info.token_vault, false));
                accounts.push(AccountMeta::new(our_reward_ata, false));
                accounts.push(AccountMeta::new_readonly(reward_info.token_mint, false));
                break;
            }
        }

        let instruction_discriminator: [u8; 8] = [58, 127, 188, 62, 79, 82, 196, 96];

        let args = DecreaseLiquidityV2Args {
            liquidity,
            amount_0_min: 0,
            amount_1_min: 0,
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
            .get_token_account_balance(&recipient_token_account_0)
            .map(|b| b.amount.parse::<u64>().unwrap_or(0))
            .unwrap_or(0);
        let balance_1_before = self
            .rpc_client
            .get_token_account_balance(&recipient_token_account_1)
            .map(|b| b.amount.parse::<u64>().unwrap_or(0))
            .unwrap_or(0);

        let mut transaction = Transaction::new_with_payer(&[instruction], Some(&payer.pubkey()));
        let recent_blockhash = self.rpc_client.get_latest_blockhash()?;
        transaction.sign(&[payer], recent_blockhash);

        let config = RpcSimulateTransactionConfig {
            sig_verify: false,
            replace_recent_blockhash: true,
            commitment: Some(CommitmentConfig::processed()),
            accounts: Some(solana_client::rpc_config::RpcSimulateTransactionAccountsConfig {
                encoding: Some(solana_account_decoder::UiAccountEncoding::Base64),
                addresses: vec![
                    recipient_token_account_0.to_string(),
                    recipient_token_account_1.to_string(),
                ],
            }),
            ..Default::default()
        };

        let sim_result = self.rpc_client.simulate_transaction_with_config(&transaction, config)?;

        if let Some(err) = sim_result.value.err {
            return Err(anyhow::anyhow!("Simulation failed: {:?}", err));
        }

        let mut amount_0: u64 = 0;
        let mut amount_1: u64 = 0;

        if let Some(accounts) = sim_result.value.accounts {
            if let Some(Some(account_0)) = accounts.get(0) {
                if let Some(data) = &account_0.data.decode() {
                    if data.len() >= 72 {
                        let balance_after = u64::from_le_bytes(data[64..72].try_into().unwrap());
                        amount_0 = balance_after.saturating_sub(balance_0_before);
                    }
                }
            }
            if let Some(Some(account_1)) = accounts.get(1) {
                if let Some(data) = &account_1.data.decode() {
                    if data.len() >= 72 {
                        let balance_after = u64::from_le_bytes(data[64..72].try_into().unwrap());
                        amount_1 = balance_after.saturating_sub(balance_1_before);
                    }
                }
            }
        }

        info!(
            "Simulation result: SOL={} lamports, USDC={} micro",
            amount_0, amount_1
        );

        Ok(DecreaseLiquidityResult { amount_0, amount_1 })
    }

    pub async fn decrease_liquidity_v2(
        &self,
        position_nft_mint: &Pubkey,
        liquidity: u128,
        amount_0_min: u64,
        amount_1_min: u64,
        payer: &Keypair,
    ) -> Result<Signature> {
        info!(
            "Decreasing liquidity v2: {} from NFT {}",
            liquidity, position_nft_mint
        );

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let (personal_position_pda, _) = self.derive_personal_position_pda(position_nft_mint);

        let position_state = carbon_decoder.get_position_info(position_nft_mint).await?;
        let pool_id = position_state.pool_id;
        let tick_lower = position_state.tick_lower_index;
        let tick_upper = position_state.tick_upper_index;

        let carbon_pool_state = carbon_decoder.get_pool_state(&pool_id).await?;
        let pool_state = convert_carbon_to_local_pool_state(&carbon_pool_state);

        let tick_spacing = pool_state.tick_spacing as i32;
        let ticks_per_array = tick_spacing * 60;
        let tick_array_lower_start = tick_lower.div_euclid(ticks_per_array) * ticks_per_array;
        let tick_array_upper_start = tick_upper.div_euclid(ticks_per_array) * ticks_per_array;

        let (tick_array_lower, _) = self.derive_tick_array_pda(&pool_id, tick_array_lower_start);
        let (tick_array_upper, _) = self.derive_tick_array_pda(&pool_id, tick_array_upper_start);

        let (protocol_position_derived, _) =
            self.derive_protocol_position_pda(&pool_id, tick_lower, tick_upper);
        let (system_protocol, _) =
            Pubkey::find_program_address(&[b"protocol_position"], &self.program_id);

        let protocol_position_to_use = match self.rpc_client.get_account(&protocol_position_derived)
        {
            Ok(_) => protocol_position_derived,
            Err(_) => system_protocol,
        };

        let nft_account = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            position_nft_mint,
            &TOKEN_2022_ID,
        );

        let recipient_token_account_0 = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            &pool_state.token_mint_0,
            &SPL_TOKEN_PROGRAM_ID,
        );
        let recipient_token_account_1 = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            &pool_state.token_mint_1,
            &SPL_TOKEN_PROGRAM_ID,
        );

        let (tick_array_bitmap_extension, _) = self.derive_tick_array_bitmap_pda(&pool_id);

        let mut accounts = vec![
            AccountMeta::new_readonly(payer.pubkey(), true),
            AccountMeta::new_readonly(nft_account, false),
            AccountMeta::new(personal_position_pda, false),
            AccountMeta::new(pool_id, false),
            AccountMeta::new_readonly(protocol_position_to_use, false),
            AccountMeta::new(pool_state.token_vault_0, false),
            AccountMeta::new(pool_state.token_vault_1, false),
            AccountMeta::new(tick_array_lower, false),
            AccountMeta::new(tick_array_upper, false),
            AccountMeta::new(recipient_token_account_0, false),
            AccountMeta::new(recipient_token_account_1, false),
            AccountMeta::new_readonly(SPL_TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
            AccountMeta::new_readonly(spl_memo::id(), false),
            AccountMeta::new_readonly(pool_state.token_mint_0, false),
            AccountMeta::new_readonly(pool_state.token_mint_1, false),
        ];

        accounts.push(AccountMeta::new(tick_array_bitmap_extension, false));

        for (i, reward_info) in pool_state.reward_infos.iter().enumerate() {
            if reward_info.reward_state > 0 {
                let our_reward_ata = get_associated_token_address_with_program_id(
                    &payer.pubkey(),
                    &reward_info.token_mint,
                    &SPL_TOKEN_PROGRAM_ID,
                );

                accounts.push(AccountMeta::new(reward_info.token_vault, false));
                accounts.push(AccountMeta::new(our_reward_ata, false));
                accounts.push(AccountMeta::new_readonly(reward_info.token_mint, false));
                break;
            }
        }

        let instruction_discriminator: [u8; 8] = [58, 127, 188, 62, 79, 82, 196, 96];

        let args = DecreaseLiquidityV2Args {
            liquidity,
            amount_0_min,
            amount_1_min,
        };

        let args_serialized = to_vec(&args)?;
        let mut instruction_data = instruction_discriminator.to_vec();
        instruction_data.extend_from_slice(&args_serialized);

        let main_instruction = Instruction {
            program_id: self.program_id,
            accounts,
            data: instruction_data,
        };

        let mut last_error = None;
        for attempt in 1..=MAX_RETRIES {
            let recent_blockhash = match self.rpc_client.get_latest_blockhash() {
                Ok(bh) => bh,
                Err(e) => {
                    warn!("Failed to get blockhash (attempt {}): {}", attempt, e);
                    last_error = Some(anyhow::anyhow!("Failed to get blockhash: {}", e));
                    continue;
                }
            };

            let priority_fee_ix = ComputeBudgetInstruction::set_compute_unit_price(DEFAULT_PRIORITY_FEE);
            let compute_limit_ix = ComputeBudgetInstruction::set_compute_unit_limit(300_000);
            let instructions = vec![priority_fee_ix, compute_limit_ix, main_instruction.clone()];

            let mut transaction = Transaction::new_with_payer(&instructions, Some(&payer.pubkey()));
            transaction.sign(&[payer], recent_blockhash);

            match self.rpc_client.send_and_confirm_transaction(&transaction) {
                Ok(signature) => {
                    return Ok(signature);
                }
                Err(e) => {
                    warn!(" Transaction failed (attempt {}/{}): {}", attempt, MAX_RETRIES, e);
                    last_error = Some(anyhow::anyhow!("{}", e));
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Transaction failed after {} attempts", MAX_RETRIES)))
    }

    pub async fn decrease_and_close_position(
        &self,
        position_nft_mint: &Pubkey,
        liquidity: u128,
        amount_0_min: u64,
        amount_1_min: u64,
        payer: &Keypair,
    ) -> Result<Signature> {
        info!(
            "Decrease and close in one tx: {} liq from NFT {}",
            liquidity, position_nft_mint
        );

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let (personal_position_pda, _) = self.derive_personal_position_pda(position_nft_mint);

        let position_state = carbon_decoder.get_position_info(position_nft_mint).await?;
        let pool_id = position_state.pool_id;
        let tick_lower = position_state.tick_lower_index;
        let tick_upper = position_state.tick_upper_index;

        let carbon_pool_state = carbon_decoder.get_pool_state(&pool_id).await?;
        let pool_state = convert_carbon_to_local_pool_state(&carbon_pool_state);

        let tick_spacing = pool_state.tick_spacing as i32;
        let ticks_per_array = tick_spacing * 60;
        let tick_array_lower_start = tick_lower.div_euclid(ticks_per_array) * ticks_per_array;
        let tick_array_upper_start = tick_upper.div_euclid(ticks_per_array) * ticks_per_array;

        let (tick_array_lower, _) = self.derive_tick_array_pda(&pool_id, tick_array_lower_start);
        let (tick_array_upper, _) = self.derive_tick_array_pda(&pool_id, tick_array_upper_start);

        let (protocol_position_derived, _) =
            self.derive_protocol_position_pda(&pool_id, tick_lower, tick_upper);
        let (system_protocol, _) =
            Pubkey::find_program_address(&[b"protocol_position"], &self.program_id);

        let protocol_position_to_use = match self.rpc_client.get_account(&protocol_position_derived)
        {
            Ok(_) => protocol_position_derived,
            Err(_) => system_protocol,
        };

        let nft_account = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            position_nft_mint,
            &TOKEN_2022_ID,
        );

        let recipient_token_account_0 = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            &pool_state.token_mint_0,
            &SPL_TOKEN_PROGRAM_ID,
        );
        let recipient_token_account_1 = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            &pool_state.token_mint_1,
            &SPL_TOKEN_PROGRAM_ID,
        );

        let (tick_array_bitmap_extension, _) = self.derive_tick_array_bitmap_pda(&pool_id);

        let mut decrease_accounts = vec![
            AccountMeta::new_readonly(payer.pubkey(), true),
            AccountMeta::new_readonly(nft_account, false),
            AccountMeta::new(personal_position_pda, false),
            AccountMeta::new(pool_id, false),
            AccountMeta::new_readonly(protocol_position_to_use, false),
            AccountMeta::new(pool_state.token_vault_0, false),
            AccountMeta::new(pool_state.token_vault_1, false),
            AccountMeta::new(tick_array_lower, false),
            AccountMeta::new(tick_array_upper, false),
            AccountMeta::new(recipient_token_account_0, false),
            AccountMeta::new(recipient_token_account_1, false),
            AccountMeta::new_readonly(SPL_TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
            AccountMeta::new_readonly(spl_memo::id(), false),
            AccountMeta::new_readonly(pool_state.token_mint_0, false),
            AccountMeta::new_readonly(pool_state.token_mint_1, false),
        ];

        decrease_accounts.push(AccountMeta::new(tick_array_bitmap_extension, false));

        for reward_info in pool_state.reward_infos.iter() {
            if reward_info.reward_state > 0 {
                let our_reward_ata = get_associated_token_address_with_program_id(
                    &payer.pubkey(),
                    &reward_info.token_mint,
                    &SPL_TOKEN_PROGRAM_ID,
                );
                decrease_accounts.push(AccountMeta::new(reward_info.token_vault, false));
                decrease_accounts.push(AccountMeta::new(our_reward_ata, false));
                decrease_accounts.push(AccountMeta::new_readonly(reward_info.token_mint, false));
                break;
            }
        }

        let decrease_discriminator: [u8; 8] = [58, 127, 188, 62, 79, 82, 196, 96];
        let decrease_args = DecreaseLiquidityV2Args {
            liquidity,
            amount_0_min,
            amount_1_min,
        };
        let decrease_args_serialized = to_vec(&decrease_args)?;
        let mut decrease_data = decrease_discriminator.to_vec();
        decrease_data.extend_from_slice(&decrease_args_serialized);

        let decrease_ix = Instruction {
            program_id: self.program_id,
            accounts: decrease_accounts,
            data: decrease_data,
        };

        let close_accounts = vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new(*position_nft_mint, false),
            AccountMeta::new(nft_account, false),
            AccountMeta::new(personal_position_pda, false),
            AccountMeta::new_readonly(solana_sdk::system_program::id(), false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
        ];

        let close_discriminator: [u8; 8] = [123, 134, 81, 0, 49, 68, 98, 98];
        let close_ix = Instruction {
            program_id: self.program_id,
            accounts: close_accounts,
            data: close_discriminator.to_vec(),
        };

        let mut last_error = None;
        for attempt in 1..=MAX_RETRIES {
            let recent_blockhash = match self.rpc_client.get_latest_blockhash() {
                Ok(bh) => bh,
                Err(e) => {
                    warn!("Failed to get blockhash (attempt {}): {}", attempt, e);
                    last_error = Some(anyhow::anyhow!("Failed to get blockhash: {}", e));
                    continue;
                }
            };

            let priority_fee_ix = ComputeBudgetInstruction::set_compute_unit_price(DEFAULT_PRIORITY_FEE);
            let compute_limit_ix = ComputeBudgetInstruction::set_compute_unit_limit(400_000);

            let instructions = vec![
                priority_fee_ix,
                compute_limit_ix,
                decrease_ix.clone(),
                close_ix.clone(),
            ];

            let mut transaction = Transaction::new_with_payer(&instructions, Some(&payer.pubkey()));
            transaction.sign(&[payer], recent_blockhash);

            match self.rpc_client.send_and_confirm_transaction(&transaction) {
                Ok(signature) => {
                    info!("Decreased and closed in one tx: {}", signature);
                    return Ok(signature);
                }
                Err(e) => {
                    warn!("Transaction failed (attempt {}/{}): {}", attempt, MAX_RETRIES, e);
                    last_error = Some(anyhow::anyhow!("{}", e));
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Transaction failed after {} attempts", MAX_RETRIES)))
    }
}
