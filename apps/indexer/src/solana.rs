use crate::{
    config::{valid_base58, Project},
    domain::{
        Action, ApprovalTerms, Finality, Kind, LedgerEvent, ProgramUpgradeAuthority, Provenance,
        SquadsGovernance, SquadsMember, SquadsProposal, Transaction, UpgradeAuthorityStatus,
    },
};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use borsh::BorshDeserialize;
use chrono::{DateTime, Utc};
use heck::ToSnakeCase;
use num_traits::FromPrimitive;
use reqwest::{header::RETRY_AFTER, StatusCode};
use rwa_control_client::{errors::RwaControlError, instructions::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use solana_address::Address;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{sleep_until, Instant};

const TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const UPGRADEABLE_LOADER: &str = "BPFLoaderUpgradeab1e11111111111111111111111";
const LEGACY_LOADERS: &[&str] = &[
    "BPFLoader1111111111111111111111111111111111",
    "BPFLoader2111111111111111111111111111111111",
];
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(10);
const DEVNET_REQUEST_INTERVAL: Duration = Duration::from_millis(100);
const DEVNET_METHOD_INTERVAL: Duration = Duration::from_millis(250);
const DEVNET_HISTORY_INTERVAL: Duration = Duration::from_secs(1);
const SQUADS_MULTISIG: [u8; 8] = [224, 116, 121, 186, 68, 161, 79, 236];
const SQUADS_PROPOSAL: [u8; 8] = [26, 94, 189, 187, 116, 136, 53, 33];

#[derive(BorshDeserialize)]
struct SquadsAccount {
    create_key: [u8; 32],
    config_authority: [u8; 32],
    threshold: u16,
    time_lock_seconds: u32,
    transaction_index: u64,
    stale_transaction_index: u64,
    _rent_collector: Option<[u8; 32]>,
    _bump: u8,
    members: Vec<([u8; 32], u8)>,
}

pub struct VaultBalanceObservation {
    pub slot: u64,
    pub observed_at: DateTime<Utc>,
    pub amount: u64,
    pub response_body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedTransaction {
    pub signature: String,
    pub finality: Finality,
    pub observed_at: DateTime<Utc>,
    /// Exact RPC response, including envelope, when received over HTTP.
    pub response_body: String,
}

impl CapturedTransaction {
    pub fn parse(&self) -> Result<Value> {
        let response: Value = serde_json::from_str(&self.response_body)?;
        let result = response
            .get("result")
            .filter(|result| result.is_object())
            .context("missing transaction result")?;
        if result
            .pointer("/transaction/signatures/0")
            .and_then(Value::as_str)
            != Some(self.signature.as_str())
            || !valid_base58(&self.signature, 64)
        {
            bail!("RPC transaction signature mismatch");
        }
        Ok(result.clone())
    }
}

#[derive(Clone)]
pub struct RpcClient {
    url: reqwest::Url,
    client: reqwest::Client,
    pacing: Arc<Mutex<RequestPacing>>,
}

#[derive(Default)]
struct RequestPacing {
    retry_at: Option<Instant>,
    next_request: Option<Instant>,
    next_method: BTreeMap<&'static str, Instant>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Signature {
    pub signature: String,
    pub slot: u64,
}

impl RpcClient {
    pub fn new(url: &str) -> Result<Self> {
        Ok(Self {
            url: url.parse().context("invalid Solana RPC URL")?,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            pacing: Arc::default(),
        })
    }

    async fn wait_for_request(&self, method: &'static str) {
        loop {
            let next = {
                let mut pacing = self.pacing.lock().expect("RPC pacing lock");
                let now = Instant::now();
                let next = pacing
                    .retry_at
                    .max(pacing.next_request)
                    .max(pacing.next_method.get(method).copied())
                    .unwrap_or(now);
                if next <= now {
                    if matches!(
                        self.url.host_str(),
                        Some("api.devnet.solana.com" | "solana-devnet.api.onfinality.io")
                    ) {
                        // The public endpoint publishes a 100-request total and 40-request
                        // per-method limit over 10 seconds. History methods have returned
                        // 429s under lower request rates.
                        let interval =
                            if matches!(method, "getSignaturesForAddress" | "getTransaction") {
                                DEVNET_HISTORY_INTERVAL
                            } else {
                                DEVNET_METHOD_INTERVAL
                            };
                        pacing.next_request = Some(now + DEVNET_REQUEST_INTERVAL);
                        pacing.next_method.insert(method, now + interval);
                    }
                    return;
                }
                next
            };
            sleep_until(next).await;
        }
    }

    async fn call(&self, method: &'static str, params: Value) -> Result<(String, Value)> {
        self.wait_for_request(method).await;
        let response = self
            .client
            .post(self.url.clone())
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": method, "params": params,
            }))
            .send()
            .await
            .map_err(|error| error.without_url())?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            let wait = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(retry_after)
                .unwrap_or(DEFAULT_RETRY_AFTER);
            let now = Instant::now();
            let retry_at = now.checked_add(wait).unwrap_or(now + DEFAULT_RETRY_AFTER);
            let mut pacing = self.pacing.lock().expect("RPC pacing lock");
            pacing.retry_at = pacing.retry_at.max(Some(retry_at));
            bail!(
                "{method} returned HTTP 429 (retry after {}s)",
                wait.as_secs()
            );
        }
        let response = response
            .error_for_status()
            .map_err(|error| error.without_url())?
            .text()
            .await
            .map_err(|error| error.without_url())?;
        let mut body: Value = serde_json::from_str(&response)?;
        if let Some(error) = body.get("error") {
            bail!(
                "{method} returned RPC error {}",
                error.get("code").unwrap_or(&Value::Null)
            );
        }
        let result = body
            .as_object_mut()
            .and_then(|body| body.remove("result"))
            .context("RPC result missing")?;
        Ok((response, result))
    }

    pub async fn signatures(
        &self,
        address: &str,
        finality: Finality,
        before: Option<&str>,
        limit: u32,
        min_context_slot: Option<u64>,
    ) -> Result<Vec<Signature>> {
        let mut options = json!({"commitment": finality.as_str(), "limit": limit});
        if let Some(before) = before {
            options["before"] = json!(before);
        }
        if let Some(slot) = min_context_slot {
            options["minContextSlot"] = json!(slot);
        }
        let (_, result) = self
            .call("getSignaturesForAddress", json!([address, options]))
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    pub async fn slot(&self) -> Result<u64> {
        let (_, result) = self
            .call("getSlot", json!([{"commitment": "finalized"}]))
            .await?;
        result.as_u64().context("invalid finalized slot")
    }

    pub async fn verify_devnet(&self) -> Result<()> {
        let (_, genesis) = self.call("getGenesisHash", json!([])).await?;
        if genesis.as_str() != Some("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG") {
            bail!("fallback RPC did not report the Solana Devnet genesis hash");
        }
        Ok(())
    }

    pub fn retry_at(&self) -> Option<Instant> {
        self.pacing.lock().expect("RPC pacing lock").retry_at
    }

    pub async fn vault_balance(&self, project: &Project) -> Result<VaultBalanceObservation> {
        let (response_body, result) = self
            .call(
                "getAccountInfo",
                json!([
                    project.vault_account, {"encoding": "jsonParsed", "commitment": "finalized"}
                ]),
            )
            .await?;
        let slot = context_slot(&result)?;
        let value = result.get("value").context("missing vault account data")?;
        let info = value
            .pointer("/data/parsed/info")
            .context("missing parsed vault account information")?;
        if value.get("owner").and_then(Value::as_str) != Some(TOKEN_PROGRAM)
            || value.get("executable").and_then(Value::as_bool) != Some(false)
            || value.pointer("/data/parsed/type").and_then(Value::as_str) != Some("account")
            || info.get("mint").and_then(Value::as_str) != Some(&project.payment_mint)
        {
            bail!("finalized vault account does not match the configured token account");
        }
        Ok(VaultBalanceObservation {
            slot,
            observed_at: Utc::now(),
            amount: parse_token_amount(info, project.payment_decimals)?,
            response_body,
        })
    }

    pub async fn program_upgrade_authority(
        &self,
        project: &Project,
        provenance: Provenance,
    ) -> Result<ProgramUpgradeAuthority> {
        let options = json!({"encoding": "base64", "commitment": "finalized",
            "dataSlice": {"offset": 0, "length": 45}});
        let (body, result) = self
            .call("getAccountInfo", json!([project.program, &options]))
            .await?;
        let initial_slot = context_slot(&result)?;
        let value = result
            .get("value")
            .context("missing program account response")?;
        let loader = field(value, "owner");
        let mut observation = ProgramUpgradeAuthority::unknown(project.program.clone());
        observation.loader = loader;
        observation.observed_slot = Some(initial_slot.to_string());
        observation.observed_at = Some(Utc::now());
        observation.provenance = Some(provenance);
        observation.rpc_source = Some("getAccountInfo".into());
        observation.response_body = Some(body);

        if value.get("executable").and_then(Value::as_bool) == Some(true)
            && observation
                .loader
                .as_deref()
                .is_some_and(|loader| LEGACY_LOADERS.contains(&loader))
        {
            observation.status = UpgradeAuthorityStatus::Immutable;
        } else if let Some(program_data) = program_data_address(value) {
            observation.program_data = Some(program_data.clone());
            let mut options = options;
            options["minContextSlot"] = json!(initial_slot);
            let (body, paired) = self
                .call(
                    "getMultipleAccounts",
                    json!([[project.program, program_data], options]),
                )
                .await?;
            let slot = context_slot(&paired)?;
            if slot < initial_slot {
                bail!("program account pair is older than its discovery slot");
            }
            observation.observed_slot = Some(slot.to_string());
            observation.observed_at = Some(Utc::now());
            observation.rpc_source = Some("getMultipleAccounts".into());
            observation.response_body = Some(body);

            if paired
                .pointer("/value/0")
                .and_then(program_data_address)
                .as_ref()
                == Some(&program_data)
            {
                if let Some((deployment_slot, authority)) =
                    paired.pointer("/value/1").and_then(decode_program_data)
                {
                    if deployment_slot > slot {
                        bail!("program deployment slot exceeds finalized account context");
                    }
                    observation.status = if authority.is_some() {
                        UpgradeAuthorityStatus::Upgradable
                    } else {
                        UpgradeAuthorityStatus::Immutable
                    };
                    observation.authority = authority;
                    observation.deployment_slot = Some(deployment_slot.to_string());
                }
            }
        }
        Ok(observation)
    }

    pub async fn transaction(
        &self,
        signature: &str,
        finality: Finality,
    ) -> Result<Option<CapturedTransaction>> {
        let (response_body, result) = self.call("getTransaction", json!([signature, {
            "encoding": "jsonParsed", "commitment": finality.as_str(), "maxSupportedTransactionVersion": 0
        }])).await?;
        if result.is_null() {
            return Ok(None);
        }
        let capture = CapturedTransaction {
            signature: signature.into(),
            finality,
            response_body,
            observed_at: Utc::now(),
        };
        capture.parse()?;
        Ok(Some(capture))
    }

    pub async fn squads_governance(
        &self,
        program: &str,
        multisig: &str,
        vault: &str,
        min_slot: u64,
    ) -> Result<(SquadsGovernance, u64, String)> {
        let program_address: Address = program.parse()?;
        let multisig_address: Address = multisig.parse()?;
        let vault_address = Address::find_program_address(
            &[b"multisig", multisig_address.as_ref(), b"vault", &[0]],
            &program_address,
        )
        .0;
        if vault_address.to_string() != vault {
            bail!("Squads vault PDA does not match loader authority");
        }
        let (raw, result) = self
            .call(
                "getAccountInfo",
                json!([multisig, {
                    "encoding":"base64", "commitment":"finalized", "minContextSlot":min_slot
                }]),
            )
            .await?;
        let slot = context_slot(&result)?;
        if slot < min_slot {
            bail!("Squads response is older than the program observation");
        }
        let account_bytes = squads_data(&result["value"], program)?;
        let mut body = account_bytes
            .strip_prefix(&SQUADS_MULTISIG)
            .context("unexpected Squads multisig discriminator")?;
        let account = SquadsAccount::deserialize(&mut body)?;
        let canonical = Address::find_program_address(
            &[b"multisig", b"multisig", &account.create_key],
            &program_address,
        )
        .0;
        if canonical != multisig_address
            || account.threshold == 0
            || usize::from(account.threshold) > account.members.len()
        {
            bail!("invalid Squads account policy");
        }
        let mut members: Vec<_> = account
            .members
            .into_iter()
            .map(|(key, permissions_mask)| SquadsMember {
                address: bs58::encode(key).into_string(),
                permissions_mask,
            })
            .collect();
        members.sort_by(|a, b| a.address.cmp(&b.address));
        let first = account.stale_transaction_index.saturating_add(1);
        let last = account.transaction_index;
        let from = first.max(last.saturating_sub(31));
        let mut state = SquadsGovernance {
            multisig: multisig.into(),
            threshold: account.threshold,
            time_lock_seconds: account.time_lock_seconds,
            config_authority: (account.config_authority != [0; 32])
                .then(|| bs58::encode(account.config_authority).into_string()),
            members,
            proposals: Vec::new(),
            proposals_complete: from == first,
        };
        let mut evidence = json!({"account": serde_json::from_str::<Value>(&raw)?});
        if from <= last {
            let proposals: Vec<_> = (from..=last)
                .map(|index| {
                    let address = Address::find_program_address(
                        &[
                            b"multisig",
                            multisig_address.as_ref(),
                            b"transaction",
                            &index.to_le_bytes(),
                            b"proposal",
                        ],
                        &program_address,
                    )
                    .0;
                    (index, address)
                })
                .collect();
            let addresses: Vec<_> = proposals
                .iter()
                .map(|(_, address)| address.to_string())
                .collect();
            let (raw, result) = self
                .call(
                    "getMultipleAccounts",
                    json!([addresses, {
                        "encoding":"base64", "commitment":"finalized", "minContextSlot":slot
                    }]),
                )
                .await?;
            let accounts = result["value"]
                .as_array()
                .context("missing Squads proposal accounts")?;
            if context_slot(&result)? < slot || accounts.len() != proposals.len() {
                bail!("incomplete Squads proposal response");
            }
            for ((index, address), account) in proposals.into_iter().zip(accounts) {
                if account.is_null() {
                    continue;
                }
                let bytes = squads_data(account, program)?;
                if bytes.get(..8) != Some(SQUADS_PROPOSAL.as_slice())
                    || bytes.get(8..40) != Some(multisig_address.as_ref())
                    || bytes.get(40..48) != Some(index.to_le_bytes().as_slice())
                {
                    bail!("Squads proposal account does not match its PDA");
                }
                if let Some(status) = match bytes.get(48) {
                    Some(0) => Some("draft"),
                    Some(1) => Some("active"),
                    Some(3) => Some("approved"),
                    Some(4) => Some("executing"),
                    Some(2 | 5 | 6) => None,
                    _ => bail!("unknown Squads proposal status"),
                } {
                    state.proposals.push(SquadsProposal {
                        address: address.to_string(),
                        index: index.to_string(),
                        status: status.into(),
                    });
                }
            }
            evidence["proposals"] = serde_json::from_str::<Value>(&raw)?;
        }
        Ok((state, slot, evidence.to_string()))
    }
}

