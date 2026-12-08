use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount};

use crate::{error::ControlError, events::emit_issuance, state::*};

#[derive(Accounts)]
#[instruction(id: [u8; 32])]
pub struct ProposeIssuance<'info> {
    pub project: Account<'info, Project>,
    #[account(
        init, payer = proposer, space = 8 + IssuanceApproval::INIT_SPACE,
        seeds = [ISSUANCE_SEED, project.key().as_ref(), id.as_ref()], bump,
    )]
    pub issuance_approval: Account<'info, IssuanceApproval>,
    #[account(mut, address = project.requester @ ControlError::Unauthorized)]
    pub proposer: Signer<'info>,
    #[account(address = project.rwa_mint @ ControlError::MintMismatch)]
    pub rwa_mint: Account<'info, Mint>,
    #[account(token::mint = rwa_mint)]
    pub recipient: Account<'info, TokenAccount>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct ApproveIssuance<'info> {
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = issuance_approval.body.project == project.key(),
        seeds = [ISSUANCE_SEED, project.key().as_ref(), issuance_approval.body.id.as_ref()],
        bump = issuance_approval.body.bump,
    )]
    pub issuance_approval: Account<'info, IssuanceApproval>,
    pub approver: Signer<'info>,
}

#[derive(Accounts)]
pub struct Issue<'info> {
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = issuance_approval.body.project == project.key(),
        seeds = [ISSUANCE_SEED, project.key().as_ref(), issuance_approval.body.id.as_ref()],
        bump = issuance_approval.body.bump,
    )]
    pub issuance_approval: Account<'info, IssuanceApproval>,
    #[account(address = project.requester @ ControlError::Unauthorized)]
    pub executor: Signer<'info>,
    #[account(mut, address = project.rwa_mint @ ControlError::MintMismatch)]
    pub rwa_mint: Account<'info, Mint>,
    #[account(mut, token::mint = rwa_mint)]
    pub recipient: Account<'info, TokenAccount>,
    /// CHECK: The mint authority is the canonical project PDA.
    #[account(seeds = [MINT_AUTHORITY_SEED, project.key().as_ref()], bump)]
    pub mint_authority: UncheckedAccount<'info>,
    #[account(address = project.token_program)]
    pub token_program: Program<'info, Token>,
}

pub(crate) fn create_issuance(
    ctx: Context<ProposeIssuance>,
    id: [u8; 32],
    document_hash: [u8; 32],
    amount: u64,
    expires_at_slot: u64,
) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    require!(amount > 0, ControlError::ZeroAmount);
    require!(
        id != [0; 32] && document_hash != [0; 32],
        ControlError::EmptyIdentifier
    );
    require!(
        first_separate_slot(slot)? < expires_at_slot,
        ControlError::ApprovalExpired
    );
    let signer = a.proposer.key();
    a.issuance_approval.body = ApprovalBody {
        project: a.project.key(),
        id,
        document_hash,
        mint: a.rwa_mint.key(),
        recipient: a.recipient.key(),
        amount,
        expires_at_slot,
        proposer: signer,
        approver: Pubkey::default(),
        proposed_at_slot: slot,
        approved_at_slot: 0,
        consumed_at_slot: 0,
        approval_epoch: a.project.approval_epoch,
        status: ApprovalStatus::Proposed,
        bump: ctx.bumps.issuance_approval,
    };
    emit_issuance(
        a.issuance_approval.key(),
        &a.issuance_approval.body,
        signer,
        slot,
    );
    Ok(())
}

pub(crate) fn approve_issuance_record(ctx: Context<ApproveIssuance>) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let signer = a.approver.key();
    a.issuance_approval.body.approve(&a.project, signer, slot)?;
    emit_issuance(
        a.issuance_approval.key(),
        &a.issuance_approval.body,
        signer,
        slot,
    );
    Ok(())
}

pub(crate) fn execute_issuance(ctx: Context<Issue>, amount: u64) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let project_key = a.project.key();
    let approval_key = a.issuance_approval.key();
    let body = &mut a.issuance_approval.body;
    body.require_approved()?;
    body.require_current(&a.project, slot)?;
    require_eq!(body.amount, amount, ControlError::AmountMismatch);
    require_keys_eq!(
        body.recipient,
        a.recipient.key(),
        ControlError::RecipientMismatch
    );
    require_keys_eq!(body.mint, a.rwa_mint.key(), ControlError::MintMismatch);
    require!(
        a.rwa_mint.mint_authority == Some(a.mint_authority.key()).into()
            && a.rwa_mint.freeze_authority.is_none()
            && a.rwa_mint.decimals == a.project.rwa_decimals,
        ControlError::InvalidRwaMint
    );

    let instruction = token::spl_token::instruction::mint_to_checked(
        &a.token_program.key(),
        &a.rwa_mint.key(),
        &a.recipient.key(),
        &a.mint_authority.key(),
        &[],
        amount,
        a.project.rwa_decimals,
    )?;
    anchor_lang::solana_program::program::invoke_signed(
        &instruction,
        &[
            a.rwa_mint.to_account_info(),
            a.recipient.to_account_info(),
            a.mint_authority.to_account_info(),
        ],
        &[&[
            MINT_AUTHORITY_SEED,
            project_key.as_ref(),
            &[ctx.bumps.mint_authority],
        ]],
    )?;

    body.consume(slot);
    emit_issuance(approval_key, body, a.executor.key(), slot);
    Ok(())
}
