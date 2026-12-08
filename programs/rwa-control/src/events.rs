use anchor_lang::prelude::*;

use crate::state::{ApprovalBody, ApprovalStatus, PaymentApproval, RoleUpdate};

#[event]
pub struct ProjectInitialized {
    pub project: Pubkey,
    pub project_id: [u8; 32],
    pub requester: Pubkey,
    pub approver: Pubkey,
    pub executor: Pubkey,
    pub auditor: Pubkey,
    pub rwa_mint: Pubkey,
    pub payment_mint: Pubkey,
    pub vault: Pubkey,
    pub slot: u64,
}

#[event]
pub struct IssuanceEvent {
    pub project: Pubkey,
    pub approval: Pubkey,
    pub id: [u8; 32],
    pub document_hash: [u8; 32],
    pub mint: Pubkey,
    pub recipient: Pubkey,
    pub amount: u64,
    pub expires_at_slot: u64,
    pub actor: Pubkey,
    pub status: ApprovalStatus,
    pub slot: u64,
}

pub(crate) fn emit_issuance(approval: Pubkey, body: &ApprovalBody, actor: Pubkey, slot: u64) {
    emit!(IssuanceEvent {
        project: body.project,
        approval,
        id: body.id,
        document_hash: body.document_hash,
        mint: body.mint,
        recipient: body.recipient,
        amount: body.amount,
        expires_at_slot: body.expires_at_slot,
        actor,
        status: body.status,
        slot,
    });
}

#[event]
pub struct PaymentEvent {
    pub project: Pubkey,
    pub approval: Pubkey,
    pub id: [u8; 32],
    pub document_hash: [u8; 32],
    pub mint: Pubkey,
    pub recipient: Pubkey,
    pub amount: u64,
    pub expires_at_slot: u64,
    pub actor: Pubkey,
    pub status: ApprovalStatus,
    pub slot: u64,
    pub category: u8,
    pub execute_after_slot: u64,
    pub cancellation_reason_code: u8,
}

pub(crate) fn emit_payment(approval: &Account<PaymentApproval>, actor: Pubkey, slot: u64) {
    let body = &approval.body;
    emit!(PaymentEvent {
        project: body.project,
        approval: approval.key(),
        id: body.id,
        document_hash: body.document_hash,
        mint: body.mint,
        recipient: body.recipient,
        amount: body.amount,
        expires_at_slot: body.expires_at_slot,
        actor,
        status: body.status,
        slot,
        category: approval.category,
        execute_after_slot: approval.execute_after_slot,
        cancellation_reason_code: approval.cancellation_reason_code,
    });
}

#[event]
pub struct RoleUpdateEvent {
    pub project: Pubkey,
    pub role_update: Pubkey,
    pub id: [u8; 32],
    pub role: u8,
    pub old_key: Pubkey,
    pub replacement: Pubkey,
    pub actor: Pubkey,
    pub status: ApprovalStatus,
    pub slot: u64,
    pub execute_after_slot: u64,
    pub expires_at_slot: u64,
}

pub(crate) fn emit_role_update(change: &Account<RoleUpdate>, actor: Pubkey, slot: u64) {
    emit!(RoleUpdateEvent {
        project: change.project,
        role_update: change.key(),
        id: change.id,
        role: change.role,
        old_key: change.old_key,
        replacement: change.replacement,
        actor,
        status: change.status,
        slot,
        execute_after_slot: change.execute_after_slot,
        expires_at_slot: change.expires_at_slot,
    });
}