fn retry_after(value: &str) -> Option<Duration> {
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        date.signed_duration_since(Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}

fn context_slot(result: &Value) -> Result<u64> {
    result
        .pointer("/context/slot")
        .and_then(Value::as_u64)
        .context("missing RPC finalized context slot")
}

fn squads_data(account: &Value, program: &str) -> Result<Vec<u8>> {
    if account["owner"].as_str() != Some(program)
        || account["executable"].as_bool() != Some(false)
        || account.pointer("/data/1").and_then(Value::as_str) != Some("base64")
    {
        bail!("unexpected Squads account owner or encoding");
    }
    Ok(STANDARD.decode(
        account
            .pointer("/data/0")
            .and_then(Value::as_str)
            .context("missing Squads account data")?,
    )?)
}

fn loader_data(account: &Value, executable: bool) -> Option<Vec<u8>> {
    if account.get("owner")?.as_str()? != UPGRADEABLE_LOADER
        || account.get("executable")?.as_bool()? != executable
        || account.pointer("/data/1")?.as_str()? != "base64"
    {
        return None;
    }
    STANDARD.decode(account.pointer("/data/0")?.as_str()?).ok()
}

fn program_data_address(account: &Value) -> Option<String> {
    let data = loader_data(account, true)?;
    // Loader v3 stores a little-endian enum discriminant followed by the ProgramData pubkey.
    if data.get(..4)? != 2u32.to_le_bytes() || data.len() != 36 {
        return None;
    }
    Some(bs58::encode(&data[4..36]).into_string())
}

fn decode_program_data(account: &Value) -> Option<(u64, Option<String>)> {
    let data = loader_data(account, false)?;
    if data.get(..4)? != 3u32.to_le_bytes() {
        return None;
    }
    let deployment_slot = u64::from_le_bytes(data.get(4..12)?.try_into().ok()?);
    let authority = match data.get(12)? {
        0 => None,
        1 => Some(bs58::encode(data.get(13..45)?).into_string()),
        _ => return None,
    };
    Some((deployment_slot, authority))
}

fn command(data: &[u8]) -> Option<&'static str> {
    Some(match data.get(..8)?.try_into().ok()? {
        INITIALIZE_PROJECT_DISCRIMINATOR => "initialize_project",
        PROPOSE_ISSUANCE_DISCRIMINATOR => "propose_issuance",
        APPROVE_ISSUANCE_DISCRIMINATOR => "approve_issuance",
        ISSUE_DISCRIMINATOR => "issue",
        PROPOSE_PAYMENT_DISCRIMINATOR => "propose_payment",
        APPROVE_PAYMENT_DISCRIMINATOR => "approve_payment",
        PAY_DISCRIMINATOR => "pay",
        CANCEL_PAYMENT_DISCRIMINATOR => "cancel_payment",
        PROPOSE_ROLE_UPDATE_DISCRIMINATOR => "propose_role_update",
        APPROVE_ROLE_UPDATE_DISCRIMINATOR => "approve_role_update",
        UPDATE_ROLE_DISCRIMINATOR => "update_role",
        _ => return None,
    })
}

