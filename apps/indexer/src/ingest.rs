use crate::{
    config::{Project, Source},
    domain::{Action, Finality, LedgerEvent, ProgramUpgradeAuthority, Provenance, Transaction},
    solana::{decode, RpcClient, Signature},
    store::{Captures, Checkpoint, CheckpointUpdate, Store},
};
use anyhow::{bail, Context, Result};
use chrono::Utc;
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeSet, time::Duration};
use tokio::time::Instant;

const PAGE_SIZE: u32 = 100;
const FAILOVER_MINIMUM: Duration = Duration::from_secs(45);
const DEVNET_GOVERNANCE: &str = include_str!("../../../demo/fixtures/devnet-governance.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GovernanceTransfer {
    program_id: String,
    program_data: String,
    previous_authority: String,
    squads_program: String,
    multisig: String,
    vault: String,
    transfer_signature: String,
    transfer_slot: u64,
}

pub struct Collector {
    pub project: Project,
    pub store: Store,
    pub rpc: RpcClient,
    pub fallback: Option<RpcClient>,
}

impl Collector {
    pub async fn run(self) {
        let mut last_authority_poll: Option<Instant> = None;
        let mut last_vault_poll: Option<Instant> = None;
        let mut authority: Option<ProgramUpgradeAuthority> = None;
        let mut fallback_until: Option<Instant> = None;
        let mut fallback_verified = false;
        let mut on_fallback = false;
        let governance = (self.project.project_id == "busan-demo"
            && self.project.cluster == "devnet")
            .then(|| {
                serde_json::from_str::<GovernanceTransfer>(DEVNET_GOVERNANCE)
                    .expect("checked-in Devnet governance receipt")
            });
        let mut governance_recorded = false;
        loop {
            let mut used_fallback = false;
            let mut rpc = &self.rpc;
            if let Some(fallback) = self.fallback.as_ref().filter(|fallback| {
                fallback_until
                    .max(self.rpc.retry_at())
                    .is_some_and(|until| until > Instant::now())
                    && fallback
                        .retry_at()
                        .is_none_or(|until| until <= Instant::now())
            }) {
                if !fallback_verified {
                    match fallback.verify_devnet().await {
                        Ok(()) => fallback_verified = true,
                        Err(error) => tracing::warn!(%error, "Devnet fallback validation failed"),
                    }
                }
                if fallback_verified {
                    rpc = fallback;
                    used_fallback = true;
                }
            }
            if used_fallback != on_fallback {
                tracing::info!(project = %self.project.project_id, fallback = used_fallback, "switched Devnet collection RPC");
                on_fallback = used_fallback;
            }
            let retry_before_pass = rpc.retry_at();
            let mut incomplete = false;
            if last_authority_poll.is_none_or(|poll| poll.elapsed() >= Duration::from_secs(15)) {
                last_authority_poll = Some(Instant::now());
                match rpc
                    .program_upgrade_authority(&self.project, self.provenance())
                    .await
                {
                    Ok(mut observation) => {
                        if let Some(transfer) = governance.as_ref().filter(|transfer| {
                            observation.authority.as_deref() == Some(transfer.vault.as_str())
                                && observation.program_data.as_deref()
                                    == Some(transfer.program_data.as_str())
                        }) {
                            let min_slot = observation
                                .observed_slot
                                .as_deref()
                                .and_then(|slot| slot.parse::<u64>().ok())
                                .unwrap_or(transfer.transfer_slot);
                            match rpc
                                .squads_governance(
                                    &transfer.squads_program,
                                    &transfer.multisig,
                                    &transfer.vault,
                                    min_slot,
                                )
                                .await
                            {
                                Ok((squads, slot, response)) => {
                                    observation.observed_slot = Some(slot.to_string());
                                    observation.squads = Some(squads);
                                    observation.response_body = Some(
                                        serde_json::json!({
                                            "loaderResponse": observation.response_body,
                                            "squadsResponse": response
                                        })
                                        .to_string(),
                                    );
                                }
                                Err(error) => {
                                    if let Some(previous) = authority.as_ref().filter(|previous| {
                                        previous.authority == observation.authority
                                            && previous.squads.is_some()
                                    }) {
                                        observation = previous.clone();
                                    }
                                    tracing::debug!(project = %self.project.project_id, %error, "Squads configuration observation unavailable");
                                }
                            }
                        }
                        authority = Some(observation);
                    }
                    Err(error) => {
                        tracing::debug!(project = %self.project.project_id, %error, "program authority evidence unavailable")
                    }
                }
                if let Some(transfer) = governance.as_ref().filter(|_| !governance_recorded) {
                    match self
                        .record_governance_transfer(rpc, transfer, authority.as_ref())
                        .await
                    {
                        Ok(recorded) => governance_recorded = recorded,
                        Err(error) => {
                            tracing::warn!(project = %self.project.project_id, %error, "Devnet authority transfer evidence unavailable")
                        }
                    }
                }
                if let Err(error) = self
                    .store
                    .record_account_evidence(&self.project.project_id, None, authority.clone())
                    .await
                {
                    tracing::warn!(project = %self.project.project_id, %error, "program governance evidence commit incomplete");
                }
            }
            let vault = if last_vault_poll
                .is_none_or(|poll| poll.elapsed() >= Duration::from_secs(8))
            {
                last_vault_poll = Some(Instant::now());
                match rpc.vault_balance(&self.project).await {
                    Ok(observation) => Some(observation),
                    Err(error) => {
                        tracing::debug!(project = %self.project.project_id, %error, "vault account evidence unavailable");
                        incomplete = true;
                        None
                    }
                }
            } else {
                None
            };
            let through = rpc
                .slot()
                .await
                .ok()
                .max(vault.as_ref().map(|balance| balance.slot))
                .max(
                    authority
                        .as_ref()
                        .and_then(|authority| authority.observed_slot.as_deref()?.parse().ok()),
                );

            for source in &self.project.sources {
                if let Err(error) = self.collect(rpc, source, through).await {
                    tracing::warn!(project = %self.project.project_id, source = %source.address, %error, "collector pass incomplete");
                    incomplete = true;
                }
                if self.fallback.is_some() && rpc.retry_at() > retry_before_pass {
                    break;
                }
            }
            if vault.is_some() {
                if let Err(error) = self
                    .store
                    .record_account_evidence(&self.project.project_id, vault, None)
                    .await
                {
                    tracing::warn!(project = %self.project.project_id, %error, "account evidence commit incomplete");
                }
            }
            if used_fallback && incomplete {
                fallback_until = None;
            } else if self.fallback.is_some()
                && !used_fallback
                && (incomplete || rpc.retry_at() > retry_before_pass)
            {
                fallback_until = Some(Instant::now() + FAILOVER_MINIMUM);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn record_governance_transfer(
        &self,
        rpc: &RpcClient,
        transfer: &GovernanceTransfer,
        authority: Option<&ProgramUpgradeAuthority>,
    ) -> Result<bool> {
        if self.project.program != transfer.program_id
            || !authority.is_some_and(|authority| {
                authority.program_data.as_deref() == Some(&transfer.program_data)
            })
        {
            return Ok(false);
        }
        let signature = Signature {
            signature: transfer.transfer_signature.clone(),
            slot: transfer.transfer_slot,
        };
        if self
            .store
            .known_finalized_slots(&self.project.project_id, std::slice::from_ref(&signature))
            .await?
            .get(&signature.signature)
            == Some(&signature.slot)
        {
            return Ok(true);
        }
        let capture = rpc
            .transaction(&signature.signature, Finality::Finalized)
            .await?
            .context("finalized authority transfer not available")?;
        let transaction = capture.parse()?;
        if transaction.get("slot").and_then(Value::as_u64) != Some(signature.slot)
            || !transaction.pointer("/meta/err").is_some_and(Value::is_null)
        {
            bail!("authority transfer RPC response is not the recorded successful transaction");
        }
        let index = transaction
            .pointer("/transaction/message/instructions")
            .and_then(Value::as_array)
            .and_then(|instructions| {
                instructions.iter().position(|instruction| {
                    instruction.get("programId").and_then(Value::as_str)
                        == Some("BPFLoaderUpgradeab1e11111111111111111111111")
                        && instruction.pointer("/parsed/type").and_then(Value::as_str)
                            == Some("setAuthority")
                        && instruction
                            .pointer("/parsed/info/account")
                            .and_then(Value::as_str)
                            == Some(&transfer.program_data)
                        && instruction
                            .pointer("/parsed/info/authority")
                            .and_then(Value::as_str)
                            == Some(&transfer.previous_authority)
                        && instruction
                            .pointer("/parsed/info/newAuthority")
                            .and_then(Value::as_str)
                            == Some(&transfer.vault)
                })
            })
            .context(
                "recorded ProgramData authority change does not match finalized instruction",
            )?;
        let event = LedgerEvent {
            transaction: Transaction {
                signature: signature.signature,
                slot: signature.slot,
                instruction_index: u32::try_from(index)?,
                inner_instruction_index: None,
            },
            action: Action::AuthorityChange,
            finality: Finality::Finalized,
            amount: None,
            decimals: 0,
            mint: None,
            source_account: Some(transfer.previous_authority.clone()),
            recipient_account: Some(transfer.vault.clone()),
            approval_account: None,
            reason_code: Some("program_upgrade_authority_transferred".into()),
            execute_after_slot: None,
            occurred_at: transaction
                .get("blockTime")
                .and_then(Value::as_i64)
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0)),
            observed_at: capture.observed_at,
            provenance: Provenance::DevnetRpc,
        };
        self.store
            .commit_batch(
                &self.project.project_id,
                &[Captures {
                    transaction: capture,
                    events: vec![event],
                }],
                None,
            )
            .await?;
        Ok(true)
    }

    async fn collect(&self, rpc: &RpcClient, source: &Source, through: Option<u64>) -> Result<()> {
        let checkpoint = self
            .store
            .checkpoint(&self.project, &source.address)
            .await?;
        let mut last_rpc_success = None;
        let retry_before_confirmed = rpc.retry_at();
        let confirmed = self
            .observe_confirmed(rpc, source, &mut last_rpc_success)
            .await;
        let result = match confirmed {
            Err(error) if self.fallback.is_some() && rpc.retry_at() > retry_before_confirmed => {
                Err(error)
            }
            confirmed => {
                if let Err(error) = confirmed {
                    tracing::warn!(source = %source.address, %error, "confirmed poll incomplete");
                }
                self.recover(rpc, source, &checkpoint, through, &mut last_rpc_success)
                    .await
            }
        };
        if result.is_err() {
            self.store
                .commit_batch(
                    &self.project.project_id,
                    &[],
                    Some(CheckpointUpdate {
                        address: source.address.clone(),
                        expected: checkpoint.cursor,
                        next: None,
                        verified_through: None,
                        rpc_success: last_rpc_success,
                        recovering: true,
                    }),
                )
                .await?;
        }
        result
    }

    async fn observe_confirmed(
        &self,
        rpc: &RpcClient,
        source: &Source,
        last_rpc_success: &mut Option<chrono::DateTime<Utc>>,
    ) -> Result<()> {
        let signatures = rpc
            .signatures(&source.address, Finality::Confirmed, None, PAGE_SIZE, None)
            .await?;
        *last_rpc_success = Some(Utc::now());
        let known = self
            .store
            .known_signatures(&self.project.project_id)
            .await?;
        for signature in signatures
            .iter()
            .rev()
            .filter(|signature| !known.contains(&signature.signature))
        {
            if let Some(transaction) = rpc
                .transaction(&signature.signature, Finality::Confirmed)
                .await?
            {
                *last_rpc_success = Some(Utc::now());
                if transaction
                    .parse()?
                    .get("slot")
                    .and_then(serde_json::Value::as_u64)
                    != Some(signature.slot)
                {
                    continue;
                }
                let events = decode(&self.project, &transaction, self.provenance())?;
                self.store
                    .commit_batch(
                        &self.project.project_id,
                        &[Captures {
                            transaction,
                            events,
                        }],
                        None,
                    )
                    .await?;
            }
        }
        Ok(())
    }

    async fn recover(
        &self,
        rpc: &RpcClient,
        source: &Source,
        checkpoint: &Checkpoint,
        through: Option<u64>,
        last_rpc_success: &mut Option<chrono::DateTime<Utc>>,
    ) -> Result<()> {
        let through = match through {
            Some(through) => through.max(checkpoint.verified_through.unwrap_or_default()),
            None => {
                let through = rpc.slot().await?;
                *last_rpc_success = Some(Utc::now());
                through
            }
        };
        let anchor = checkpoint
            .cursor
            .as_deref()
            .unwrap_or(&source.seed_signature);
        let mut before = None;
        let mut seen = BTreeSet::new();
        let mut covered = Vec::new();
        let mut anchor_entry = None;
        while anchor_entry.is_none() {
            let page = rpc
                .signatures(
                    &source.address,
                    Finality::Finalized,
                    before.as_deref(),
                    PAGE_SIZE,
                    Some(through),
                )
                .await?;
            *last_rpc_success = Some(Utc::now());
            let last_sig = page.last().map(|entry| entry.signature.clone());
            for signature in page {
                if !seen.insert(signature.signature.clone()) {
                    bail!("RPC signature pagination repeated a transaction");
                }
                if signature.signature == anchor {
                    if checkpoint
                        .cursor_slot
                        .is_some_and(|slot| slot != signature.slot)
                        || signature.slot > through
                    {
                        bail!("RPC changed the finalized anchor for {}", source.address);
                    }
                    anchor_entry = Some(signature);
                    break;
                }
                if signature.slot <= through {
                    covered.push(signature);
                }
            }
            if anchor_entry.is_none() {
                before = Some(last_sig.context("finalized anchor absent from RPC history")?);
            }
        }
        let anchor_entry = anchor_entry.expect("anchor loop ended at verified signature");
        let head = covered
            .first()
            .cloned()
            .unwrap_or_else(|| anchor_entry.clone());
        if checkpoint.cursor.is_none() {
            covered.push(anchor_entry);
        }

        let known = self
            .store
            .known_finalized_slots(&self.project.project_id, &covered)
            .await?;
        for Signature { signature, slot } in covered.into_iter().rev() {
            if let Some(saved_slot) = known.get(&signature) {
                if *saved_slot != slot {
                    bail!("finalized RPC transaction does not match its saved slot");
                }
                continue;
            }
            let transaction = rpc
                .transaction(&signature, Finality::Finalized)
                .await?
                .context("finalized transaction unavailable")?;
            *last_rpc_success = Some(Utc::now());
            if transaction
                .parse()?
                .get("slot")
                .and_then(serde_json::Value::as_u64)
                != Some(slot)
            {
                bail!("finalized RPC transaction does not match its listed slot");
            }
            let events = decode(&self.project, &transaction, self.provenance())?;
            // Preserve verified observations if a later RPC request fails. The source
            // checkpoint still advances only when every listed observation is saved.
            self.store
                .commit_batch(
                    &self.project.project_id,
                    &[Captures {
                        transaction,
                        events,
                    }],
                    None,
                )
                .await?;
        }
        self.store
            .commit_batch(
                &self.project.project_id,
                &[],
                Some(CheckpointUpdate {
                    address: source.address.clone(),
                    expected: checkpoint.cursor.clone(),
                    next: Some(head),
                    verified_through: Some(through),
                    rpc_success: *last_rpc_success,
                    recovering: false,
                }),
            )
            .await
    }

    fn provenance(&self) -> Provenance {
        if self.project.cluster == "devnet" {
            Provenance::DevnetRpc
        } else {
            Provenance::LocalnetRpc
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{Fixture, DEMO_FIXTURE};
    use axum::{
        extract::State,
        http::{header::RETRY_AFTER, StatusCode},
        response::{IntoResponse, Response},
        routing::post,
        Json, Router,
    };
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use tokio::time::Instant;

    #[derive(Clone)]
    struct BackfillRpc {
        seed: String,
        head: String,
        seed_response: Value,
        head_response: Value,
        throttled_at: Arc<Mutex<Option<Instant>>>,
        fetched: Arc<Mutex<Vec<String>>>,
    }

    async fn backfill_rpc(State(mock): State<BackfillRpc>, Json(request): Json<Value>) -> Response {
        let params = &request["params"];
        match request["method"].as_str().unwrap() {
            "getGenesisHash" => {
                Json(json!({"result": "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"}))
                    .into_response()
            }
            "getSignaturesForAddress" if params[1]["commitment"] == "confirmed" => {
                Json(json!({"result": []})).into_response()
            }
            "getSignaturesForAddress" => Json(json!({"result": [
                {"signature": mock.head, "slot": 601},
                {"signature": mock.seed, "slot": 600}
            ]}))
            .into_response(),
            "getSlot" => {
                assert!(
                    mock.throttled_at.lock().unwrap().unwrap().elapsed() >= Duration::from_secs(1)
                );
                Json(json!({"result": 602})).into_response()
            }
            "getTransaction" => {
                assert_eq!(params[1]["commitment"], "finalized");
                let signature = params[0].as_str().unwrap();
                mock.fetched.lock().unwrap().push(signature.into());
                if signature == mock.seed {
                    Json(mock.seed_response).into_response()
                } else {
                    assert_eq!(signature, mock.head);
                    let mut throttled_at = mock.throttled_at.lock().unwrap();
                    if throttled_at.is_none() {
                        *throttled_at = Some(Instant::now());
                        (StatusCode::TOO_MANY_REQUESTS, [(RETRY_AFTER, "1")]).into_response()
                    } else {
                        Json(mock.head_response).into_response()
                    }
                }
            }
            other => panic!("unexpected RPC method: {other}"),
        }
    }

    #[tokio::test]
    async fn finalized_backfill_keeps_partial_observations_and_resumes_after_throttling(
    ) -> Result<()> {
        let Ok(url) = std::env::var("CHAINPROOF_LEDGER_TEST_DATABASE_URL") else {
            eprintln!("set CHAINPROOF_LEDGER_TEST_DATABASE_URL to execute PostgreSQL integration");
            return Ok(());
        };
        let pool = sqlx::PgPool::connect(&url).await?;
        sqlx::migrate!().run(&pool).await?;
        let store = Store(pool);
        let fixture: Fixture = serde_json::from_str(DEMO_FIXTURE)?;
        let seed = &fixture.steps[0].observations[0];
        let head = &fixture.steps[0].observations[1];
        let mut project = fixture.project;
        project.project_id = format!("backfill-test-{}", uuid::Uuid::new_v4());
        project.sources = [&project.program, &project.vault_account]
            .into_iter()
            .map(|address| Source {
                address: address.clone(),
                seed_signature: seed.signature.clone(),
            })
            .collect();
        store.register_project(&project).await?;
        let source = project.sources[0].clone();
        let fetched = Arc::new(Mutex::new(Vec::new()));
        let primary = BackfillRpc {
            seed: seed.signature.clone(),
            head: head.signature.clone(),
            seed_response: serde_json::from_str(&seed.response_body)?,
            head_response: serde_json::from_str(&head.response_body)?,
            throttled_at: Arc::default(),
            fetched: fetched.clone(),
        };
        let fallback_fetched = Arc::new(Mutex::new(Vec::new()));
        let backup = BackfillRpc {
            throttled_at: Arc::new(Mutex::new(Some(Instant::now() - Duration::from_secs(2)))),
            fetched: fallback_fetched.clone(),
            ..primary.clone()
        };
        let mock = Router::new()
            .route("/", post(backfill_rpc))
            .with_state(primary);
        let backup_mock = Router::new()
            .route("/", post(backfill_rpc))
            .with_state(backup);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let rpc = RpcClient::new(&format!("http://{}", listener.local_addr()?))?;
        let _server = tokio::spawn(async move { axum::serve(listener, mock).await });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let backup_rpc = RpcClient::new(&format!("http://{}", listener.local_addr()?))?;
        let _backup_server = tokio::spawn(async move { axum::serve(listener, backup_mock).await });
        let collector = Collector {
            project,
            store,
            rpc: rpc.clone(),
            fallback: Some(backup_rpc.clone()),
        };

        let error = collector
            .collect(&rpc, &source, Some(602))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("HTTP 429"));
        let checkpoint = collector
            .store
            .checkpoint(&collector.project, &source.address)
            .await?;
        assert!(checkpoint.recovering);
        assert!(checkpoint.cursor.is_none());
        assert!(checkpoint.verified_through.is_none());
        let saved = collector
            .store
            .known_signatures(&collector.project.project_id)
            .await?;
        assert_eq!(saved, BTreeSet::from([seed.signature.clone()]));

        backup_rpc.verify_devnet().await?;
        collector
            .collect(&backup_rpc, &source, Some(backup_rpc.slot().await?))
            .await?;

        // The primary waits for its own cooldown and resumes at the shared finalized checkpoint.
        let through = rpc.slot().await?;
        collector.collect(&rpc, &source, Some(through)).await?;
        let checkpoint = collector
            .store
            .checkpoint(&collector.project, &source.address)
            .await?;
        assert!(!checkpoint.recovering);
        assert_eq!(checkpoint.cursor.as_deref(), Some(head.signature.as_str()));
        assert_eq!(checkpoint.verified_through, Some(602));
        assert_eq!(
            *fetched.lock().unwrap(),
            [seed.signature.clone(), head.signature.clone()]
        );
        assert_eq!(
            fallback_fetched.lock().unwrap().as_slice(),
            std::slice::from_ref(&head.signature)
        );
        let other_source = &collector.project.sources[1];
        collector
            .collect(&backup_rpc, other_source, Some(602))
            .await?;
        let project = &collector.project.project_id;
        let revision = collector.store.revision(project, false).await?;
        collector.collect(&backup_rpc, &source, Some(605)).await?;
        collector
            .collect(&backup_rpc, other_source, Some(605))
            .await?;
        assert_eq!(collector.store.revision(project, false).await?, revision);
        let (slot, success) = collector.store.coverage_heartbeat(project).await?;
        assert_eq!(slot.as_deref(), Some("605"));
        assert!(success.is_some());
        Ok(())
    }
}
