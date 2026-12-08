use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount};

use crate::{error::ControlError, events::ProjectInitialized, state::*};

#[derive(Accounts)]
#[instruction(args: InitializeProjectArgs)]
pub struct InitializeProject<'info> {
    #[account(
        init, payer = requester, space = 8 + Project::INIT_SPACE,
        seeds = [PROJECT_SEED, requester.key().as_ref(), args.project_id.as_ref()], bump,
    )]
    pub project: Account<'info, Project>,
    #[account(mut)]
    pub requester: Signer<'info>,
    pub rwa_mint: Account<'info, Mint>,
    pub payment_mint: Account<'info, Mint>,
    #[account(
        init, payer = requester, seeds = [VAULT_SEED, project.key().as_ref()], bump,
        token::mint = payment_mint, token::authority = vault_authority,
    )]
    pub vault: Account<'info, TokenAccount>,
    /// CHECK: The mint authority is the canonical project PDA.
    #[account(seeds = [MINT_AUTHORITY_SEED, project.key().as_ref()], bump)]
    pub mint_authority: UncheckedAccount<'info>,
    /// CHECK: The vault authority is the canonical project PDA.
    #[account(seeds = [VAULT_AUTHORITY_SEED, project.key().as_ref()], bump)]
    pub vault_authority: UncheckedAccount<'info>,
    #[account(token::mint = payment_mint)]
    pub installation_recipient: Account<'info, TokenAccount>,
    #[account(token::mint = payment_mint)]
    pub metering_recipient: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

pub fn run(ctx: Context<InitializeProject>, args: InitializeProjectArgs) -> Result<()> {
    let a = ctx.accounts;
    let requester = a.requester.key();
    let rwa_mint = a.rwa_mint.key();
    let payment_mint = a.payment_mint.key();
    let vault = a.vault.key();
    let installation_recipient = a.installation_recipient.key();
    let metering_recipient = a.metering_recipient.key();

    require!(args.project_id != [0; 32], ControlError::EmptyIdentifier);
    require!(
        rwa_mint != payment_mint
            && rwa_mint != token::spl_token::native_mint::ID
            && payment_mint != token::spl_token::native_mint::ID
            && a.rwa_mint.freeze_authority.is_none()
            && a.payment_mint.freeze_authority.is_none(),
        ControlError::InvalidMintConfiguration
    );
    require!(
        a.rwa_mint.supply == 0 && a.rwa_mint.mint_authority == Some(a.mint_authority.key()).into(),
        ControlError::InvalidRwaMint
    );
    require!(
        args.project_cap > 0
            && (1..=args.project_cap).contains(&args.installation_cap)
            && (1..=args.project_cap).contains(&args.metering_cap)
            && args.delay_slots > 0
            && installation_recipient != metering_recipient
            && installation_recipient != vault
            && metering_recipient != vault
            && !a.installation_recipient.is_frozen()
            && !a.metering_recipient.is_frozen(),
        ControlError::InvalidPolicy
    );

    a.project.set_inner(Project {
        project_id: args.project_id,
        initializer: requester,
        requester,
        approver: args.approver,
        executor: args.executor,
        auditor: args.auditor,
        rwa_mint,
        payment_mint,
        token_program: a.token_program.key(),
        vault,
        mint_authority: a.mint_authority.key(),
        vault_authority: a.vault_authority.key(),
        rwa_decimals: a.rwa_mint.decimals,
        payment_decimals: a.payment_mint.decimals,
        project_cap: args.project_cap,
        project_used: 0,
        categories: [
            SpendCategory {
                recipient: installation_recipient,
                cap: args.installation_cap,
                used: 0,
            },
            SpendCategory {
                recipient: metering_recipient,
                cap: args.metering_cap,
                used: 0,
            },
        ],
        delay_slots: args.delay_slots,
        approval_epoch: 0,
        governance_epoch: 0,
        bump: ctx.bumps.project,
    });
    a.project.validate_roles()?;
    check_vault(&a.project, &a.vault)?;

    emit!(ProjectInitialized {
        project: a.project.key(),
        project_id: args.project_id,
        requester,
        approver: args.approver,
        executor: args.executor,
        auditor: args.auditor,
        rwa_mint,
        payment_mint,
        vault,
        slot: Clock::get()?.slot,
    });
    Ok(())
}

pub(super) fn check_vault(project: &Project, vault: &Account<TokenAccount>) -> Result<()> {
    require!(
        vault.key() == project.vault
            && vault.mint == project.payment_mint
            && vault.owner == project.vault_authority
            && vault.delegate.is_none()
            && vault.delegated_amount == 0
            && vault.close_authority.is_none()
            && vault.is_native.is_none()
            && !vault.is_frozen(),
        ControlError::InvalidVault
    );
    Ok(())
}
