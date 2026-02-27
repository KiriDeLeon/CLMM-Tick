use super::*;

impl CLMMOperations {
    pub async fn close_position(
        &self,
        position_nft_mint: &Pubkey,
        payer: &Keypair,
    ) -> Result<Signature> {
        info!("Closing position NFT: {}", position_nft_mint);

        let carbon_decoder = CarbonDecoder::new(self.rpc_client.url().to_string());
        let position_state = carbon_decoder.get_position_info(position_nft_mint).await?;

        if position_state.liquidity > 0 {
            return Err(anyhow::anyhow!(
                "Cannot close position with non-zero liquidity: {}. Call decrease_liquidity_v2 first.",
                position_state.liquidity
            ));
        }

        info!(
            "✅ Position validation passed - liquidity: {}",
            position_state.liquidity
        );

        let (personal_position_pda, _) = self.derive_personal_position_pda(position_nft_mint);

        let nft_account = get_associated_token_address_with_program_id(
            &payer.pubkey(),
            position_nft_mint,
            &TOKEN_2022_ID,
        );

        let accounts = vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new(*position_nft_mint, false),
            AccountMeta::new(nft_account, false),
            AccountMeta::new(personal_position_pda, false),
            AccountMeta::new_readonly(solana_sdk::system_program::id(), false),
            AccountMeta::new_readonly(TOKEN_2022_ID, false),
        ];

        let instruction_discriminator: [u8; 8] = [123, 134, 81, 0, 49, 68, 98, 98];

        let args = ClosePositionArgs {};
        let args_serialized = to_vec(&args)?;
        let mut instruction_data = instruction_discriminator.to_vec();
        instruction_data.extend_from_slice(&args_serialized);

        let instruction = Instruction {
            program_id: self.program_id,
            accounts,
            data: instruction_data,
        };

        let mut transaction = Transaction::new_with_payer(&[instruction], Some(&payer.pubkey()));
        let recent_blockhash = self.rpc_client.get_latest_blockhash()?;
        transaction.sign(&[payer], recent_blockhash);

        info!("Sending close position transaction...");
        let signature = self.rpc_client.send_and_confirm_transaction(&transaction)?;

        info!("✅ Position closed successfully: {}", signature);
        Ok(signature)
    }
}
