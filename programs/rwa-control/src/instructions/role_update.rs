use anchor_lang::prelude::*;

use crate::{error::ControlError, events::emit_role_update, state::*};

#[derive(Accounts)]
#[instruction(id: [u8; 32])]
pub struct ProposeRoleUpdate<'info> {
    pub project: Account<'info, Project>,
    #[account(
        init, payer = proposer, space = 8 + RoleUpdate::INIT_SPACE,
        seeds = [ROLE_UPDATE_SEED, project.key().as_ref(), id.as_ref()], bump,
    )]
    pub role_update: Account<'info, RoleUpdate>,
    #[account(mut, address = project.requester @ ControlError::Unauthorized)]
    pub proposer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct ApproveRoleUpdate<'info> {
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = role_update.project == project.key(),
        seeds = [ROLE_UPDATE_SEED, project.key().as_ref(), role_update.id.as_ref()],
        bump = role_update.bump,
    )]
    pub role_update: Account<'info, RoleUpdate>,
    pub approver: Signer<'info>,
}

#[derive(Accounts)]
pub struct UpdateRole<'info> {
    #[account(mut)]
    pub project: Account<'info, Project>,
    #[account(
        mut, constraint = role_update.project == project.key(),
        seeds = [ROLE_UPDATE_SEED, project.key().as_ref(), role_update.id.as_ref()],
        bump = role_update.bump,
    )]
    pub role_update: Account<'info, RoleUpdate>,
    #[account(address = project.requester @ ControlError::Unauthorized)]
    pub executor: Signer<'info>,
}

pub(crate) fn create_role_update(
    ctx: Context<ProposeRoleUpdate>,
    id: [u8; 32],
    role: u8,
    replacement: Pubkey,
    expires_at_slot: u64,
) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let signer = a.proposer.key();
    let old_key = a.project.role_key(Role::try_from(role)?);
    require!(id != [0; 32], ControlError::EmptyIdentifier);
    require_keys_neq!(old_key, replacement, ControlError::RoleUnchanged);
    require!(
        valid_wallet(replacement)
            && ![
                a.project.requester,
                a.project.approver,
                a.project.executor,
                a.project.auditor
            ]
            .contains(&replacement),
        ControlError::InvalidRoleConfiguration
    );
    valid_execution_slot(
        first_separate_slot(slot)?,
        a.project.delay_slots,
        expires_at_slot,
    )?;
    a.role_update.set_inner(RoleUpdate {
        project: a.project.key(),
        id,
        role,
        old_key,
        replacement,
        proposer: signer,
        approver: Pubkey::default(),
        proposed_at_slot: slot,
        approved_at_slot: 0,
        execute_after_slot: 0,
        expires_at_slot,
        consumed_at_slot: 0,
        governance_epoch: a.project.governance_epoch,
        status: ApprovalStatus::Proposed,
        bump: ctx.bumps.role_update,
    });
    emit_role_update(&a.role_update, signer, slot);
    Ok(())
}

pub(crate) fn approve_role_update_record(ctx: Context<ApproveRoleUpdate>) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let signer = a.approver.key();
    let change = &mut a.role_update;
    check_approver(&a.project, change.proposer, signer)?;
    match change.status {
        ApprovalStatus::Proposed => (),
        ApprovalStatus::Approved => return err!(ControlError::AlreadyApproved),
        ApprovalStatus::Consumed => return err!(ControlError::ApprovalConsumed),
        ApprovalStatus::Cancelled => return err!(ControlError::ApprovalCancelled),
    }
    check_current(&a.project, change, slot)?;
    require!(
        slot > change.proposed_at_slot,
        ControlError::SeparateApprovalSlot
    );
    change.execute_after_slot =
        valid_execution_slot(slot, a.project.delay_slots, change.expires_at_slot)?;
    change.approver = signer;
    change.approved_at_slot = slot;
    change.status = ApprovalStatus::Approved;
    emit_role_update(change, signer, slot);
    Ok(())
}

pub(crate) fn execute_role_update(ctx: Context<UpdateRole>) -> Result<()> {
    let a = ctx.accounts;
    let slot = Clock::get()?.slot;
    let change = &mut a.role_update;
    let project = &mut a.project;
    match change.status {
        ApprovalStatus::Approved => (),
        ApprovalStatus::Proposed => return err!(ControlError::ApprovalRequired),
        ApprovalStatus::Consumed => return err!(ControlError::ApprovalConsumed),
        ApprovalStatus::Cancelled => return err!(ControlError::ApprovalCancelled),
    }
    check_current(project, change, slot)?;
    require!(
        slot >= change.execute_after_slot,
        ControlError::ExecutionDelay
    );
    let role = Role::try_from(change.role)?;
    require_keys_eq!(
        project.role_key(role),
        change.old_key,
        ControlError::StaleApproval
    );
    match role {
        Role::Requester => project.requester = change.replacement,
        Role::Approver => project.approver = change.replacement,
        Role::Executor => project.executor = change.replacement,
        Role::Auditor => project.auditor = change.replacement,
    }
    project.validate_roles()?;
    project.governance_epoch = increment(project.governance_epoch)?;
    if matches!(role, Role::Requester | Role::Approver) {
        project.approval_epoch = increment(project.approval_epoch)?;
    }
    change.status = ApprovalStatus::Consumed;
    change.consumed_at_slot = slot;
    emit_role_update(change, a.executor.key(), slot);
    Ok(())
}

fn check_current(project: &Project, change: &RoleUpdate, slot: u64) -> Result<()> {
    require!(slot < change.expires_at_slot, ControlError::ApprovalExpired);
    require_eq!(
        project.governance_epoch,
        change.governance_epoch,
        ControlError::StaleApproval
    );
    Ok(())
}

fn increment(value: u64) -> Result<u64> {
    value
        .checked_add(1)
        .ok_or(error!(ControlError::ArithmeticOverflow))
}