fn account(instruction: &Value, index: usize) -> Option<&str> {
    instruction.get("accounts")?.get(index)?.as_str()
}

fn field(value: &Value, name: &str) -> Option<String> {
    value.get(name)?.as_str().map(str::to_owned)
}

fn token_account_mint(transaction: &Value, target: &str) -> Option<String> {
    let index = transaction
        .pointer("/transaction/message/accountKeys")?
        .as_array()?
        .iter()
        .position(|key| key.get("pubkey").and_then(Value::as_str) == Some(target))?;
    ["postTokenBalances", "preTokenBalances"]
        .iter()
        .find_map(|group| {
            transaction
                .get("meta")?
                .get(*group)?
                .as_array()?
                .iter()
                .find(|balance| {
                    balance.get("accountIndex").and_then(Value::as_u64) == Some(index as u64)
                })
                .and_then(|balance| field(balance, "mint"))
        })
}

fn require_signer(transaction: &Value, address: &str) -> Result<()> {
    if !transaction
        .pointer("/transaction/message/accountKeys")
        .and_then(Value::as_array)
        .is_some_and(|keys| {
            keys.iter().any(|key| {
                key.get("pubkey").and_then(Value::as_str) == Some(address)
                    && key.get("signer").and_then(Value::as_bool) == Some(true)
            })
        })
    {
        bail!("successful control instruction lacks its expected signer");
    }
    Ok(())
}

