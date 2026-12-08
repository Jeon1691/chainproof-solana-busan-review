use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, TransferChecked};

use super::initialize::check_vault;
use crate::{error::ControlError, events::emit_payment, state::*};

#[derive(Accounts)]
#[instruction(id: [u8; 32])]
pub struct ProposePayment<'info> {
    pub project: Account<'info, Project>,
    #[account(
        init, payer = proposer, space = 8 + PaymentApproval::INIT_SPACE,
        seeds = [PAYMENT_SEED, project.key().as_ref(), id.as_ref()], bump,
    )]
    pub payment_approval: Account<'info, PaymentApproval>,
    #[account(mut, address = project.requester @ ControlError::Unauthorized)]
    pub proposer: Signer<'info>,
    #[account(address = project.payment_mint @ ControlError::MintMismatch)]
    pub payment_mint: Account<'info, Mint>,
    #[account(token::mint = payment_mint)]
    pub recipient: Account<'info, TokenAccount>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct ApprovePayment<'info> {
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = payment_approval.body.project == project.key(),
        seeds = [PAYMENT_SEED, project.key().as_ref(), payment_approval.body.id.as_ref()],
        bump = payment_approval.body.bump,
    )]
    pub payment_approval: Account<'info, PaymentApproval>,
    pub approver: Signer<'info>,
}

#[derive(Accounts)]
pub struct CancelPayment<'info> {
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = payment_approval.body.project == project.key(),
        seeds = [PAYMENT_SEED, project.key().as_ref(), payment_approval.body.id.as_ref()],
        bump = payment_approval.body.bump,
    )]
    pub payment_approval: Account<'info, PaymentApproval>,
    pub canceller: Signer<'info>,
}

#[derive(Accounts)]
pub struct Pay<'info> {
    #[account(mut)]
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = payment_approval.body.project == project.key(),
        seeds = [PAYMENT_SEED, project.key().as_ref(), payment_approval.body.id.as_ref()],
        bump = payment_approval.body.bump,
    )]
    pub payment_approval: Account<'info, PaymentApproval>,
    #[account(address = project.executor @ ControlError::Unauthorized)]
    pub executor: Signer<'info>,
    #[account(address = project.payment_mint @ ControlError::MintMismatch)]
    pub payment_mint: Account<'info, Mint>,
    #[account(mut, address = project.vault @ ControlError::InvalidVault)]
    pub vault: Account<'info, TokenAccount>,
    #[account(mut, token::mint = payment_mint)]
    pub recipient: Account<'info, TokenAccount>,
    /// CHECK: The vault authority is the canonical project PDA.
    #[account(seeds = [VAULT_AUTHORITY_SEED, project.key().as_ref()], bump)]
    pub vault_authority: UncheckedAccount<'info>,
    #[account(address = project.token_program)]
    pub token_program: Program<'info, Token>,
}

pub(crate) fn create_payment(
    ctx: Context<ProposePayment>,
    id: [u8; 32],
    document_hash: [u8; 32],
    amount: u64,
    expires_at_slot: u64,
    category: u8,
) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    require!(amount > 0, ControlError::ZeroAmount);
    require!(
        id != [0; 32] && document_hash != [0; 32],
        ControlError::EmptyIdentifier
    );
    valid_execution_slot(
        first_separate_slot(slot)?,
        a.project.delay_slots,
        expires_at_slot,
    )?;
    require_keys_eq!(
        a.project.category(category)?.recipient,
        a.recipient.key(),
        ControlError::RecipientNotAllowed
    );
    let signer = a.proposer.key();
    a.payment_approval.set_inner(PaymentApproval {
        body: ApprovalBody {
            project: a.project.key(),
            id,
            document_hash,
            mint: a.payment_mint.key(),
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
            bump: ctx.bumps.payment_approval,
        },
        category,
        execute_after_slot: 0,
        cancelled_by: Pubkey::default(),
        cancelled_at_slot: 0,
        cancellation_reason_code: 0,
    });
    emit_payment(&a.payment_approval, signer, slot);
    Ok(())
}

pub(crate) fn approve_payment_record(ctx: Context<ApprovePayment>) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let signer = a.approver.key();
    let approval = &mut a.payment_approval;
    approval.body.approve(&a.project, signer, slot)?;
    approval.execute_after_slot =
        valid_execution_slot(slot, a.project.delay_slots, approval.body.expires_at_slot)?;
    emit_payment(approval, signer, slot);
    Ok(())
}

pub(crate) fn cancel_payment_record(ctx: Context<CancelPayment>, reason_code: u8) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let signer = a.canceller.key();
    let approval = &mut a.payment_approval;
    require!(
        signer == a.project.approver || signer == a.project.auditor,
        ControlError::Unauthorized
    );
    require!(reason_code != 0, ControlError::MissingCancellationReason);
    approval.body.require_approved()?;
    require!(
        slot < approval.body.expires_at_slot,
        ControlError::ApprovalExpired
    );
    approval.body.status = ApprovalStatus::Cancelled;
    approval.cancelled_by = signer;
    approval.cancelled_at_slot = slot;
    approval.cancellation_reason_code = reason_code;
    emit_payment(approval, signer, slot);
    Ok(())
}

pub(crate) fn execute_payment(ctx: Context<Pay>, amount: u64) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let project = &mut a.project;
    let project_key = project.key();
    let approval = &mut a.payment_approval;
    approval.body.require_approved()?;
    approval.body.require_current(project, slot)?;
    require!(
        slot >= approval.execute_after_slot,
        ControlError::ExecutionDelay
    );
    require_eq!(approval.body.amount, amount, ControlError::AmountMismatch);
    require_keys_eq!(
        approval.body.recipient,
        a.recipient.key(),
        ControlError::RecipientMismatch
    );
    require_keys_eq!(
        approval.body.mint,
        a.payment_mint.key(),
        ControlError::MintMismatch
    );
    let category = project.category(approval.category)?;
    require_keys_eq!(
        category.recipient,
        a.recipient.key(),
        ControlError::RecipientNotAllowed
    );
    check_vault(project, &a.vault)?;
    require!(
        a.recipient.key() != a.vault.key(),
        ControlError::InvalidVault
    );
    require!(
        amount <= category.cap.saturating_sub(category.used),
        ControlError::CategoryCapExceeded
    );
    require!(
        amount <= project.project_cap.saturating_sub(project.project_used),
        ControlError::ProjectCapExceeded
    );
    require!(
        amount <= a.vault.amount,
        ControlError::InsufficientVaultBalance
    );

    let bump = [ctx.bumps.vault_authority];
    let vault_signer = &[VAULT_AUTHORITY_SEED, project_key.as_ref(), &bump];
    token::transfer_checked(
        CpiContext::new_with_signer(
            a.token_program.to_account_info(),
            TransferChecked {
                from: a.vault.to_account_info(),
                mint: a.payment_mint.to_account_info(),
                to: a.recipient.to_account_info(),
                authority: a.vault_authority.to_account_info(),
            },
            &[vault_signer],
        ),
        amount,
        project.payment_decimals,
    )?;

    project.project_used += amount;
    project.categories[usize::from(approval.category)].used += amount;
    approval.body.consume(slot);
    emit_payment(approval, a.executor.key(), slot);
    Ok(())
}
