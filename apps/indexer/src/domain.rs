use crate::config::{Invoice, Project};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
};
use utoipa::ToSchema;

pub const RULES_VERSION: &str = "chainproof-v1";

pub mod integer {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(D::Error::custom("expected unsigned decimal integer string"));
        }
        value.parse().map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Finality {
    Confirmed,
    Finalized,
}

impl Finality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Finalized => "finalized",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Approved,
    Pending,
    Finalized,
    Rejected,
    NeedsReview,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Funding,
    Payment,
    Issuance,
    Approval,
    AuthorityChange,
    Cancellation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Onchain,
    Preflight,
    Collector,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Synthetic,
    DevnetRpc,
    LocalnetRpc,
    OperatorPreflight,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reconciliation {
    Matched,
    MissingApproval,
    MissingInvoice,
    Mismatch,
    DuplicatePayment,
}

impl Reconciliation {
    pub fn code(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::MissingApproval => "missing_approval",
            Self::MissingInvoice => "missing_invoice",
            Self::Mismatch => "mismatch",
            Self::DuplicatePayment => "duplicate_payment",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    #[default]
    Open,
    InReview,
    Resolved,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Live,
    Replay,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    Healthy,
    Delayed,
    Recovering,
    Replay,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    pub signature: String,
    #[schema(value_type = String)]
    #[serde(with = "integer")]
    pub slot: u64,
    pub instruction_index: u32,
    pub inner_instruction_index: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TokenAmount {
    pub amount_raw: String,
    pub decimals: u8,
    pub mint: String,
}

impl TokenAmount {
    pub fn new(value: impl Display, decimals: u8, mint: &str) -> Self {
        Self {
            amount_raw: value.to_string(),
            decimals,
            mint: mint.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceMetadata {
    pub provenance: Provenance,
    pub observed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub approval_account: Option<String>,
    pub document_hash: Option<String>,
    pub proposer: Option<String>,
    pub approver: Option<String>,
    pub proposal_transaction: Option<Transaction>,
    pub approval_transaction: Option<Transaction>,
    pub invoice_version: Option<u32>,
    pub approved_amount: Option<TokenAmount>,
    pub expires_at_slot: Option<String>,
    pub execute_after_slot: Option<String>,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventDetail {
    pub event_id: String,
    pub kind: Kind,
    pub status: Status,
    pub source: Source,
    pub finality: Option<Finality>,
    pub transaction: Option<Transaction>,
    pub approval_id: Option<String>,
    pub payment_id: Option<String>,
    pub category_id: Option<String>,
    pub amount: Option<TokenAmount>,
    pub source_account: Option<String>,
    pub recipient_account: Option<String>,
    pub reason_code: Option<String>,
    pub reconciliation: Option<Reconciliation>,
    pub occurred_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
    pub source_metadata: SourceMetadata,
    pub evidence: Evidence,
    #[schema(value_type = Option<Object>)]
    pub raw_transaction: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    pub alert_id: String,
    pub event_id: Option<String>,
    pub reason_code: String,
    pub source: Source,
    pub review_status: ReviewStatus,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub review_reason: Option<String>,
    pub occurred_at: DateTime<Utc>,
    pub amount: Option<TokenAmount>,
    pub kind: String,
    pub auto_cleared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancellation_transaction: Option<Transaction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub status: CoverageStatus,
    pub complete: bool,
    pub last_rpc_success_at: Option<DateTime<Utc>>,
    pub last_verified_slot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub finalized_inflows: Option<TokenAmount>,
    pub finalized_spend: Option<TokenAmount>,
    pub vault_balance: Option<TokenAmount>,
    pub pending_outflow: Option<TokenAmount>,
    pub unreconciled_outflow: Option<TokenAmount>,
    pub unreconciled_outflow_count: u64,
    pub open_alert_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpendLimit {
    pub category_id: String,
    pub cap: TokenAmount,
    pub finalized_used: Option<TokenAmount>,
    pub remaining: Option<TokenAmount>,
    pub pending: Option<TokenAmount>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FlowEdge {
    pub edge_id: String,
    pub source_account: String,
    pub destination_account: String,
    pub amount: TokenAmount,
    pub status: Status,
    pub event_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VaultVerificationStatus {
    Matched,
    NeedsReview,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VaultVerification {
    pub status: VaultVerificationStatus,
    pub comparison_slot: String,
    pub vault_account: String,
    pub ledger_balance: Option<TokenAmount>,
    pub observed_balance: TokenAmount,
    pub observed_at: DateTime<Utc>,
    pub provenance: Provenance,
    pub response_body: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeAuthorityStatus {
    Immutable,
    Upgradable,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SquadsMember {
    pub address: String,
    pub permissions_mask: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SquadsProposal {
    pub address: String,
    pub index: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SquadsGovernance {
    pub multisig: String,
    pub threshold: u16,
    pub time_lock_seconds: u32,
    pub config_authority: Option<String>,
    pub members: Vec<SquadsMember>,
    pub proposals: Vec<SquadsProposal>,
    pub proposals_complete: bool,
}

impl SquadsGovernance {
    pub fn same_policy_as(&self, previous: &Self) -> bool {
        self.multisig == previous.multisig
            && self.threshold == previous.threshold
            && self.time_lock_seconds == previous.time_lock_seconds
            && self.config_authority == previous.config_authority
            && self.members == previous.members
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProgramUpgradeAuthority {
    pub program: String,
    pub status: UpgradeAuthorityStatus,
    pub authority: Option<String>,
    pub loader: Option<String>,
    pub program_data: Option<String>,
    pub observed_slot: Option<String>,
    pub observed_at: Option<DateTime<Utc>>,
    pub deployment_slot: Option<String>,
    pub provenance: Option<Provenance>,
    pub rpc_source: Option<String>,
    pub response_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squads: Option<SquadsGovernance>,
}

impl ProgramUpgradeAuthority {
    pub fn unknown(program: String) -> Self {
        Self {
            program,
            status: UpgradeAuthorityStatus::Unknown,
            authority: None,
            loader: None,
            program_data: None,
            observed_slot: None,
            observed_at: None,
            deployment_slot: None,
            provenance: None,
            rpc_source: None,
            response_body: None,
            squads: None,
        }
    }

    pub fn same_authority_as(&self, previous: &Self) -> bool {
        self.status == previous.status
            && self.authority == previous.authority
            && self.loader == previous.loader
            && self.program_data == previous.program_data
            && self.deployment_slot == previous.deployment_slot
            && self.squads == previous.squads
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSnapshot {
    pub schema_version: u8,
    pub project_id: String,
    pub cluster: String,
    pub mode: Mode,
    pub revision: String,
    pub as_of_slot: Option<String>,
    pub coverage: Coverage,
    pub summary: Summary,
    pub spend_limits: Vec<SpendLimit>,
    pub flows: Vec<FlowEdge>,
    pub alerts: Vec<Alert>,
    pub events: Vec<EventDetail>,
    pub scenario_id: Option<String>,
    pub replay_step: Option<usize>,
    pub replay_steps: Vec<ReplayStep>,
    pub programs: Vec<Program>,
    pub vault_account: String,
    pub provenance: Option<Provenance>,
    #[serde(default)]
    pub vault_verification: Option<VaultVerification>,
    pub program_upgrade_authority: ProgramUpgradeAuthority,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplayStep {
    pub replay_step: usize,
    pub label: String,
    pub observed_at: DateTime<Utc>,
    pub slot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Program {
    pub kind: String,
    pub address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalTerms {
    pub id: String,
    pub document_hash: String,
    pub amount: u64,
    pub expires_at_slot: u64,
    pub category_id: Option<String>,
    pub recipient: String,
    pub mint: String,
    pub signer: String,
    pub business: Kind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Action {
    Funding,
    VaultOutflow { controlled: bool },
    Mint,
    Propose(ApprovalTerms),
    Approve { signer: String, business: Kind },
    Reject(Kind),
    AuthorityChange,
    Cancellation,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LedgerEvent {
    pub transaction: Transaction,
    pub action: Action,
    pub finality: Finality,
    pub amount: Option<u64>,
    pub decimals: u8,
    pub mint: Option<String>,
    pub source_account: Option<String>,
    pub recipient_account: Option<String>,
    pub approval_account: Option<String>,
    pub reason_code: Option<String>,
    pub execute_after_slot: Option<u64>,
    pub occurred_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
    pub provenance: Provenance,
}

impl LedgerEvent {
    pub fn id(&self, cluster: &str) -> String {
        format!(
            "{cluster}:{}:{}:{}",
            self.transaction.signature,
            self.transaction.instruction_index,
            self.transaction
                .inner_instruction_index
                .map_or_else(|| "outer".to_string(), |index| index.to_string())
        )
    }

    pub fn value(&self) -> Option<TokenAmount> {
        Some(TokenAmount::new(
            self.amount?,
            self.decimals,
            self.mint.as_deref()?,
        ))
    }
}

#[derive(Default)]
pub struct Window {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
}

impl Window {
    fn contains(&self, time: Option<DateTime<Utc>>) -> bool {
        time.map_or(self.from.is_none() && self.to.is_none(), |time| {
            self.from.is_none_or(|from| time >= from) && self.to.is_none_or(|to| time < to)
        })
    }
}

pub struct ReviewMetadata {
    pub status: ReviewStatus,
    pub reason: String,
    pub reviewed_at: DateTime<Utc>,
}

pub struct ViewInput<'a> {
    pub project: &'a Project,
    pub events: &'a [LedgerEvent],
    pub invoices: &'a [Invoice],
    pub attempts: &'a [EventDetail],
    pub recorded_alerts: &'a [Alert],
    pub reviews: &'a BTreeMap<String, ReviewMetadata>,
    pub revision: String,
    pub coverage: Coverage,
    pub mode: Mode,
    pub scenario_id: Option<String>,
    pub replay_step: Option<usize>,
    pub replay_steps: Vec<ReplayStep>,
    pub provenance: Option<Provenance>,
    pub window: Window,
    pub now: DateTime<Utc>,
}

pub fn build_view(input: ViewInput<'_>) -> ProjectSnapshot {
    let project = input.project;
    let mut events: Vec<&LedgerEvent> = input.events.iter().collect();
    events.sort_by_key(|event| {
        (
            event.transaction.slot,
            &event.transaction.signature,
            event.transaction.instruction_index,
            event.transaction.inner_instruction_index,
        )
    });
    let mut invoices = BTreeMap::<&str, &Invoice>::new();
    for invoice in input.invoices {
        if invoices
            .get(invoice.payment_id.as_str())
            .is_none_or(|previous| previous.version < invoice.version)
        {
            invoices.insert(invoice.payment_id.as_str(), invoice);
        }
    }
    let mut proposals = BTreeMap::new();
    let mut approvals = BTreeMap::new();
    let mut closed = BTreeMap::new();
    for event in &events {
        if let (Finality::Finalized, Some(account)) =
            (event.finality, event.approval_account.as_deref())
        {
            match &event.action {
                Action::Propose(terms) => {
                    proposals.insert(account, (*event, terms));
                }
                Action::Approve { signer, business } => {
                    approvals.insert(account, (*event, signer, business));
                }
                Action::Cancellation | Action::VaultOutflow { controlled: true } => {
                    closed.entry(account).or_insert(*event);
                }
                _ => {}
            }
        }
    }

    let known = input.coverage.last_verified_slot.is_some();
    let verified_slot = input
        .coverage
        .last_verified_slot
        .as_deref()
        .and_then(|slot| slot.parse::<u64>().ok());
    let payment_amount =
        |value| TokenAmount::new(value, project.payment_decimals, &project.payment_mint);
    let mut categorized = BTreeMap::<String, (u128, u128)>::new();
    let mut paid = BTreeSet::new();
    let mut invoice_origins = BTreeMap::<String, &str>::new();
    let mut edges = BTreeMap::<(String, String, u8), (u128, Vec<String>)>::new();
    let mut alerts: BTreeMap<String, Alert> = input
        .recorded_alerts
        .iter()
        .map(|alert| {
            let mut alert = alert.clone();
            if alert.event_id.is_some() {
                alert.auto_cleared = true;
            }
            (alert.alert_id.clone(), alert)
        })
        .collect();
    let mut finalized_inflows = 0u128;
    let mut finalized_outflows = 0u128;
    let mut window_inflows = 0u128;
    let mut finalized_spend = 0u128;
    let mut pending_outflow = 0u128;
    let mut unreconciled_outflow = 0u128;
    let mut unreconciled_count = 0u64;
    let mut details = Vec::new();

    for event in events {
        let amount = u128::from(event.amount.unwrap_or_default());
        let finalized = event.finality == Finality::Finalized;
        let in_window = input.window.contains(event.occurred_at);
        let mut detail = to_detail(event, project);
        let account = event.approval_account.as_deref();
        let proposal = account.and_then(|account| proposals.get(account));
        let approval = account.and_then(|account| approvals.get(account));
        if let Some((reference, terms)) = proposal {
            detail.approval_id = Some(terms.id.clone());
            detail.category_id.clone_from(&terms.category_id);
            detail.evidence.document_hash = Some(terms.document_hash.clone());
            detail.evidence.expires_at_slot = Some(terms.expires_at_slot.to_string());
            detail.evidence.proposer = Some(terms.signer.clone());
            detail.evidence.proposal_transaction = Some(reference.transaction.clone());
            if terms.business == Kind::Payment {
                detail.payment_id = Some(terms.id.clone());
            }
            if detail.kind == Kind::Approval {
                detail.amount = Some(TokenAmount::new(terms.amount, event.decimals, &terms.mint));
                detail.recipient_account = Some(terms.recipient.clone());
            }
        }
        if let Some((reference, signer, _)) = approval {
            detail.evidence.approver = Some((*signer).clone());
            detail.evidence.approval_transaction = Some(reference.transaction.clone());
            detail.evidence.execute_after_slot =
                reference.execute_after_slot.map(|slot| slot.to_string());
            if let Some((_, terms)) = proposal {
                let decimals = if terms.business == Kind::Payment {
                    project.payment_decimals
                } else {
                    project.rwa_decimals
                };
                detail.evidence.approved_amount =
                    Some(TokenAmount::new(terms.amount, decimals, &terms.mint));
            }
        }
        match &event.action {
            Action::Funding if finalized => {
                finalized_inflows += amount;
                if in_window {
                    window_inflows += amount;
                }
            }
            Action::VaultOutflow { controlled } => {
                if finalized {
                    finalized_outflows += amount;
                    let valid_approval =
                        *controlled && verify_approval(event, proposal, approval, Kind::Payment);
                    if valid_approval {
                        if let Some(category) = &detail.category_id {
                            categorized.entry(category.clone()).or_default().0 += amount;
                        }
                    }
                    let reconciliation = if !valid_approval {
                        Reconciliation::MissingApproval
                    } else {
                        let terms = proposal.expect("verified approval has proposal").1;
                        match invoices.get(terms.id.as_str()) {
                            None => Reconciliation::MissingInvoice,
                            Some(invoice) => {
                                detail.evidence.invoice_version = Some(invoice.version);
                                if invoice.recipient_account != terms.recipient
                                    || invoice.mint != terms.mint
                                    || invoice.amount_raw != terms.amount
                                    || terms.category_id.as_ref() != Some(&invoice.category_id)
                                    || !invoice
                                        .document_hash
                                        .eq_ignore_ascii_case(&terms.document_hash)
                                {
                                    Reconciliation::Mismatch
                                } else if !paid.insert(terms.id.as_str()) {
                                    Reconciliation::DuplicatePayment
                                } else {
                                    Reconciliation::Matched
                                }
                            }
                        }
                    };
                    detail.reconciliation = Some(reconciliation);
                    if reconciliation != Reconciliation::Matched {
                        detail.status = Status::NeedsReview;
                        detail.reason_code = Some(reconciliation.code().to_string());
                        add_alert(
                            &mut alerts,
                            &detail,
                            reconciliation.code(),
                            "reconciliation",
                        );
                        if in_window {
                            unreconciled_outflow += amount;
                            unreconciled_count += 1;
                        }
                    } else if in_window {
                        finalized_spend += amount;
                    }
                } else {
                    if in_window {
                        pending_outflow += amount;
                    }
                    if let Some(category) = &detail.category_id {
                        categorized.entry(category.clone()).or_default().1 += amount;
                    }
                }
            }
            Action::Mint
                if finalized && !verify_approval(event, proposal, approval, Kind::Issuance) =>
            {
                detail.status = Status::NeedsReview;
                detail.reason_code = Some("missing_approval".to_string());
                add_alert(&mut alerts, &detail, "missing_approval", "reconciliation");
            }
            Action::Propose(terms) if finalized && terms.business == Kind::Payment => {
                if let Some(account) = account {
                    let first = invoice_origins
                        .entry(terms.document_hash.to_ascii_lowercase())
                        .or_insert(account);
                    if *first != account {
                        add_alert(
                            &mut alerts,
                            &detail,
                            "invoice_hash_reused",
                            "reconciliation",
                        );
                    }
                }
            }
            Action::Reject(_) => {
                if let Some(reason) = detail.reason_code.as_deref() {
                    add_alert(&mut alerts, &detail, reason, "rejection");
                }
            }
            Action::AuthorityChange => {
                add_alert(
                    &mut alerts,
                    &detail,
                    event.reason_code.as_deref().unwrap_or("authority_change"),
                    "authority",
                );
            }
            Action::Approve {
                business: Kind::Payment,
                ..
            } if finalized => {
                if let Some((_, terms)) = proposal {
                    let closing = account.and_then(|account| closed.get(account));
                    let waiting = verified_slot.is_some_and(|slot| slot < terms.expires_at_slot)
                        && event
                            .execute_after_slot
                            .zip(verified_slot)
                            .is_some_and(|(ready, verified)| verified < ready);
                    if closing.is_none() && waiting {
                        add_alert(&mut alerts, &detail, "execution_wait", "waiting");
                    } else if let (Some(closing), Some(ready)) = (closing, event.execute_after_slot)
                    {
                        if closing.action == Action::Cancellation
                            && closing.transaction.slot >= event.transaction.slot
                            && closing.transaction.slot < ready.min(terms.expires_at_slot)
                        {
                            let id = format!("{}:execution_wait", detail.event_id);
                            add_alert(&mut alerts, &detail, "execution_wait", "waiting");
                            if let Some(alert) = alerts.get_mut(&id) {
                                alert.auto_cleared = true;
                                alert.cancellation_transaction = Some(closing.transaction.clone());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        if in_window && matches!(event.action, Action::Funding | Action::VaultOutflow { .. }) {
            if let (Some(source), Some(destination)) =
                (&detail.source_account, &detail.recipient_account)
            {
                let state = match detail.status {
                    Status::Pending => 0,
                    Status::NeedsReview => 1,
                    _ => 2,
                };
                let edge = edges
                    .entry((source.clone(), destination.clone(), state))
                    .or_default();
                edge.0 += amount;
                edge.1.push(detail.event_id.clone());
            }
        }
        details.push(detail);
    }
    for attempt in input.attempts {
        if let Some(reason) = &attempt.reason_code {
            add_alert(&mut alerts, attempt, reason, "rejection");
        }
        details.push(attempt.clone());
    }
    if matches!(
        input.coverage.status,
        CoverageStatus::Delayed | CoverageStatus::Recovering
    ) {
        let mut alert = alerts
            .values()
            .filter(|alert| alert.kind == "coverage" && !alert.auto_cleared)
            .max_by_key(|alert| alert.occurred_at)
            .cloned()
            .unwrap_or_else(|| Alert {
                alert_id: format!("coverage:{}", input.revision),
                event_id: None,
                reason_code: "collection_delayed".into(),
                source: Source::Collector,
                review_status: ReviewStatus::Open,
                review_reason: None,
                reviewed_at: None,
                occurred_at: input.coverage.last_rpc_success_at.unwrap_or(input.now),
                amount: None,
                kind: "coverage".into(),
                auto_cleared: false,
                cancellation_transaction: None,
            });
        alert.reason_code = match input.coverage.status {
            CoverageStatus::Delayed => "collection_delayed",
            _ => "collection_recovering",
        }
        .into();
        alerts.insert(alert.alert_id.clone(), alert);
    } else {
        for alert in alerts.values_mut().filter(|alert| alert.kind == "coverage") {
            alert.auto_cleared = true;
        }
    }
    for alert in alerts.values_mut() {
        if let Some(review) = input.reviews.get(&alert.alert_id) {
            alert.review_status = review.status;
            alert.review_reason = Some(review.reason.clone());
            alert.reviewed_at = Some(review.reviewed_at);
        }
    }
    let open_alert_count = alerts
        .values()
        .filter(|alert| !alert.auto_cleared && alert.review_status != ReviewStatus::Resolved)
        .count();
    let mut alerts: Vec<_> = alerts
        .into_values()
        .filter(|alert| input.window.contains(Some(alert.occurred_at)))
        .collect();
    alerts.sort_by(|left, right| {
        right
            .occurred_at
            .cmp(&left.occurred_at)
            .then_with(|| left.alert_id.cmp(&right.alert_id))
    });
    details.retain(|detail| {
        input.window.contains(
            detail
                .occurred_at
                .or((detail.source == Source::Preflight).then_some(detail.observed_at)),
        )
    });
    let flows = edges
        .into_iter()
        .map(
            |((source, destination, state), (amount, event_ids))| FlowEdge {
                edge_id: format!("{source}:{destination}:{state}"),
                source_account: source,
                destination_account: destination,
                amount: payment_amount(amount),
                status: match state {
                    0 => Status::Pending,
                    1 => Status::NeedsReview,
                    _ => Status::Finalized,
                },
                event_ids,
            },
        )
        .collect();
    let spend_limits = project
        .categories
        .iter()
        .map(|category| {
            let (used, pending) = categorized
                .get(&category.category_id)
                .copied()
                .unwrap_or_default();
            let cap = u128::from(category.cap);
            SpendLimit {
                category_id: category.category_id.clone(),
                cap: payment_amount(cap),
                finalized_used: known.then(|| payment_amount(used)),
                remaining: known.then(|| payment_amount(cap.saturating_sub(used))),
                pending: (known || pending > 0).then(|| payment_amount(pending)),
            }
        })
        .collect();
    ProjectSnapshot {
        schema_version: 1,
        project_id: project.project_id.clone(),
        cluster: project.cluster.clone(),
        mode: input.mode,
        revision: input.revision,
        as_of_slot: input.coverage.last_verified_slot.clone(),
        coverage: input.coverage,
        summary: Summary {
            finalized_inflows: known.then(|| payment_amount(window_inflows)),
            finalized_spend: known.then(|| payment_amount(finalized_spend)),
            vault_balance: known
                .then(|| {
                    (u128::from(project.initial_vault_balance) + finalized_inflows)
                        .checked_sub(finalized_outflows)
                        .map(payment_amount)
                })
                .flatten(),
            pending_outflow: (known || pending_outflow > 0)
                .then(|| payment_amount(pending_outflow)),
            unreconciled_outflow: known.then(|| payment_amount(unreconciled_outflow)),
            unreconciled_outflow_count: unreconciled_count,
            open_alert_count,
        },
        spend_limits,
        flows,
        alerts,
        events: details,
        scenario_id: input.scenario_id,
        replay_step: input.replay_step,
        replay_steps: input.replay_steps,
        programs: vec![Program {
            kind: "rwa_control".into(),
            address: project.program.clone(),
        }],
        vault_account: project.vault_account.clone(),
        provenance: input.provenance,
        vault_verification: None,
        program_upgrade_authority: ProgramUpgradeAuthority::unknown(project.program.clone()),
    }
}

fn add_alert(alerts: &mut BTreeMap<String, Alert>, detail: &EventDetail, reason: &str, kind: &str) {
    let id = format!("{}:{reason}", detail.event_id);
    let occurred_at = alerts
        .get(&id)
        .map_or(detail.occurred_at.unwrap_or(detail.observed_at), |alert| {
            alert.occurred_at
        });
    alerts.insert(
        id.clone(),
        Alert {
            alert_id: id,
            event_id: Some(detail.event_id.clone()),
            reason_code: reason.into(),
            source: detail.source,
            review_status: ReviewStatus::Open,
            review_reason: None,
            reviewed_at: None,
            occurred_at,
            amount: detail.amount.clone(),
            kind: kind.into(),
            auto_cleared: false,
            cancellation_transaction: None,
        },
    );
}

fn verify_approval(
    execution: &LedgerEvent,
    proposal: Option<&(&LedgerEvent, &ApprovalTerms)>,
    approval: Option<&(&LedgerEvent, &String, &Kind)>,
    business: Kind,
) -> bool {
    match (proposal, approval) {
        (Some((proposed, terms)), Some((approved, approver, approved_business))) => {
            terms.business == business
                && **approved_business == business
                && &terms.signer != *approver
                && proposed.transaction.signature != approved.transaction.signature
                && proposed.transaction.slot < approved.transaction.slot
                && approved.transaction.slot <= execution.transaction.slot
                && approved
                    .execute_after_slot
                    .is_none_or(|slot| slot <= execution.transaction.slot)
                && execution.transaction.slot <= terms.expires_at_slot
                && execution.amount == Some(terms.amount)
                && execution.mint.as_ref() == Some(&terms.mint)
                && execution.recipient_account.as_ref() == Some(&terms.recipient)
        }
        _ => false,
    }
}

fn to_detail(event: &LedgerEvent, project: &Project) -> EventDetail {
    let (kind, status) = match &event.action {
        Action::Reject(kind) => (*kind, Status::Rejected),
        Action::Propose(_) => (Kind::Approval, Status::Pending),
        Action::Approve { .. } => (
            Kind::Approval,
            if event.finality == Finality::Finalized {
                Status::Approved
            } else {
                Status::Pending
            },
        ),
        action => {
            let kind = match action {
                Action::Funding => Kind::Funding,
                Action::VaultOutflow { .. } => Kind::Payment,
                Action::Mint => Kind::Issuance,
                Action::AuthorityChange => Kind::AuthorityChange,
                Action::Cancellation => Kind::Cancellation,
                _ => unreachable!(),
            };
            (
                kind,
                if event.finality == Finality::Finalized {
                    Status::Finalized
                } else {
                    Status::Pending
                },
            )
        }
    };
    EventDetail {
        event_id: event.id(&project.cluster),
        kind,
        status,
        source: Source::Onchain,
        finality: Some(event.finality),
        transaction: Some(event.transaction.clone()),
        approval_id: None,
        payment_id: None,
        category_id: None,
        amount: event.value(),
        source_account: event.source_account.clone(),
        recipient_account: event.recipient_account.clone(),
        reason_code: (!matches!(event.action, Action::Approve { .. }))
            .then(|| event.reason_code.clone())
            .flatten(),
        reconciliation: None,
        occurred_at: event.occurred_at,
        observed_at: event.observed_at,
        source_metadata: SourceMetadata {
            provenance: event.provenance,
            observed_at: event.observed_at,
        },
        evidence: Evidence {
            approval_account: event.approval_account.clone(),
            ..Evidence::default()
        },
        raw_transaction: None,
    }
}