pub fn decode(
    project: &Project,
    capture: &CapturedTransaction,
    provenance: Provenance,
) -> Result<Vec<LedgerEvent>> {
    let transaction = capture.parse()?;
    let slot = transaction
        .get("slot")
        .and_then(Value::as_u64)
        .context("invalid transaction slot")?;
    let occurred_at = transaction
        .get("blockTime")
        .and_then(Value::as_i64)
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0));
    let instructions = transaction
        .pointer("/transaction/message/instructions")
        .and_then(Value::as_array)
        .context("missing top-level instructions")?;
    let meta = transaction
        .get("meta")
        .filter(|meta| meta.is_object())
        .context("missing transaction metadata")?;
    let error = meta.get("err").context("missing transaction outcome")?;
    let mut events = Vec::new();

    for (index, instruction) in instructions.iter().enumerate() {
        let outer_index = u32::try_from(index)?;
        let template = LedgerEvent {
            transaction: Transaction {
                signature: capture.signature.clone(),
                slot,
                instruction_index: outer_index,
                inner_instruction_index: None,
            },
            action: Action::AuthorityChange,
            finality: capture.finality,
            amount: None,
            decimals: 0,
            mint: None,
            source_account: None,
            recipient_account: None,
            approval_account: None,
            reason_code: None,
            execute_after_slot: None,
            occurred_at,
            observed_at: capture.observed_at,
            provenance,
        };
        let control = if instruction.get("programId").and_then(Value::as_str)
            == Some(&project.program)
            && account(instruction, 0) == Some(&project.project_account)
        {
            let encoded = bs58::decode(
                instruction
                    .get("data")
                    .and_then(Value::as_str)
                    .context("missing Anchor instruction data")?,
            )
            .into_vec()?;
            command(&encoded).map(|name| (name, encoded))
        } else {
            None
        };

        if !error.is_null() {
            if let Some(event) = reject(project, instruction, control.as_ref(), error, template)? {
                events.push(event);
            }
            continue;
        }

        if let Some(event) = control
            .as_ref()
            .map(|(name, bytes)| {
                decode_control(
                    project,
                    &transaction,
                    instruction,
                    name,
                    bytes,
                    template.clone(),
                )
            })
            .transpose()?
            .flatten()
        {
            events.push(event);
        }
        if let Some(event) =
            decode_token(project, &transaction, instruction, None, template.clone())?
        {
            events.push(event);
        } else if let Some(event) = upgrade(project, instruction, template.clone()) {
            events.push(event);
        }
        let prior_events = events.len();
        if let Some(groups) = meta.get("innerInstructions").and_then(Value::as_array) {
            for group in groups
                .iter()
                .filter(|group| group.get("index").and_then(Value::as_u64) == Some(index as u64))
            {
                let inner = group
                    .get("instructions")
                    .and_then(Value::as_array)
                    .context("malformed inner instructions")?;
                for (inner_index, token) in inner.iter().enumerate() {
                    let mut entry = template.clone();
                    entry.transaction.inner_instruction_index = Some(u32::try_from(inner_index)?);
                    let parent = control
                        .as_ref()
                        .filter(|_| {
                            token
                                .get("stackHeight")
                                .and_then(Value::as_u64)
                                .is_none_or(|height| height == 2)
                        })
                        .map(|(name, bytes)| (*name, bytes.as_slice(), instruction));
                    if let Some(event) =
                        decode_token(project, &transaction, token, parent, entry.clone())?
                    {
                        events.push(event);
                    } else if let Some(event) = upgrade(project, token, entry) {
                        events.push(event);
                    }
                }
            }
        }
        if let Some((name, _)) = control {
            let verified_cpi = match name {
                "issue" => events[prior_events..]
                    .iter()
                    .any(|event| matches!(event.action, Action::Mint)),
                "pay" => events[prior_events..]
                    .iter()
                    .any(|event| matches!(event.action, Action::VaultOutflow { controlled: true })),
                _ => true,
            };
            if !verified_cpi {
                bail!("successful {name} lacks its expected SPL token CPI");
            }
        }
    }
    Ok(events)
}

