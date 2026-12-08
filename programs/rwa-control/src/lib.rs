use anchor_lang::prelude::*;

pub mod error;
pub mod events;
pub mod instructions;
pub mod state;

use instructions::*;
use state::InitializeProjectArgs;

declare_id!("4oi131hax2xQt7scxER246reP4rrGHCwAh42w5oWV4mJ");

#[program]
pub mod rwa_control {
    use super::*;

    pub fn initialize_project(
        ctx: Context<InitializeProject>,
        args: InitializeProjectArgs,
    ) -> Result<()> {
        initialize::run(ctx, args)
    }

    pub fn propose_issuance(
        ctx: Context<ProposeIssuance>,
        id: [u8; 32],
        document_hash: [u8; 32],
        amount: u64,
        expires_at_slot: u64,
    ) -> Result<()> {
        issuance::create_issuance(ctx, id, document_hash, amount, expires_at_slot)
    }

    pub fn approve_issuance(ctx: Context<ApproveIssuance>) -> Result<()> {
        issuance::approve_issuance_record(ctx)
    }

    pub fn issue(ctx: Context<Issue>, amount: u64) -> Result<()> {
        issuance::execute_issuance(ctx, amount)
    }

    pub fn propose_payment(
        ctx: Context<ProposePayment>,
        id: [u8; 32],
        document_hash: [u8; 32],
        amount: u64,
        expires_at_slot: u64,
        category: u8,
    ) -> Result<()> {
        payment::create_payment(ctx, id, document_hash, amount, expires_at_slot, category)
    }

    pub fn approve_payment(ctx: Context<ApprovePayment>) -> Result<()> {
        payment::approve_payment_record(ctx)
    }

    pub fn cancel_payment(ctx: Context<CancelPayment>, reason_code: u8) -> Result<()> {
        payment::cancel_payment_record(ctx, reason_code)
    }

    pub fn pay(ctx: Context<Pay>, amount: u64) -> Result<()> {
        payment::execute_payment(ctx, amount)
    }

    pub fn propose_role_update(
        ctx: Context<ProposeRoleUpdate>,
        id: [u8; 32],
        role: u8,
        replacement: Pubkey,
        expires_at_slot: u64,
    ) -> Result<()> {
        role_update::create_role_update(ctx, id, role, replacement, expires_at_slot)
    }

    pub fn approve_role_update(ctx: Context<ApproveRoleUpdate>) -> Result<()> {
        role_update::approve_role_update_record(ctx)
    }

    pub fn update_role(ctx: Context<UpdateRole>) -> Result<()> {
        role_update::execute_role_update(ctx)
    }
}
