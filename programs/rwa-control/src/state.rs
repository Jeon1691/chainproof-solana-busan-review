use crate::error::ControlError;
use anchor_lang::prelude::*;
use solana_curve25519::edwards::{validate_edwards, PodEdwardsPoint};

pub const PROJECT_SEED: &[u8] = b"project";
pub const MINT_AUTHORITY_SEED: &[u8] = b"mint_authority";
pub const VAULT_AUTHORITY_SEED: &[u8] = b"vault_authority";
pub const VAULT_SEED: &[u8] = b"vault";
pub const ISSUANCE_SEED: &[u8] = b"issuance";
pub const PAYMENT_SEED: &[u8] = b"payment";
pub const ROLE_UPDATE_SEED: &[u8] = b"role_update";

#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct InitializeProjectArgs {
    pub project_id: [u8; 32],
    pub approver: Pubkey,
    pub executor: Pubkey,
    pub auditor: Pubkey,
    pub project_cap: u64,
    pub installation_cap: u64,
    pub metering_cap: u64,
    pub delay_slots: u64,
}

#[account]
#[derive(InitSpace)]
pub struct Project {
    pub project_id: [u8; 32],
    pub initializer: Pubkey,
    pub requester: Pubkey,
    pub approver: Pubkey,
    pub executor: Pubkey,
    pub auditor: Pubkey,
    pub rwa_mint: Pubkey,
    pub payment_mint: Pubkey,
    pub token_program: Pubkey,
    pub vault: Pubkey,
    pub mint_authority: Pubkey,
    pub vault_authority: Pubkey,
    pub rwa_decimals: u8,
    pub payment_decimals: u8,
    pub project_cap: u64,
    pub project_used: u64,
    pub categories: [SpendCategory; 2],
    pub delay_slots: u64,
    pub approval_epoch: u64,
    pub governance_epoch: u64,
    pub bump: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, InitSpace)]
pub struct SpendCategory {
    pub recipient: Pubkey,
    pub cap: u64,
    pub used: u64,
}

impl Project {
    pub fn category(&self, category: u8) -> Result<&SpendCategory> {
        self.categories
            .get(usize::from(category))
            .ok_or_else(|| error!(ControlError::InvalidCategory))
    }

    pub fn role_key(&self, role: Role) -> Pubkey {
        match role {
            Role::Requester => self.requester,
            Role::Approver => self.approver,
            Role::Executor => self.executor,
            Role::Auditor => self.auditor,
        }
    }

    pub fn validate_roles(&self) -> Result<()> {
        let roles = [self.requester, self.approver, self.executor, self.auditor];
        for (index, key) in roles.iter().enumerate() {
            require!(
                valid_wallet(*key) && !roles[..index].contains(key),
                ControlError::InvalidRoleConfiguration
            );
        }
        Ok(())
    }
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Eq, PartialEq, InitSpace)]
pub enum ApprovalStatus {
    Proposed,
    Approved,
    Consumed,
    Cancelled,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, InitSpace)]
pub enum Role {
    Requester,
    Approver,
    Executor,
    Auditor,
}

impl TryFrom<u8> for Role {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        match value {
            0 => Ok(Self::Requester),
            1 => Ok(Self::Approver),
            2 => Ok(Self::Executor),
            3 => Ok(Self::Auditor),
            _ => err!(ControlError::InvalidRole),
        }
    }
}

#[account]
#[derive(InitSpace)]
pub struct IssuanceApproval {
    pub body: ApprovalBody,
}

#[account]
#[derive(InitSpace)]
pub struct PaymentApproval {
    pub body: ApprovalBody,
    pub category: u8,
    pub execute_after_slot: u64,
    pub cancelled_by: Pubkey,
    pub cancelled_at_slot: u64,
    pub cancellation_reason_code: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, InitSpace)]
pub struct ApprovalBody {
    pub project: Pubkey,
    pub id: [u8; 32],
    pub document_hash: [u8; 32],
    pub mint: Pubkey,
    pub recipient: Pubkey,
    pub amount: u64,
    pub expires_at_slot: u64,
    pub proposer: Pubkey,
    pub approver: Pubkey,
    pub proposed_at_slot: u64,
    pub approved_at_slot: u64,
    pub consumed_at_slot: u64,
    pub approval_epoch: u64,
    pub status: ApprovalStatus,
    pub bump: u8,
}

impl ApprovalBody {
    pub fn require_proposed(&self) -> Result<()> {
        match self.status {
            ApprovalStatus::Proposed => Ok(()),
            ApprovalStatus::Approved => err!(ControlError::AlreadyApproved),
            ApprovalStatus::Consumed => err!(ControlError::ApprovalConsumed),
            ApprovalStatus::Cancelled => err!(ControlError::ApprovalCancelled),
        }
    }

    pub fn require_approved(&self) -> Result<()> {
        match self.status {
            ApprovalStatus::Proposed => err!(ControlError::ApprovalRequired),
            ApprovalStatus::Approved => Ok(()),
            ApprovalStatus::Consumed => err!(ControlError::ApprovalConsumed),
            ApprovalStatus::Cancelled => err!(ControlError::ApprovalCancelled),
        }
    }

    pub fn require_current(&self, project: &Project, slot: u64) -> Result<()> {
        require!(slot < self.expires_at_slot, ControlError::ApprovalExpired);
        require_eq!(
            self.approval_epoch,
            project.approval_epoch,
            ControlError::StaleApproval
        );
        Ok(())
    }

    pub fn approve(&mut self, project: &Project, approver: Pubkey, slot: u64) -> Result<()> {
        check_approver(project, self.proposer, approver)?;
        self.require_proposed()?;
        self.require_current(project, slot)?;
        require!(
            slot > self.proposed_at_slot,
            ControlError::SeparateApprovalSlot
        );
        self.approver = approver;
        self.approved_at_slot = slot;
        self.status = ApprovalStatus::Approved;
        Ok(())
    }

    pub fn consume(&mut self, slot: u64) {
        self.status = ApprovalStatus::Consumed;
        self.consumed_at_slot = slot;
    }
}

#[account]
#[derive(InitSpace)]
pub struct RoleUpdate {
    pub project: Pubkey,
    pub id: [u8; 32],
    pub role: u8,
    pub old_key: Pubkey,
    pub replacement: Pubkey,
    pub proposer: Pubkey,
    pub approver: Pubkey,
    pub proposed_at_slot: u64,
    pub approved_at_slot: u64,
    pub execute_after_slot: u64,
    pub expires_at_slot: u64,
    pub consumed_at_slot: u64,
    pub governance_epoch: u64,
    pub status: ApprovalStatus,
    pub bump: u8,
}

pub fn check_approver(project: &Project, proposer: Pubkey, approver: Pubkey) -> Result<()> {
    require_keys_neq!(proposer, approver, ControlError::SelfApproval);
    require_keys_eq!(project.approver, approver, ControlError::Unauthorized);
    Ok(())
}

pub fn first_separate_slot(slot: u64) -> Result<u64> {
    slot.checked_add(1)
        .ok_or(error!(ControlError::ArithmeticOverflow))
}

pub fn valid_execution_slot(slot: u64, delay: u64, expiry: u64) -> Result<u64> {
    let earliest = slot
        .checked_add(delay)
        .ok_or(error!(ControlError::ArithmeticOverflow))?;
    require!(earliest < expiry, ControlError::InvalidExpiry);
    Ok(earliest)
}

pub fn valid_wallet(key: Pubkey) -> bool {
    key != Pubkey::default() && validate_edwards(&PodEdwardsPoint(key.to_bytes()))
}