fn decode_control(
    project: &Project,
    transaction: &Value,
    instruction: &Value,
    name: &str,
    bytes: &[u8],
    mut event: LedgerEvent,
) -> Result<Option<LedgerEvent>> {
    let args = bytes.get(8..).context("missing instruction arguments")?;
    event.approval_account = account(instruction, 1).map(str::to_owned);
    let signer = || -> Result<String> {
        let address = account(instruction, 2).context("missing control signer")?;
        require_signer(transaction, address)?;
        Ok(address.to_owned())
    };
    event.action = match name {
        "propose_issuance" | "propose_payment" => {
            let business = if name == "propose_payment" {
                Kind::Payment
            } else {
                Kind::Issuance
            };
            let (id, document_hash, amount, expires_at_slot, category_id) =
                if business == Kind::Payment {
                    let terms = ProposePaymentInstructionArgs::try_from_slice(args)?;
                    let category = project
                        .categories
                        .get(usize::from(terms.category))
                        .context("unsupported payment category")?;
                    (
                        terms.id,
                        terms.document_hash,
                        terms.amount,
                        terms.expires_at_slot,
                        Some(category.category_id.clone()),
                    )
                } else {
                    let terms = ProposeIssuanceInstructionArgs::try_from_slice(args)?;
                    (
                        terms.id,
                        terms.document_hash,
                        terms.amount,
                        terms.expires_at_slot,
                        None,
                    )
                };
            let mint = account(instruction, 3)
                .context("missing proposal mint")?
                .to_owned();
            let recipient = account(instruction, 4)
                .context("missing proposal recipient")?
                .to_owned();
            event.decimals = if business == Kind::Payment {
                project.payment_decimals
            } else {
                project.rwa_decimals
            };
            event.amount = Some(amount);
            event.mint = Some(mint.clone());
            event.recipient_account = Some(recipient.clone());
            Action::Propose(ApprovalTerms {
                id: hex::encode(id),
                document_hash: hex::encode(document_hash),
                amount,
                expires_at_slot,
                category_id,
                recipient,
                mint,
                signer: signer()?,
                business,
            })
        }
        "approve_issuance" => {
            event.decimals = project.rwa_decimals;
            Action::Approve {
                signer: signer()?,
                business: Kind::Issuance,
            }
        }
        "approve_payment" => {
            event.decimals = project.payment_decimals;
            event.execute_after_slot = event
                .transaction
                .slot
                .checked_add(project.payment_delay_slots);
            Action::Approve {
                signer: signer()?,
                business: Kind::Payment,
            }
        }
        "cancel_payment" => {
            let args = CancelPaymentInstructionArgs::try_from_slice(args)?;
            event.reason_code = Some(format!("cancellation_{}", args.reason_code));
            Action::Cancellation
        }
        "propose_role_update" | "approve_role_update" | "update_role" => {
            event.reason_code = Some(name.into());
            event.source_account = account(instruction, 2).map(str::to_owned);
            if name == "propose_role_update" {
                event.recipient_account = Some(
                    ProposeRoleUpdateInstructionArgs::try_from_slice(args)?
                        .replacement
                        .to_string(),
                );
            }
            Action::AuthorityChange
        }
        _ => return Ok(None),
    };
    Ok(Some(event))
}

