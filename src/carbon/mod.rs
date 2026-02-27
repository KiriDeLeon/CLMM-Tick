use anyhow::Result;
use borsh::BorshDeserialize;
use carbon_raydium_clmm_decoder::accounts::personal_position_state::PersonalPositionState;
use carbon_raydium_clmm_decoder::accounts::pool_state::PoolState;
use solana_client::rpc_client::RpcClient;
use solana_sdk::pubkey::Pubkey;

pub struct CarbonDecoder {
    pub rpc_client: RpcClient,
}

impl CarbonDecoder {
    pub fn new(rpc_url: String) -> Self {
        Self {
            rpc_client: RpcClient::new(rpc_url),
        }
    }

    pub async fn get_position_info(
        &self,
        position_nft_mint: &Pubkey,
    ) -> Result<PersonalPositionState> {
        let program_id = Pubkey::try_from("CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK")?;
        let (personal_position_pda, _) =
            Pubkey::find_program_address(&[b"position", position_nft_mint.as_ref()], &program_id);

        let position_data = self.rpc_client.get_account_data(&personal_position_pda)?;

        let position_state = if position_data.len() >= 8 {
            PersonalPositionState::try_from_slice(&position_data[8..])?
        } else {
            PersonalPositionState::try_from_slice(&position_data)?
        };

        Ok(position_state)
    }

    pub async fn get_pool_state(&self, pool_pubkey: &Pubkey) -> Result<PoolState> {
        let pool_data = self.rpc_client.get_account_data(pool_pubkey)?;

        let pool_state = if pool_data.len() >= 8 {
            PoolState::try_from_slice(&pool_data[8..])?
        } else {
            PoolState::try_from_slice(&pool_data)?
        };

        Ok(pool_state)
    }
}
