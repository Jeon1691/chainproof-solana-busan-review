use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub project_id: String,
    pub cluster: String,
    pub public_demo: bool,
    pub program: String,
    pub project_account: String,
    pub vault_account: String,
    pub payment_mint: String,
    pub payment_decimals: u8,
    pub rwa_mint: String,
    pub rwa_decimals: u8,
    pub sources: Vec<Source>,
    pub categories: Vec<Category>,
    pub spend_cap: u64,
    #[serde(default)]
    pub payment_delay_slots: u64,
    pub initial_vault_balance: u64,
    #[serde(default)]
    pub audit_accounts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub address: String,
    /// First included finalized transaction, captured at project initialization.
    pub seed_signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub category_id: String,
    pub cap: u64,
    pub recipients: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Invoice {
    pub project_id: String,
    pub payment_id: String,
    pub category_id: String,
    pub recipient_account: String,
    pub mint: String,
    #[schema(value_type = String)]
    #[serde(with = "crate::domain::integer")]
    pub amount_raw: u64,
    pub document_hash: String,
    pub version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveConfig {
    pub project: Project,
    #[serde(default)]
    pub invoices: Vec<Invoice>,
}

impl LiveConfig {
    pub fn read(path: &Path) -> Result<Self> {
        let config: Self = serde_json::from_slice(&std::fs::read(path)?)
            .with_context(|| format!("invalid project configuration at {}", path.display()))?;
        config.project.validate()?;
        validate_invoices(&config.project, &config.invoices)?;
        Ok(config)
    }
}

pub fn validate_invoices(project: &Project, invoices: &[Invoice]) -> Result<()> {
    let mut keys = BTreeSet::new();
    for invoice in invoices {
        if invoice.project_id != project.project_id
            || invoice.version == 0
            || invoice.mint != project.payment_mint
            || invoice.amount_raw == 0
            || !valid_base58(&invoice.recipient_account, 32)
            || !matches!(hex::decode(&invoice.document_hash), Ok(bytes) if bytes.len() == 32)
            || !project
                .categories
                .iter()
                .any(|category| category.category_id == invoice.category_id)
            || !keys.insert((&invoice.payment_id, invoice.version))
        {
            bail!(
                "invoice {} has invalid or duplicate metadata",
                invoice.payment_id
            );
        }
    }
    Ok(())
}

pub fn valid_base58(value: &str, length: usize) -> bool {
    bs58::decode(value)
        .into_vec()
        .is_ok_and(|bytes| bytes.len() == length)
}

impl Project {
    pub fn validate(&self) -> Result<()> {
        if self.project_id.is_empty()
            || self.cluster.is_empty()
            || self.payment_mint == self.rwa_mint
        {
            bail!("project ID, cluster and distinct payment/RWA mints are required");
        }
        for account in [
            &self.program,
            &self.project_account,
            &self.vault_account,
            &self.payment_mint,
            &self.rwa_mint,
        ]
        .into_iter()
        .chain(self.audit_accounts.iter())
        {
            if !valid_base58(account, 32) {
                bail!("invalid project account: {account}");
            }
        }
        let mut sources = BTreeMap::new();
        for source in &self.sources {
            if !valid_base58(&source.address, 32)
                || !valid_base58(&source.seed_signature, 64)
                || sources
                    .insert(&source.address, &source.seed_signature)
                    .is_some()
            {
                bail!("invalid or duplicate source: {}", source.address);
            }
        }
        if !self.sources.is_empty()
            && (!sources.contains_key(&self.program) || !sources.contains_key(&self.vault_account))
        {
            bail!("live sources must cover the program and the vault");
        }
        if self
            .audit_accounts
            .iter()
            .any(|address| !self.sources.is_empty() && !sources.contains_key(address))
        {
            bail!("live sources must cover all configured audit accounts");
        }
        if self
            .categories
            .iter()
            .map(|category| category.category_id.as_str())
            .ne(["installation", "metering"])
        {
            bail!("category order must match the program: installation, metering");
        }
        let mut categories = BTreeSet::new();
        for category in &self.categories {
            if category.category_id.is_empty()
                || !categories.insert(&category.category_id)
                || category
                    .recipients
                    .iter()
                    .any(|address| !valid_base58(address, 32))
            {
                bail!("invalid or duplicate category: {}", category.category_id);
            }
        }
        Ok(())
    }
}