fn reject(
    project: &Project,
    instruction: &Value,
    control: Option<&(&str, Vec<u8>)>,
    error: &Value,
    mut event: LedgerEvent,
) -> Result<Option<LedgerEvent>> {
    let Some(location) = error.get("InstructionError").and_then(Value::as_array) else {
        return Ok(None);
    };
    if location.first().and_then(Value::as_u64)
        != Some(u64::from(event.transaction.instruction_index))
    {
        return Ok(None);
    }
    if let Some((name, data)) = control {
        let kind = match *name {
            "issue" | "propose_issuance" | "approve_issuance" => Kind::Issuance,
            "pay" | "propose_payment" | "approve_payment" | "cancel_payment" => Kind::Payment,
            "propose_role_update" | "approve_role_update" | "update_role" => Kind::AuthorityChange,
            _ => return Ok(None),
        };
        let Some(code) = location
            .get(1)
            .and_then(|detail| detail.get("Custom"))
            .and_then(Value::as_u64)
        else {
            return Ok(None);
        };
        let Some(reason) = RwaControlError::from_u64(code) else {
            return Ok(None);
        };
        event.action = Action::Reject(kind);
        event.reason_code = Some(format!("{reason:?}").to_snake_case());
        event.approval_account = account(instruction, 1).map(str::to_owned);
        if *name == "issue" || *name == "pay" {
            event.amount = Some(if *name == "pay" {
                PayInstructionArgs::try_from_slice(&data[8..])?.amount
            } else {
                IssueInstructionArgs::try_from_slice(&data[8..])?.amount
            });
            event.mint = account(instruction, 3).map(str::to_owned);
            event.recipient_account =
                account(instruction, if *name == "pay" { 5 } else { 4 }).map(str::to_owned);
            event.decimals = if kind == Kind::Payment {
                project.payment_decimals
            } else {
                project.rwa_decimals
            };
        }
        return Ok(Some(event));
    }
    if instruction.pointer("/parsed/type").and_then(Value::as_str) == Some("setAuthority") {
        return decode_token(project, &Value::Null, instruction, None, event);
    }
    Ok(upgrade(project, instruction, event))
}

fn upgrade(project: &Project, instruction: &Value, mut event: LedgerEvent) -> Option<LedgerEvent> {
    if instruction.get("programId").and_then(Value::as_str) != Some(UPGRADEABLE_LOADER) {
        return None;
    }
    let parsed = instruction.get("parsed");
    let affected = account(instruction, 1) == Some(&project.program)
        || parsed
            .and_then(|value| value.pointer("/info/programAccount"))
            .and_then(Value::as_str)
            == Some(&project.program);
    let operation = parsed
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str);
    let raw_upgrade = instruction
        .get("data")
        .and_then(Value::as_str)
        .and_then(|encoded| bs58::decode(encoded).into_vec().ok())
        .is_some_and(|bytes| bytes == 3u32.to_le_bytes());
    if affected && (operation == Some("upgrade") || raw_upgrade) {
        event.reason_code = Some("program_upgrade_attempt".into());
        return Some(event);
    }
    None
}

