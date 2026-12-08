use anchor_lang::prelude::*;

#[error_code]
pub enum ControlError {
    #[msg("The signer does not hold the required project role")]
    Unauthorized,
    #[msg("A requester cannot approve their own proposal")]
    SelfApproval,
    #[msg("The approval has already been consumed")]
    ApprovalConsumed,
    #[msg("The approval has been cancelled")]
    ApprovalCancelled,
    #[msg("The approval is past its expiry slot")]
    ApprovalExpired,
    #[msg("The approval is still a proposal")]
    ApprovalRequired,
    #[msg("The proposal has already been approved")]
    AlreadyApproved,
    #[msg("The request amount differs from the approved amount")]
    AmountMismatch,
    #[msg("The recipient token account differs from the approved recipient")]
    RecipientMismatch,
    #[msg("This token account is not the registered recipient for the category")]
    RecipientNotAllowed,
    #[msg("This mint is not registered for the request")]
    MintMismatch,
    #[msg("The approval has not reached its execution slot")]
    ExecutionDelay,
    #[msg("The payment would exceed the spending category limit")]
    CategoryCapExceeded,
    #[msg("The payment would exceed the project spending limit")]
    ProjectCapExceeded,
    #[msg("The vault has insufficient funds")]
    InsufficientVaultBalance,
    #[msg("The project vault does not satisfy its custody policy")]
    InvalidVault,
    #[msg("The RWA mint must start with zero supply and the project mint authority")]
    InvalidRwaMint,
    #[msg("Mints must be distinct, unfrozen classic SPL tokens other than wrapped SOL")]
    InvalidMintConfiguration,
    #[msg("The project roles must be independent valid wallet keys")]
    InvalidRoleConfiguration,
    #[msg("The project caps, delay, or registered recipients are invalid")]
    InvalidPolicy,
    #[msg("Unknown spending category")]
    InvalidCategory,
    #[msg("Unknown project role")]
    InvalidRole,
    #[msg("An amount must be greater than zero")]
    ZeroAmount,
    #[msg("An identifier or document hash cannot be empty")]
    EmptyIdentifier,
    #[msg("The proposal expiry must leave room for the minimum execution delay")]
    InvalidExpiry,
    #[msg("The active project roles have changed since this request was made")]
    StaleApproval,
    #[msg("The requested role change does not change the current key")]
    RoleUnchanged,
    #[msg("Arithmetic would overflow")]
    ArithmeticOverflow,
    #[msg("Cancellation requires a nonzero reason code")]
    MissingCancellationReason,
    #[msg("Approval must be recorded in a later slot than the proposal")]
    SeparateApprovalSlot,
}
