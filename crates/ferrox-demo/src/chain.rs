//! Minimal localnet transaction helpers for the demo.

use std::path::Path;
use std::time::{Duration, Instant};

use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_lang::solana_program::program_pack::Pack;
use anchor_lang::solana_program::pubkey::Pubkey;
use anchor_spl::token_2022::spl_token_2022;
use anyhow::{bail, Context};
use solana_keypair::Keypair;
use solana_rpc_client::nonblocking::rpc_client::RpcClient;
use solana_signer::Signer;
use solana_transaction::Transaction;

/// Classic SPL Token program.
pub const TOKEN: Pubkey = anchor_spl::token::ID;

/// RPC client plus a fee payer.
pub struct Chain {
    /// RPC client (confirmed commitment).
    pub rpc: RpcClient,
    /// Fee payer.
    pub payer: Keypair,
}

impl Chain {
    /// Sends and confirms `ixs`, signed by the payer and `extra`.
    pub async fn send(&self, ixs: &[Instruction], extra: &[&Keypair]) -> anyhow::Result<()> {
        let blockhash = self.rpc.get_latest_blockhash().await?;
        let mut signers: Vec<&Keypair> = vec![&self.payer];
        signers.extend_from_slice(extra);
        let tx = Transaction::new_signed_with_payer(
            ixs,
            Some(&self.payer.pubkey()),
            &signers,
            blockhash,
        );
        self.rpc.send_and_confirm_transaction(&tx).await?;
        Ok(())
    }

    /// Rent-exempt minimum for `space` bytes.
    pub async fn rent(&self, space: usize) -> anyhow::Result<u64> {
        Ok(self
            .rpc
            .get_minimum_balance_for_rent_exemption(space)
            .await?)
    }

    /// Airdrops `lamports` and waits for confirmation (localnet faucet).
    pub async fn airdrop(&self, to: &Pubkey, lamports: u64) -> anyhow::Result<()> {
        let sig = self
            .rpc
            .request_airdrop(to, lamports)
            .await
            .context("airdrop")?;
        let started = Instant::now();
        while !self.rpc.confirm_transaction(&sig).await? {
            if started.elapsed() > Duration::from_secs(60) {
                bail!("airdrop not confirmed");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Ok(())
    }

    /// Creates a mint.
    pub async fn mint(&self, authority: &Pubkey, decimals: u8) -> anyhow::Result<Pubkey> {
        let mint = Keypair::new();
        let space = spl_token_2022::state::Mint::LEN;
        let ixs = [
            system_create(
                &self.payer.pubkey(),
                &mint.pubkey(),
                self.rent(space).await?,
                space,
                &TOKEN,
            ),
            spl_token_2022::instruction::initialize_mint2(
                &TOKEN,
                &mint.pubkey(),
                authority,
                None,
                decimals,
            )?,
        ];
        self.send(&ixs, &[&mint]).await?;
        Ok(mint.pubkey())
    }

    /// Creates a token account for `owner` holding `amount` freshly minted tokens.
    pub async fn token_account(
        &self,
        mint: &Pubkey,
        owner: &Pubkey,
        mint_authority: &Keypair,
        amount: u64,
    ) -> anyhow::Result<Pubkey> {
        let acct = Keypair::new();
        let space = spl_token_2022::state::Account::LEN;
        let ixs = [
            system_create(
                &self.payer.pubkey(),
                &acct.pubkey(),
                self.rent(space).await?,
                space,
                &TOKEN,
            ),
            spl_token_2022::instruction::initialize_account3(&TOKEN, &acct.pubkey(), mint, owner)?,
            spl_token_2022::instruction::mint_to(
                &TOKEN,
                mint,
                &acct.pubkey(),
                &mint_authority.pubkey(),
                &[],
                amount,
            )?,
        ];
        self.send(&ixs, &[&acct, mint_authority]).await?;
        Ok(acct.pubkey())
    }
}

/// SPL Associated Token Account program.
const ASSOCIATED_TOKEN_PROGRAM: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";

fn associated_token_program() -> anyhow::Result<Pubkey> {
    ASSOCIATED_TOKEN_PROGRAM
        .parse()
        .context("associated token program id")
}

/// Decimals of a classic SPL mint.
pub async fn mint_decimals(rpc: &RpcClient, mint: &Pubkey) -> anyhow::Result<u8> {
    let data = rpc
        .get_account_data(mint)
        .await
        .with_context(|| format!("mint {mint}"))?;
    Ok(spl_token_2022::state::Mint::unpack(&data)?.decimals)
}

/// `owner`'s associated token account for a classic SPL `mint`.
pub fn associated_token_address(owner: &Pubkey, mint: &Pubkey) -> anyhow::Result<Pubkey> {
    Ok(Pubkey::find_program_address(
        &[owner.as_ref(), TOKEN.as_ref(), mint.as_ref()],
        &associated_token_program()?,
    )
    .0)
}

/// `CreateIdempotent` for an associated token account (no-op if it exists).
pub fn create_ata_idempotent(
    payer: &Pubkey,
    ata: &Pubkey,
    owner: &Pubkey,
    mint: &Pubkey,
) -> anyhow::Result<Instruction> {
    Ok(Instruction {
        program_id: associated_token_program()?,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*ata, false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(anchor_lang::system_program::ID, false),
            AccountMeta::new_readonly(TOKEN, false),
        ],
        // 1 = CreateIdempotent.
        data: vec![1],
    })
}

/// `mint_to` on a classic SPL mint.
pub fn mint_to(
    mint: &Pubkey,
    destination: &Pubkey,
    authority: &Pubkey,
    amount: u64,
) -> anyhow::Result<Instruction> {
    Ok(spl_token_2022::instruction::mint_to(
        &TOKEN,
        mint,
        destination,
        authority,
        &[],
        amount,
    )?)
}

/// `system_program::create_account`, encoded by hand.
fn system_create(
    payer: &Pubkey,
    account: &Pubkey,
    lamports: u64,
    space: usize,
    owner: &Pubkey,
) -> Instruction {
    let mut data = Vec::with_capacity(52);
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&(space as u64).to_le_bytes());
    data.extend_from_slice(owner.as_ref());
    Instruction {
        program_id: anchor_lang::system_program::ID,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*account, true),
        ],
        data,
    }
}

/// Writes a keypair in the Solana CLI format (JSON byte array), owner-only.
pub fn write_keypair(kp: &Keypair, path: &Path) -> anyhow::Result<()> {
    let json = serde_json::to_string(&kp.to_bytes().to_vec())?;
    std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Reads a keypair written by [`write_keypair`].
pub fn read_keypair(path: &Path) -> anyhow::Result<Keypair> {
    let bytes: Vec<u8> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    Keypair::try_from(bytes.as_slice())
        .map_err(|_| anyhow::anyhow!("invalid keypair file {}", path.display()))
}