fn decode_token(
    project: &Project,
    transaction: &Value,
    instruction: &Value,
    parent: Option<(&str, &[u8], &Value)>,
    mut event: LedgerEvent,
) -> Result<Option<LedgerEvent>> {
    if instruction.get("programId").and_then(Value::as_str) != Some(TOKEN_PROGRAM) {
        return Ok(None);
    }
    let Some(parsed) = instruction.get("parsed") else {
        return Ok(None);
    };
    let info = parsed
        .get("info")
        .context("missing token instruction info")?;
    let operation = parsed
        .get("type")
        .and_then(Value::as_str)
        .context("missing token instruction type")?;
    if operation == "setAuthority" {
        let target = field(info, "account").or_else(|| field(info, "mint"));
        if let Some(target) = target.filter(|target| {
            [
                project.vault_account.as_str(),
                &project.rwa_mint,
                &project.payment_mint,
            ]
            .contains(&target.as_str())
        }) {
            event.reason_code = Some("set_authority_attempt".into());
            event.source_account = Some(target);
            event.recipient_account = field(info, "newAuthority");
            return Ok(Some(event));
        }
        return Ok(None);
    }
    if matches!(operation, "mintTo" | "mintToChecked")
        && info.get("mint").and_then(Value::as_str) == Some(&project.payment_mint)
        && info.get("account").and_then(Value::as_str) == Some(&project.vault_account)
    {
        event.action = Action::Funding;
        event.source_account = Some(project.payment_mint.clone());
        event.recipient_account = Some(project.vault_account.clone());
        event.mint = Some(project.payment_mint.clone());
        event.amount = Some(parse_token_amount(info, project.payment_decimals)?);
        event.decimals = project.payment_decimals;
        return Ok(Some(event));
    }
    if operation == "mintToChecked"
        && info.get("mint").and_then(Value::as_str) == Some(&project.rwa_mint)
    {
        let Some(("issue", bytes, instruction)) = parent else {
            return Ok(None);
        };
        let amount = parse_token_amount(info, project.rwa_decimals)?;
        if account(instruction, 3) != Some(&project.rwa_mint)
            || account(instruction, 4) != info.get("account").and_then(Value::as_str)
            || account(instruction, 5) != info.get("mintAuthority").and_then(Value::as_str)
            || account(instruction, 6) != Some(TOKEN_PROGRAM)
            || amount != IssueInstructionArgs::try_from_slice(&bytes[8..])?.amount
        {
            bail!("RWA mint CPI does not match its execution instruction");
        }
        event.approval_account = account(instruction, 1).map(str::to_owned);
        event.source_account = account(instruction, 1).map(str::to_owned);
        event.recipient_account = field(info, "account");
        event.mint = Some(project.rwa_mint.clone());
        event.amount = Some(amount);
        event.decimals = project.rwa_decimals;
        event.action = Action::Mint;
        return Ok(Some(event));
    }
    if !matches!(
        operation,
        "transfer" | "transferChecked" | "burn" | "burnChecked"
    ) {
        return Ok(None);
    }
    let source = field(info, "source").or_else(|| field(info, "account"));
    let destination = field(info, "destination");
    let is_outflow = source.as_ref() == Some(&project.vault_account);
    let is_inflow = destination.as_ref() == Some(&project.vault_account);
    if (!is_outflow && !is_inflow) || source == destination {
        return Ok(None);
    }
    let mint = field(info, "mint")
        .or_else(|| token_account_mint(transaction, &project.vault_account))
        .context("vault transfer lacks verifiable mint")?;
    if mint != project.payment_mint {
        bail!("unexpected mint in vault token movement");
    }
    let amount = parse_token_amount(info, project.payment_decimals)?;
    let controlled = if let Some(("pay", bytes, instruction)) = parent {
        let matches = operation == "transferChecked"
            && account(instruction, 3) == Some(&project.payment_mint)
            && account(instruction, 4) == source.as_deref()
            && account(instruction, 5) == destination.as_deref()
            && account(instruction, 6) == info.get("authority").and_then(Value::as_str)
            && account(instruction, 7) == Some(TOKEN_PROGRAM)
            && amount == PayInstructionArgs::try_from_slice(&bytes[8..])?.amount;
        if matches {
            event.approval_account = account(instruction, 1).map(str::to_owned);
        }
        matches
    } else {
        false
    };
    event.source_account = source;
    event.recipient_account = destination;
    event.amount = Some(amount);
    event.mint = Some(mint);
    event.decimals = project.payment_decimals;
    event.action = if is_outflow {
        Action::VaultOutflow { controlled }
    } else {
        Action::Funding
    };
    Ok(Some(event))
}

