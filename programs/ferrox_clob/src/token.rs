//! Token CPI helpers and the Token-2022 extension policy.

use anchor_lang::prelude::*;
use anchor_spl::token_2022::spl_token_2022::extension::{
    BaseStateWithExtensions, ExtensionType, StateWithExtensions,
};
use anchor_spl::token_2022::spl_token_2022::state::Mint as MintState;
use anchor_spl::token_interface::{self, Mint, TokenAccount, TokenInterface, TransferChecked};

use crate::error::ClobError;
use crate::state::MARKET_AUTHORITY_SEED;

/// Mint extensions a market may use. Anything else is rejected.
///
/// This is an allowlist so that new extensions are refused by default. The
/// excluded ones break the vault invariant "tokens received == amount
/// credited" or let a third party move or freeze vault funds:
/// `TransferFeeConfig` (fee skimmed in flight), `TransferHook` (arbitrary
/// CPI, i.e. re-entrancy), `PermanentDelegate` (can drain the vault),
/// `NonTransferable`, `DefaultAccountState` (vault may start frozen),
/// confidential transfers (balances not visible to the program) and
/// pausable mints.
const ALLOWED_MINT_EXTENSIONS: &[ExtensionType] = &[
    ExtensionType::MintCloseAuthority,
    ExtensionType::InterestBearingConfig,
    ExtensionType::MetadataPointer,
    ExtensionType::TokenMetadata,
    ExtensionType::GroupPointer,
    ExtensionType::TokenGroup,
    ExtensionType::GroupMemberPointer,
    ExtensionType::TokenGroupMember,
];

/// Rejects mints using extensions outside [`ALLOWED_MINT_EXTENSIONS`].
/// Classic SPL Token mints have no extensions and always pass.
pub fn check_mint_extensions(mint: &InterfaceAccount<'_, Mint>) -> Result<()> {
    let info = mint.to_account_info();
    if *info.owner != anchor_spl::token_2022::ID {
        return Ok(());
    }
    let data = info.try_borrow_data()?;
    let state = StateWithExtensions::<MintState>::unpack(&data)?;
    for ext in state.get_extension_types()? {
        require!(
            ALLOWED_MINT_EXTENSIONS.contains(&ext),
            ClobError::UnsupportedMintExtension
        );
    }
    Ok(())
}

/// Moves `amount` from a user's token account into a vault.
pub fn transfer_to_vault<'info>(
    token_program: &Interface<'info, TokenInterface>,
    from: &InterfaceAccount<'info, TokenAccount>,
    vault: &InterfaceAccount<'info, TokenAccount>,
    mint: &InterfaceAccount<'info, Mint>,
    authority: &Signer<'info>,
    amount: u64,
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    let accounts = TransferChecked {
        from: from.to_account_info(),
        mint: mint.to_account_info(),
        to: vault.to_account_info(),
        authority: authority.to_account_info(),
    };
    token_interface::transfer_checked(
        CpiContext::new(token_program.key(), accounts),
        amount,
        mint.decimals,
    )
}

/// Moves `amount` out of a vault, signed by the market authority PDA.
#[allow(clippy::too_many_arguments)]
pub fn transfer_from_vault<'info>(
    token_program: &Interface<'info, TokenInterface>,
    vault: &InterfaceAccount<'info, TokenAccount>,
    to: &InterfaceAccount<'info, TokenAccount>,
    mint: &InterfaceAccount<'info, Mint>,
    market_authority: &UncheckedAccount<'info>,
    market: &Pubkey,
    authority_bump: u8,
    amount: u64,
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    let bump = [authority_bump];
    let seeds: &[&[u8]] = &[MARKET_AUTHORITY_SEED, market.as_ref(), &bump];
    let signer: &[&[&[u8]]] = &[seeds];
    let accounts = TransferChecked {
        from: vault.to_account_info(),
        mint: mint.to_account_info(),
        to: to.to_account_info(),
        authority: market_authority.to_account_info(),
    };
    token_interface::transfer_checked(
        CpiContext::new_with_signer(token_program.key(), accounts, signer),
        amount,
        mint.decimals,
    )
}