fn parse_token_amount(info: &Value, decimals: u8) -> Result<u64> {
    let amount = if let Some(checked) = info.get("tokenAmount") {
        if checked.get("decimals").and_then(Value::as_u64) != Some(u64::from(decimals)) {
            bail!("token decimals mismatch");
        }
        checked.get("amount").and_then(Value::as_str)
    } else {
        info.get("amount").and_then(Value::as_str)
    }
    .context("missing token amount")?;
    if amount.is_empty() || !amount.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(anyhow!("invalid token amount"));
    }
    Ok(amount.parse::<u64>()?)
}

#[cfg(test)]
mod account_evidence_tests {
    use std::sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    };

    use axum::{extract::State, routing::post, Json, Router};

    use super::*;
    use crate::replay::{Fixture, DEMO_FIXTURE};

    #[derive(Clone)]
    struct Mock {
        project: Project,
        authority: Arc<AtomicU8>,
    }

    fn loader_account(data: Vec<u8>, executable: bool) -> Value {
        json!({"owner": UPGRADEABLE_LOADER, "executable": executable,
            "data": [STANDARD.encode(data), "base64"]})
    }

    async fn rpc(State(mock): State<Mock>, Json(request): Json<Value>) -> Json<Value> {
        let options = &request["params"][1];
        assert_eq!(options["commitment"], "finalized");
        let program_data_key = bs58::encode([8; 32]).into_string();
        let program = || loader_account([2u32.to_le_bytes().as_slice(), &[8; 32]].concat(), true);
        let (slot, value) = match request["method"].as_str().unwrap() {
            "getAccountInfo" if request["params"][0] == mock.project.vault_account => {
                assert_eq!(options["encoding"], "jsonParsed");
                (
                    100,
                    json!({"owner": TOKEN_PROGRAM, "executable": false, "data":{"parsed":{
                        "type":"account","info":{"mint":mock.project.payment_mint,
                        "tokenAmount":{"amount":u64::MAX.to_string(),"decimals":mock.project.payment_decimals}}
                    }}}),
                )
            }
            "getAccountInfo" => {
                assert_eq!(request["params"][0], mock.project.program);
                assert_eq!(options["dataSlice"]["length"], 45);
                (100, program())
            }
            "getMultipleAccounts" => {
                assert_eq!(
                    request["params"][0],
                    json!([mock.project.program, program_data_key])
                );
                assert_eq!(options["minContextSlot"], 100);
                let option = mock.authority.load(Ordering::Relaxed);
                let bytes = [
                    3u32.to_le_bytes().as_slice(),
                    99u64.to_le_bytes().as_slice(),
                    &[option],
                    &[9; 32],
                ]
                .concat();
                (101, json!([program(), loader_account(bytes, false)]))
            }
            other => panic!("unexpected RPC method: {other}"),
        };
        Json(json!({"jsonrpc":"2.0","id":1,"result":{"context":{"slot":slot},"value":value}}))
    }

    #[tokio::test]
    async fn finalized_vault_and_loader_accounts_preserve_raw_provenance() -> Result<()> {
        let fixture: Fixture = serde_json::from_str(DEMO_FIXTURE)?;
        let authority = Arc::new(AtomicU8::new(1));
        let project = fixture.project;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = format!("http://{}", listener.local_addr()?);
        let mock = Router::new().route("/", post(rpc)).with_state(Mock {
            project: project.clone(),
            authority: authority.clone(),
        });
        let _server = tokio::spawn(async move { axum::serve(listener, mock).await });

        let rpc = RpcClient::new(&endpoint)?;
        let vault = rpc.vault_balance(&project).await?;
        assert_eq!(vault.slot, 100);
        assert_eq!(vault.amount, u64::MAX);
        let observed = rpc
            .program_upgrade_authority(&project, Provenance::LocalnetRpc)
            .await?;
        assert_eq!(observed.status, UpgradeAuthorityStatus::Upgradable);
        assert_eq!(
            observed.authority,
            Some(bs58::encode([9; 32]).into_string())
        );
        assert_eq!(observed.observed_slot.as_deref(), Some("101"));
        assert_eq!(observed.deployment_slot.as_deref(), Some("99"));
        assert_eq!(observed.rpc_source.as_deref(), Some("getMultipleAccounts"));
        assert!(observed
            .response_body
            .as_deref()
            .unwrap()
            .contains("base64"));

        authority.store(0, Ordering::Relaxed);
        let immutable = rpc
            .program_upgrade_authority(&project, Provenance::LocalnetRpc)
            .await?;
        assert_eq!(immutable.status, UpgradeAuthorityStatus::Immutable);
        assert!(immutable.authority.is_none());
        authority.store(2, Ordering::Relaxed);
        let unsupported = rpc
            .program_upgrade_authority(&project, Provenance::LocalnetRpc)
            .await?;
        assert_eq!(unsupported.status, UpgradeAuthorityStatus::Unknown);
        assert!(unsupported.response_body.is_some());
        Ok(())
    }
}
