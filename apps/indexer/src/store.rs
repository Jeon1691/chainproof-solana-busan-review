use crate::{
    config::{Invoice, Project},
    domain::{
        build_view, Alert, Coverage, CoverageStatus, EventDetail, Finality, LedgerEvent, Mode,
        ProgramUpgradeAuthority, ProjectSnapshot, Provenance, ReviewMetadata, ReviewStatus, Source,
        TokenAmount, VaultVerification, VaultVerificationStatus, ViewInput, Window, RULES_VERSION,
    },
    replay::Fixture,
    solana::{CapturedTransaction, Signature, VaultBalanceObservation},
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json, PgPool, Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use utoipa::ToSchema;

#[derive(Clone)]
pub struct Store(pub PgPool);

#[derive(Debug, thiserror::Error)]
pub enum Conflict {
    #[error("ingest cursor was changed by another collector")]
    Cursor,
    #[error("same idempotency key has different content")]
    Idempotency,
    #[error("no matching record")]
    NotFound,
    #[error("invalid alert review transition")]
    ReviewTransition,
}

pub struct Captures {
    pub transaction: CapturedTransaction,
    pub events: Vec<LedgerEvent>,
}

#[derive(Debug, Clone)]
pub struct Checkpoint {
    pub cursor: Option<String>,
    pub cursor_slot: Option<u64>,
    pub verified_through: Option<u64>,
    pub last_rpc_success: Option<DateTime<Utc>>,
    pub tracking_started_at: DateTime<Utc>,
    pub delayed: bool,
    pub recovering: bool,
}

pub struct CheckpointUpdate {
    pub address: String,
    pub expected: Option<String>,
    pub next: Option<Signature>,
    pub verified_through: Option<u64>,
    pub rpc_success: Option<DateTime<Utc>>,
    pub recovering: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRequest {
    pub request_id: String,
    pub status: ReviewStatus,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewReceipt {
    pub request_id: String,
    pub alert_id: String,
    pub status: ReviewStatus,
    pub reason: String,
    pub reviewed_at: DateTime<Utc>,
}

pub struct LiveData {
    pub snapshot: ProjectSnapshot,
    pub raw: BTreeMap<String, Value>,
    pub invoices: Vec<Invoice>,
}

struct EventRow {
    event: Json<LedgerEvent>,
    response_body: Option<String>,
}

impl Store {
    pub async fn register_project(&self, project: &Project) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query("INSERT INTO projects (id, config, public_demo) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(&project.project_id).bind(Json(project)).bind(project.public_demo).execute(&mut *tx).await?;
        let (Json(existing), _): (Json<Project>, i64) =
            locking_project(&mut tx, &project.project_id).await?;
        if existing != *project {
            bail!("configuration differs for project {}", project.project_id);
        }
        for source in &project.sources {
            sqlx::query("INSERT INTO sync_state (project_id, cluster, source_address) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
                .bind(&project.project_id).bind(&project.cluster).bind(&source.address).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn import_fixture(&self, fixture: &Fixture) -> Result<()> {
        fixture.validate()?;
        let exists = self.project(&fixture.project.project_id, false).await?;
        if exists.is_none() {
            self.register_project(&fixture.project).await?;
        }
        let mut tx = self.0.begin().await?;
        let (Json(project), _): (Json<Project>, i64) =
            locking_project(&mut tx, &fixture.project.project_id).await?;
        if project.public_demo != fixture.project.public_demo
            || project.cluster != fixture.project.cluster
        {
            bail!("fixture does not match project's visibility or cluster");
        }
        let digest = Sha256::digest(serde_json::to_vec(fixture)?).to_vec();
        let inserted = sqlx::query("INSERT INTO replay_scenarios (project_id, scenario_id, digest, fixture) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(&project.project_id).bind(&fixture.scenario_id).bind(&digest).bind(Json(fixture)).execute(&mut *tx).await?.rows_affected();
        if inserted == 0 {
            let existing: Vec<u8> = sqlx::query_scalar(
                "SELECT digest FROM replay_scenarios WHERE project_id=$1 AND scenario_id=$2",
            )
            .bind(&project.project_id)
            .bind(&fixture.scenario_id)
            .fetch_one(&mut *tx)
            .await?;
            if existing != digest {
                bail!("replay scenario already exists with different content");
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn project(&self, project_id: &str, public_only: bool) -> Result<Option<Project>> {
        let project = sqlx::query_scalar!(
            r#"SELECT config AS "config!: Json<Project>" FROM projects WHERE id=$1 AND (NOT $2 OR public_demo)"#,
            project_id, public_only,
        ).fetch_optional(&self.0).await?;
        Ok(project.map(|project| project.0))
    }

    pub async fn revision(&self, project_id: &str, public_only: bool) -> Result<Option<i64>> {
        Ok(sqlx::query_scalar!(
            "SELECT revision FROM projects WHERE id=$1 AND (NOT $2 OR public_demo)",
            project_id,
            public_only,
        )
        .fetch_optional(&self.0)
        .await?)
    }

    pub async fn has_verified_live_history(&self, project_id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT COALESCE(bool_and(verified_through_slot IS NOT NULL), false)
             FROM sync_state WHERE project_id=$1",
        )
        .bind(project_id)
        .fetch_one(&self.0)
        .await?)
    }

    pub async fn coverage_heartbeat(
        &self,
        project_id: &str,
    ) -> Result<(Option<String>, Option<DateTime<Utc>>)> {
        Ok(sqlx::query_as(
            "SELECT CASE WHEN bool_and(verified_through_slot IS NOT NULL) THEN MIN(verified_through_slot)::text END,
                    CASE WHEN bool_and(last_rpc_success_at IS NOT NULL) THEN MIN(last_rpc_success_at) END
             FROM sync_state WHERE project_id=$1",
        ).bind(project_id).fetch_one(&self.0).await?)
    }

    pub async fn fixture(
        &self,
        project_id: &str,
        scenario: Option<&str>,
        public_only: bool,
    ) -> Result<Option<Fixture>> {
        let row: Option<Json<Fixture>> = sqlx::query_scalar(
            "SELECT r.fixture FROM replay_scenarios r JOIN projects p ON p.id=r.project_id
             WHERE p.id=$1 AND ($2::text IS NULL OR r.scenario_id=$2) AND (NOT $3 OR p.public_demo)
             ORDER BY r.scenario_id LIMIT 1",
        )
        .bind(project_id)
        .bind(scenario)
        .bind(public_only)
        .fetch_optional(&self.0)
        .await?;
        Ok(row.map(|fixture| fixture.0))
    }

    pub async fn checkpoint(&self, project: &Project, address: &str) -> Result<Checkpoint> {
        let mut connection = self.0.acquire().await?;
        read_checkpoint(&mut connection, project, address).await
    }

    pub async fn known_signatures(&self, project_id: &str) -> Result<BTreeSet<String>> {
        let signatures: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT r.signature FROM observed_transactions o JOIN raw_transactions r ON r.id=o.raw_transaction_id
             WHERE o.project_id=$1")
            .bind(project_id).fetch_all(&self.0).await?;
        Ok(signatures.into_iter().collect())
    }

    pub async fn known_finalized_slots(
        &self,
        project_id: &str,
        signatures: &[Signature],
    ) -> Result<BTreeMap<String, u64>> {
        if signatures.is_empty() {
            return Ok(BTreeMap::new());
        }
        let keys: Vec<&str> = signatures
            .iter()
            .map(|entry| entry.signature.as_str())
            .collect();
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT o.signature, r.slot::text
             FROM observed_transactions o JOIN raw_transactions r ON r.id=o.raw_transaction_id
             WHERE o.project_id=$1 AND o.commitment='finalized' AND o.signature=ANY($2)",
        )
        .bind(project_id)
        .bind(keys)
        .fetch_all(&self.0)
        .await?;
        rows.into_iter()
            .map(|(signature, slot)| Ok((signature, slot.parse()?)))
            .collect()
    }

    pub async fn commit_batch(
        &self,
        project_id: &str,
        captures: &[Captures],
        update: Option<CheckpointUpdate>,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let (Json(project), revision) = locking_project(&mut tx, project_id).await?;
        let mut changed = false;
        for batch in captures {
            changed |= save_observation(&mut tx, &project, batch).await?;
        }
        if let Some(update) = update {
            let previous = read_checkpoint(&mut tx, &project, &update.address).await?;
            if previous.cursor != update.expected {
                return Err(Conflict::Cursor.into());
            }
            let (next_signature, next_slot, next_through) = match (
                update.next,
                update.verified_through,
            ) {
                (Some(next), Some(through))
                    if !update.recovering
                        && previous.cursor_slot.is_none_or(|slot| next.slot >= slot)
                        && previous.verified_through.is_none_or(|slot| through >= slot)
                        && through >= next.slot =>
                {
                    let saved = sqlx::query_scalar!(
                        r#"SELECT EXISTS (
                             SELECT 1 FROM observed_transactions o JOIN raw_transactions t ON t.id=o.raw_transaction_id
                             WHERE o.project_id=$1 AND o.signature=$2 AND o.commitment='finalized' AND t.slot=$3::text::numeric
                           ) AS "saved!""#,
                        project_id, &next.signature, next.slot.to_string(),
                    ).fetch_one(&mut *tx).await?;
                    if !saved {
                        bail!("checkpoint head has no finalized observation");
                    }
                    (Some(next.signature), Some(next.slot), Some(through))
                }
                (None, None) => (
                    previous.cursor.clone(),
                    previous.cursor_slot,
                    previous.verified_through,
                ),
                _ => bail!("invalid checkpoint advancement"),
            };
            let newest_rpc = update.rpc_success.max(previous.last_rpc_success);
            let delayed = Utc::now()
                .signed_duration_since(newest_rpc.unwrap_or(previous.tracking_started_at))
                .num_seconds()
                >= 60;
            changed |= previous.recovering != update.recovering || previous.delayed != delayed;
            let watermark_before = if previous.verified_through != next_through {
                Some(collection_watermark(&mut tx, project_id).await?)
            } else {
                None
            };
            sqlx::query("UPDATE sync_state SET signature=$4, verified_slot=$5::text::numeric, verified_through_slot=$6::text::numeric,
                    last_rpc_success_at=$7, recovering=$8, delayed=$9 WHERE project_id=$1 AND cluster=$2 AND source_address=$3")
                .bind(project_id).bind(&project.cluster).bind(update.address).bind(next_signature)
                .bind(next_slot.map(|slot| slot.to_string())).bind(next_through.map(|slot| slot.to_string()))
                .bind(newest_rpc).bind(update.recovering).bind(delayed).execute(&mut *tx).await?;
            if let Some(before) = watermark_before {
                if let Some(after) = collection_watermark(&mut tx, project_id).await? {
                    changed |= match before {
                        None => true,
                        Some(before) if before != after => {
                            watermark_exposes_new_state(&mut tx, project_id, &before, &after)
                                .await?
                        }
                        Some(_) => false,
                    };
                }
            }
        }
        if changed {
            advance(&mut tx, &project, revision).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn record_account_evidence(
        &self,
        project_id: &str,
        vault: Option<VaultBalanceObservation>,
        authority: Option<ProgramUpgradeAuthority>,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let (Json(project), revision) = locking_project(&mut tx, project_id).await?;
        let mut changed = false;
        if let Some(vault) = vault {
            let through = collection_watermark(&mut tx, project_id).await?;
            let through = through.map(|slot| slot.parse::<u64>()).transpose()?;
            if through.is_some_and(|through| vault.slot <= through) {
                changed |= save_vault_check(&mut tx, &project, revision, vault).await?;
            }
        }
        if let Some(mut authority) = authority {
            let slot = authority
                .observed_slot
                .as_deref()
                .context("missing program observation slot")?
                .parse::<u64>()?;
            if authority.program != project.program {
                bail!("unexpected program authority observation");
            }
            changed |= save_program_authority(&mut tx, project_id, slot, &mut authority).await?;
        }
        if changed {
            sqlx::query("UPDATE projects SET revision=revision+1 WHERE id=$1")
                .bind(project_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn register_invoices(&self, project_id: &str, invoices: &[Invoice]) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let (Json(project), revision) = locking_project(&mut tx, project_id).await?;
        crate::config::validate_invoices(&project, invoices)?;
        let mut changed = false;
        for invoice in invoices {
            let inserted = sqlx::query("INSERT INTO invoices (project_id,payment_id,version,record) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                .bind(project_id).bind(&invoice.payment_id).bind(i64::from(invoice.version)).bind(Json(invoice))
                .execute(&mut *tx).await?.rows_affected();
            if inserted == 0 {
                let stored: Json<Invoice> = sqlx::query_scalar("SELECT record FROM invoices WHERE project_id=$1 AND payment_id=$2 AND version=$3")
                    .bind(project_id).bind(&invoice.payment_id).bind(i64::from(invoice.version)).fetch_one(&mut *tx).await?;
                if stored.0 != *invoice {
                    return Err(Conflict::Idempotency.into());
                }
            }
            changed |= inserted > 0;
        }
        if changed {
            advance(&mut tx, &project, revision).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn read_live(
        &self,
        project_id: &str,
        public_only: bool,
        window: Window,
        slot: Option<u64>,
        include_raw: bool,
    ) -> Result<LiveData> {
        let mut tx = self.0.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        let row = sqlx::query!(
            r#"SELECT config AS "config!: Json<Project>", revision FROM projects WHERE id=$1 AND (NOT $2 OR public_demo)"#,
            project_id, public_only,
        ).fetch_optional(&mut *tx).await?.ok_or(Conflict::NotFound)?;
        let data = read_live(
            &mut tx,
            &row.config.0,
            row.revision,
            window,
            slot,
            include_raw,
        )
        .await?;
        tx.commit().await?;
        Ok(data)
    }

    pub async fn save_review(
        tx: &mut Transaction<'_, Postgres>,
        project_id: &str,
        alert_id: &str,
        actor: &str,
        request: &ReviewRequest,
    ) -> Result<ReviewReceipt> {
        let (Json(project), revision) = locking_project(tx, project_id).await?;
        let payload = json!({"alertId": alert_id, "actor": actor, "request": request});
        let existing: Option<(Json<Value>, Json<ReviewReceipt>)> = sqlx::query_as(
            "SELECT request, response FROM alert_reviews WHERE project_id=$1 AND request_id=$2",
        )
        .bind(project_id)
        .bind(&request.request_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((Json(original), Json(receipt))) = existing {
            return if original == payload {
                Ok(receipt)
            } else {
                Err(Conflict::Idempotency.into())
            };
        }
        let current: Json<Alert> =
            sqlx::query_scalar("SELECT record FROM alerts WHERE project_id=$1 AND alert_id=$2")
                .bind(project_id)
                .bind(alert_id)
                .fetch_optional(&mut **tx)
                .await?
                .ok_or(Conflict::NotFound)?;
        if !matches!(
            (current.0.review_status, request.status),
            (ReviewStatus::Open, ReviewStatus::InReview)
                | (ReviewStatus::InReview, ReviewStatus::Resolved)
        ) {
            return Err(Conflict::ReviewTransition.into());
        }
        let receipt = ReviewReceipt {
            request_id: request.request_id.clone(),
            alert_id: alert_id.into(),
            status: request.status,
            reason: request.reason.clone(),
            reviewed_at: Utc::now(),
        };
        sqlx::query("INSERT INTO alert_reviews (project_id,alert_id,request_id,actor,request,response,reviewed_at) VALUES ($1,$2,$3,$4,$5,$6,$7)")
            .bind(project_id).bind(alert_id).bind(&request.request_id).bind(actor)
            .bind(Json(payload)).bind(Json(&receipt)).bind(receipt.reviewed_at).execute(&mut **tx).await?;
        advance(tx, &project, revision).await?;
        Ok(receipt)
    }

    pub async fn save_attempt(
        tx: &mut Transaction<'_, Postgres>,
        project_id: &str,
        request_id: &str,
        payload: Value,
        event: EventDetail,
        verified: Option<Captures>,
    ) -> Result<EventDetail> {
        let (Json(project), revision) = locking_project(tx, project_id).await?;
        let existing: Option<(Json<Value>, Json<EventDetail>)> = sqlx::query_as(
            "SELECT request, event FROM control_attempts WHERE project_id=$1 AND request_id=$2",
        )
        .bind(project_id)
        .bind(request_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((Json(original), Json(event))) = existing {
            return if original == payload {
                Ok(event)
            } else {
                Err(Conflict::Idempotency.into())
            };
        }
        if let Some(verified) = verified {
            save_observation(tx, &project, &verified).await?;
        }
        sqlx::query("INSERT INTO control_attempts (project_id,request_id,request,event) VALUES ($1,$2,$3,$4)")
            .bind(project_id).bind(request_id).bind(Json(payload)).bind(Json(&event)).execute(&mut **tx).await?;
        advance(tx, &project, revision).await?;
        Ok(event)
    }
}

async fn collection_watermark(
    tx: &mut Transaction<'_, Postgres>,
    project: &str,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT CASE WHEN bool_and(verified_through_slot IS NOT NULL) THEN MIN(verified_through_slot)::text END
         FROM sync_state WHERE project_id=$1",
    ).bind(project).fetch_one(&mut **tx).await?)
}

async fn watermark_exposes_new_state(
    tx: &mut Transaction<'_, Postgres>,
    project: &str,
    previous: &str,
    next: &str,
) -> Result<bool> {
    // A higher slot reveals previously gated transactions and ends scheduled waiting windows.
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM ledger_events e JOIN raw_transactions t ON t.id=e.raw_transaction_id
            WHERE e.project_id=$1 AND e.commitment='finalized' AND (
                t.slot > $2::text::numeric AND t.slot <= $3::text::numeric OR
                EXISTS (SELECT 1 FROM (VALUES
                    ((e.event->>'execute_after_slot')::numeric),
                    ((e.event #>> '{action,Propose,expires_at_slot}')::numeric)
                ) AS boundary(slot) WHERE slot > $2::text::numeric AND slot <= $3::text::numeric)
            )
        )",
    )
    .bind(project)
    .bind(previous)
    .bind(next)
    .fetch_one(&mut **tx)
    .await?)
}

async fn locking_project(
    tx: &mut Transaction<'_, Postgres>,
    project_id: &str,
) -> Result<(Json<Project>, i64)> {
    let row = sqlx::query!(
        r#"SELECT config AS "config!: Json<Project>", revision FROM projects WHERE id=$1 FOR UPDATE"#,
        project_id,
    ).fetch_optional(&mut **tx).await?.ok_or(Conflict::NotFound)?;
    Ok((row.config, row.revision))
}

async fn read_checkpoint(
    connection: &mut sqlx::PgConnection,
    project: &Project,
    address: &str,
) -> Result<Checkpoint> {
    let row = sqlx::query!(
        r#"SELECT signature, verified_slot::text AS "slot?", verified_through_slot::text AS "through?",
                   last_rpc_success_at, tracking_started_at, delayed, recovering
           FROM sync_state WHERE project_id=$1 AND cluster=$2 AND source_address=$3"#,
        &project.project_id, &project.cluster, address,
    ).fetch_optional(connection).await?.ok_or(Conflict::NotFound)?;
    Ok(Checkpoint {
        cursor: row.signature,
        cursor_slot: row.slot.map(|slot| slot.parse()).transpose()?,
        verified_through: row.through.map(|slot| slot.parse()).transpose()?,
        last_rpc_success: row.last_rpc_success_at,
        tracking_started_at: row.tracking_started_at,
        delayed: row.delayed,
        recovering: row.recovering,
    })
}

async fn save_observation(
    tx: &mut Transaction<'_, Postgres>,
    project: &Project,
    batch: &Captures,
) -> Result<bool> {
    let capture = &batch.transaction;
    let parsed = capture.parse()?;
    let slot = parsed
        .get("slot")
        .and_then(Value::as_u64)
        .context("missing RPC slot")?;
    let digest = Sha256::digest(serde_json::to_vec(&parsed)?).to_vec();
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT raw_transaction_id, commitment FROM observed_transactions WHERE project_id=$1 AND signature=$2")
        .bind(&project.project_id).bind(&capture.signature).fetch_optional(&mut **tx).await?;
    if existing.as_ref().is_some_and(|(_, commitment)| {
        commitment == "finalized" && capture.finality == Finality::Confirmed
    }) {
        return Ok(false);
    }

    let raw_id: i64 = sqlx::query_scalar(
        "INSERT INTO raw_transactions (cluster,signature,commitment,slot,observed_at,response_body,response_hash)
         VALUES ($1,$2,$3,$4::text::numeric,$5,$6,$7)
         ON CONFLICT (cluster,signature,commitment,response_hash) DO UPDATE SET response_hash=excluded.response_hash RETURNING id")
        .bind(&project.cluster).bind(&capture.signature).bind(capture.finality.as_str())
        .bind(slot.to_string()).bind(capture.observed_at).bind(&capture.response_body).bind(&digest).fetch_one(&mut **tx).await?;
    if existing.as_ref().is_some_and(|(id, _)| *id == raw_id) {
        return Ok(false);
    }

    if let Some((existing_id, _)) = existing
        .as_ref()
        .filter(|(_, commitment)| commitment == "finalized")
    {
        let previous: String =
            sqlx::query_scalar("SELECT response_body FROM raw_transactions WHERE id=$1")
                .bind(existing_id)
                .fetch_one(&mut **tx)
                .await?;
        let previous: Value = serde_json::from_str(&previous)?;
        if previous.pointer("/result/slot") != parsed.get("slot")
            || previous.pointer("/result/meta/err") != parsed.pointer("/meta/err")
        {
            bail!(
                "conflicting finalized RPC outcome for {}",
                capture.signature
            );
        }
    }
    sqlx::query(
        "INSERT INTO observed_transactions (project_id,signature,commitment,raw_transaction_id) VALUES ($1,$2,$3,$4)
         ON CONFLICT (project_id,signature) DO UPDATE SET commitment=excluded.commitment, raw_transaction_id=excluded.raw_transaction_id")
        .bind(&project.project_id).bind(&capture.signature).bind(capture.finality.as_str()).bind(raw_id).execute(&mut **tx).await?;

    let mut changed = false;
    let mut active = Vec::new();
    for event in &batch.events {
        if event.transaction.signature != capture.signature
            || event.transaction.slot != slot
            || event.finality != capture.finality
        {
            bail!("normalized event does not match the RPC observation");
        }
        let id = event.id(&project.cluster);
        active.push(id.clone());
        let outer = i32::try_from(event.transaction.instruction_index)?;
        let inner = event
            .transaction
            .inner_instruction_index
            .map(i32::try_from)
            .transpose()?
            .unwrap_or(-1);
        sqlx::query(
            "INSERT INTO event_observations (project_id,raw_transaction_id,event_id,event)
                     VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
        )
        .bind(&project.project_id)
        .bind(raw_id)
        .bind(&id)
        .bind(Json(event))
        .execute(&mut **tx)
        .await?;
        let existing_event: Option<Json<LedgerEvent>> = sqlx::query_scalar(
            "SELECT event FROM ledger_events WHERE project_id=$1 AND event_id=$2",
        )
        .bind(&project.project_id)
        .bind(&id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(Json(mut previous)) = existing_event {
            previous.observed_at = event.observed_at;
            if previous == *event {
                continue;
            }
        }
        sqlx::query(
            "INSERT INTO ledger_events (project_id,cluster,signature,outer_instruction_index,inner_instruction_index,event_id,commitment,amount_raw,raw_transaction_id,event)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8::text::numeric,$9,$10)
             ON CONFLICT (project_id,cluster,signature,outer_instruction_index,inner_instruction_index)
             DO UPDATE SET commitment=excluded.commitment, amount_raw=excluded.amount_raw, raw_transaction_id=excluded.raw_transaction_id, event=excluded.event")
            .bind(&project.project_id).bind(&project.cluster).bind(&capture.signature).bind(outer).bind(inner)
            .bind(id).bind(capture.finality.as_str()).bind(event.amount.map(|amount| amount.to_string())).bind(raw_id).bind(Json(event))
            .execute(&mut **tx).await?;
        changed = true;
    }
    if capture.finality == Finality::Finalized {
        changed |= sqlx::query("DELETE FROM ledger_events WHERE project_id=$1 AND signature=$2 AND commitment='confirmed' AND NOT (event_id = ANY($3))")
            .bind(&project.project_id).bind(&capture.signature).bind(active).execute(&mut **tx).await?.rows_affected() > 0;
    }
    Ok(changed)
}

async fn read_live(
    tx: &mut Transaction<'_, Postgres>,
    project: &Project,
    revision: i64,
    window: Window,
    slot: Option<u64>,
    include_raw: bool,
) -> Result<LiveData> {
    let now = Utc::now();
    let mut verified_through = None;
    let mut success = None;
    let mut recovering = false;
    let mut delayed = false;
    let mut missing_cursor = false;
    let mut missing_rpc = false;
    for source in &project.sources {
        let checkpoint = read_checkpoint(tx, project, &source.address).await?;
        recovering |= checkpoint.recovering;
        delayed |= checkpoint.delayed
            || now
                .signed_duration_since(
                    checkpoint
                        .last_rpc_success
                        .unwrap_or(checkpoint.tracking_started_at),
                )
                .num_seconds()
                >= 60;
        missing_cursor |= checkpoint.verified_through.is_none();
        missing_rpc |= checkpoint.last_rpc_success.is_none();
        if let Some(through) = checkpoint.verified_through {
            verified_through = Some(verified_through.map_or(through, |old: u64| old.min(through)));
        }
        if let Some(source_success) = checkpoint.last_rpc_success {
            success =
                Some(success.map_or(source_success, |old: DateTime<Utc>| old.min(source_success)));
        }
    }
    if missing_cursor {
        verified_through = None;
    }
    let status = if delayed {
        CoverageStatus::Delayed
    } else if recovering || missing_cursor || project.sources.is_empty() {
        CoverageStatus::Recovering
    } else {
        CoverageStatus::Healthy
    };
    if slot.is_some_and(|slot| verified_through.is_none_or(|through| slot > through)) {
        return Err(anyhow!("requested slot exceeds verified source ranges"));
    }
    let as_of = slot.or(verified_through);
    let rows = sqlx::query_as!(
        EventRow,
        r#"SELECT e.event AS "event!: Json<LedgerEvent>", CASE WHEN $2 THEN t.response_body ELSE NULL END AS "response_body?"
         FROM ledger_events e JOIN raw_transactions t ON t.id=e.raw_transaction_id
         WHERE e.project_id=$1
           AND ((e.commitment='confirmed' AND NOT $3) OR (e.commitment='finalized' AND t.slot <= $4::text::numeric))
         UNION ALL
         SELECT history.event, CASE WHEN $2 THEN last_confirmed.response_body ELSE NULL END
         FROM observed_transactions o
         JOIN raw_transactions finalized ON finalized.id=o.raw_transaction_id
         JOIN LATERAL (
             SELECT t.id, t.response_body
             FROM raw_transactions t
             WHERE t.cluster=finalized.cluster AND t.signature=finalized.signature AND t.commitment='confirmed'
               AND EXISTS (SELECT 1 FROM event_observations history WHERE history.project_id=o.project_id AND history.raw_transaction_id=t.id)
             ORDER BY t.id DESC LIMIT 1
         ) last_confirmed ON true
         JOIN event_observations history ON history.project_id=o.project_id AND history.raw_transaction_id=last_confirmed.id
         WHERE o.project_id=$1 AND o.commitment='finalized' AND NOT $3
           AND ($4::text IS NULL OR finalized.slot > $4::text::numeric)"#,
        &project.project_id, include_raw, slot.is_some(), as_of.map(|slot| slot.to_string()),
    ).fetch_all(&mut **tx).await?;
    let mut events = Vec::with_capacity(rows.len());
    let mut raw = BTreeMap::new();
    for EventRow {
        event: Json(event),
        response_body: response,
    } in rows
    {
        if let Some(response) = response {
            raw.insert(event.id(&project.cluster), serde_json::from_str(&response)?);
        }
        events.push(event);
    }
    let invoices: Vec<Json<Invoice>> = sqlx::query_scalar(
        "SELECT record FROM invoices WHERE project_id=$1 ORDER BY payment_id, version",
    )
    .bind(&project.project_id)
    .fetch_all(&mut **tx)
    .await?;
    let invoices: Vec<_> = invoices.into_iter().map(|invoice| invoice.0).collect();
    let attempts: Vec<Json<EventDetail>> = if slot.is_none() {
        sqlx::query_scalar(
            "SELECT event FROM control_attempts WHERE project_id=$1 ORDER BY request_id",
        )
        .bind(&project.project_id)
        .fetch_all(&mut **tx)
        .await?
    } else {
        Vec::new()
    };
    let attempts: Vec<_> = attempts.into_iter().map(|attempt| attempt.0).collect();
    let recorded: Vec<Json<Alert>> =
        sqlx::query_scalar("SELECT record FROM alerts WHERE project_id=$1")
            .bind(&project.project_id)
            .fetch_all(&mut **tx)
            .await?;
    let event_ids: BTreeSet<_> = events
        .iter()
        .map(|event| event.id(&project.cluster))
        .chain(attempts.iter().map(|attempt| attempt.event_id.clone()))
        .collect();
    let recorded: Vec<_> = recorded
        .into_iter()
        .map(|record| record.0)
        .filter(|alert| {
            alert
                .event_id
                .as_ref()
                .map_or(slot.is_none(), |event_id| event_ids.contains(event_id))
        })
        .collect();
    let reviews: Vec<(String, Json<ReviewReceipt>)> = sqlx::query_as(
        "SELECT DISTINCT ON (alert_id) alert_id, response FROM alert_reviews WHERE project_id=$1
         ORDER BY alert_id, reviewed_at DESC, request_id DESC",
    )
    .bind(&project.project_id)
    .fetch_all(&mut **tx)
    .await?;
    let reviews = reviews
        .into_iter()
        .map(|(id, Json(review))| {
            (
                id,
                ReviewMetadata {
                    status: review.status,
                    reason: review.reason,
                    reviewed_at: review.reviewed_at,
                },
            )
        })
        .collect();
    let coverage = Coverage {
        status,
        complete: status == CoverageStatus::Healthy || slot.is_some(),
        last_rpc_success_at: (!missing_rpc).then_some(success).flatten(),
        last_verified_slot: as_of.map(|slot| slot.to_string()),
    };
    let mut snapshot = build_view(ViewInput {
        project,
        events: &events,
        invoices: &invoices,
        attempts: &attempts,
        recorded_alerts: &recorded,
        reviews: &reviews,
        revision: revision.to_string(),
        coverage,
        mode: Mode::Live,
        scenario_id: None,
        replay_step: None,
        replay_steps: Vec::new(),
        provenance: Some(project_provenance(project)),
        window,
        now,
    });
    if let Some(as_of) = as_of {
        let slot = as_of.to_string();
        let vault: Option<(Json<VaultVerification>, Option<String>)> = sqlx::query_as(
            "SELECT verification, CASE WHEN $3 THEN response_body END FROM vault_balance_checks
             WHERE project_id=$1 AND comparison_slot<=$2::text::numeric ORDER BY comparison_slot DESC LIMIT 1",
        ).bind(&project.project_id).bind(&slot).bind(include_raw).fetch_optional(&mut **tx).await?;
        if let Some((Json(mut verification), response)) = vault {
            verification.response_body = response;
            snapshot.vault_verification = Some(verification);
        }
    }
    let program: Option<(Json<ProgramUpgradeAuthority>, Option<String>)> = sqlx::query_as(
        "SELECT observation, CASE WHEN $3 THEN response_body END FROM program_authority_observations
         WHERE project_id=$1 AND ($2::text IS NULL OR observed_slot<=$2::text::numeric)
         ORDER BY observed_slot DESC LIMIT 1",
    ).bind(&project.project_id).bind(slot.map(|slot| slot.to_string())).bind(include_raw).fetch_optional(&mut **tx).await?;
    if let Some((Json(mut authority), response)) = program {
        authority.response_body = response;
        snapshot.program_upgrade_authority = authority;
    }
    Ok(LiveData {
        snapshot,
        raw,
        invoices,
    })
}

async fn save_vault_check(
    tx: &mut Transaction<'_, Postgres>,
    project: &Project,
    revision: i64,
    observation: VaultBalanceObservation,
) -> Result<bool> {
    let previous: Option<Json<VaultVerification>> = sqlx::query_scalar(
        "SELECT verification FROM vault_balance_checks WHERE project_id=$1 ORDER BY comparison_slot DESC LIMIT 1",
    )
    .bind(&project.project_id)
    .fetch_optional(&mut **tx)
    .await?;
    if previous
        .as_ref()
        .map(|previous| previous.comparison_slot.parse::<u64>())
        .transpose()?
        .is_some_and(|slot| slot >= observation.slot)
    {
        return Ok(false);
    }

    let data = read_live(
        tx,
        project,
        revision,
        Window::default(),
        Some(observation.slot),
        false,
    )
    .await?;
    let ledger_balance = data.snapshot.summary.vault_balance;
    let observed_balance = TokenAmount::new(
        observation.amount,
        project.payment_decimals,
        &project.payment_mint,
    );
    let status = if ledger_balance.as_ref() == Some(&observed_balance) {
        VaultVerificationStatus::Matched
    } else {
        VaultVerificationStatus::NeedsReview
    };
    let verification = VaultVerification {
        status,
        comparison_slot: observation.slot.to_string(),
        vault_account: project.vault_account.clone(),
        ledger_balance,
        observed_balance,
        observed_at: observation.observed_at,
        provenance: project_provenance(project),
        response_body: None,
    };
    let changed = previous.as_ref().is_none_or(|previous| {
        previous.status != verification.status
            || previous.ledger_balance != verification.ledger_balance
            || previous.observed_balance != verification.observed_balance
    });
    sqlx::query(
        "INSERT INTO vault_balance_checks (project_id, comparison_slot, observed_amount_raw, verification, response_body)
         VALUES ($1,$2::text::numeric,$3::text::numeric,$4,$5)"
    ).bind(&project.project_id).bind(&verification.comparison_slot).bind(observation.amount.to_string())
        .bind(Json(&verification)).bind(observation.response_body).execute(&mut **tx).await?;
    if changed {
        update_vault_alert(tx, project, &verification).await?;
    }
    Ok(changed)
}

async fn update_vault_alert(
    tx: &mut Transaction<'_, Postgres>,
    project: &Project,
    verification: &VaultVerification,
) -> Result<()> {
    const RULE: &str = "vault_balance_mismatch";
    let active: Option<Json<Alert>> = sqlx::query_scalar(
        "SELECT record FROM alerts WHERE project_id=$1 AND rule_id=$2 AND record->>'autoCleared'='false'",
    ).bind(&project.project_id).bind(RULE).fetch_optional(&mut **tx).await?;
    let alert = match (active, verification.status) {
        (Some(Json(mut alert)), VaultVerificationStatus::Matched) => {
            alert.auto_cleared = true;
            alert
        }
        (Some(Json(mut alert)), VaultVerificationStatus::NeedsReview) => {
            alert.amount = vault_difference(verification);
            alert
        }
        (None, VaultVerificationStatus::Matched) => return Ok(()),
        (None, VaultVerificationStatus::NeedsReview) => Alert {
            alert_id: format!("{RULE}:{}", verification.comparison_slot),
            event_id: None,
            reason_code: RULE.into(),
            source: Source::Collector,
            review_status: ReviewStatus::Open,
            reviewed_at: None,
            review_reason: None,
            occurred_at: verification.observed_at,
            amount: vault_difference(verification),
            kind: "vault_reconciliation".into(),
            auto_cleared: false,
            cancellation_transaction: None,
        },
    };
    sqlx::query(
        "INSERT INTO alerts (project_id,alert_id,rule_id,record) VALUES ($1,$2,$3,$4)
                ON CONFLICT (project_id,alert_id) DO UPDATE SET record=excluded.record",
    )
    .bind(&project.project_id)
    .bind(&alert.alert_id)
    .bind(RULE)
    .bind(Json(&alert))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn vault_difference(verification: &VaultVerification) -> Option<TokenAmount> {
    let ledger = verification
        .ledger_balance
        .as_ref()?
        .amount_raw
        .parse::<u128>()
        .ok()?;
    let observed = verification
        .observed_balance
        .amount_raw
        .parse::<u128>()
        .ok()?;
    let token = &verification.observed_balance;
    Some(TokenAmount::new(
        ledger.abs_diff(observed),
        token.decimals,
        &token.mint,
    ))
}

async fn save_program_authority(
    tx: &mut Transaction<'_, Postgres>,
    project_id: &str,
    slot: u64,
    observation: &mut ProgramUpgradeAuthority,
) -> Result<bool> {
    let previous: Option<(String, Json<ProgramUpgradeAuthority>)> = sqlx::query_as(
        "SELECT observed_slot::text, observation FROM program_authority_observations
         WHERE project_id=$1 ORDER BY observed_slot DESC LIMIT 1",
    )
    .bind(project_id)
    .fetch_optional(&mut **tx)
    .await?;
    let mut policy_changed = false;
    if let Some((previous_slot, Json(previous))) = previous {
        if previous_slot.parse::<u64>()? >= slot || observation.same_authority_as(&previous) {
            return Ok(false);
        }
        // A temporary observation without Squads data does not erase finalized policy history.
        if observation.authority == previous.authority
            && observation.deployment_slot == previous.deployment_slot
            && previous.squads.is_some()
            && observation.squads.is_none()
        {
            return Ok(false);
        }
        if let (Some(current), Some(prior)) = (&observation.squads, &previous.squads) {
            policy_changed = !current.same_policy_as(prior);
        }
    }
    let body = observation
        .response_body
        .take()
        .context("missing raw program account response")?;
    sqlx::query(
        "INSERT INTO program_authority_observations (project_id,observed_slot,observation,response_body)
         VALUES ($1,$2::text::numeric,$3,$4)",
    ).bind(project_id).bind(slot.to_string()).bind(Json(&*observation)).bind(body).execute(&mut **tx).await?;
    if policy_changed {
        const RULE: &str = "squads_policy_changed";
        let alert = Alert {
            alert_id: format!("{RULE}:{slot}"),
            event_id: None,
            reason_code: RULE.into(),
            source: Source::Collector,
            review_status: ReviewStatus::Open,
            reviewed_at: None,
            review_reason: None,
            occurred_at: observation
                .observed_at
                .context("missing Squads observation time")?,
            amount: None,
            kind: "authority".into(),
            auto_cleared: false,
            cancellation_transaction: None,
        };
        sqlx::query("INSERT INTO alerts (project_id,alert_id,rule_id,record) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(project_id).bind(&alert.alert_id).bind(RULE).bind(Json(&alert)).execute(&mut **tx).await?;
    }
    Ok(true)
}

fn project_provenance(project: &Project) -> Provenance {
    if project.cluster == "devnet" {
        Provenance::DevnetRpc
    } else {
        Provenance::LocalnetRpc
    }
}

async fn advance(
    tx: &mut Transaction<'_, Postgres>,
    project: &Project,
    revision: i64,
) -> Result<()> {
    let next = revision
        .checked_add(1)
        .context("project revision exhausted")?;
    let data = read_live(tx, project, next, Window::default(), None, false).await?;
    sqlx::query("DELETE FROM reconciliations WHERE project_id=$1")
        .bind(&project.project_id)
        .execute(&mut **tx)
        .await?;
    for event in &data.snapshot.events {
        if let Some(result) = event.reconciliation {
            sqlx::query("INSERT INTO reconciliations (project_id,event_id,payment_id,invoice_version,rules_version,result) VALUES ($1,$2,$3,$4,$5,$6)")
                .bind(&project.project_id).bind(&event.event_id).bind(&event.payment_id).bind(event.evidence.invoice_version.map(i64::from))
                .bind(RULES_VERSION).bind(result.code()).execute(&mut **tx).await?;
        }
    }
    for alert in &data.snapshot.alerts {
        let rule = match alert.kind.as_str() {
            "coverage" => "coverage",
            _ => &alert.reason_code,
        };
        sqlx::query("INSERT INTO alerts (project_id,alert_id,event_id,rule_id,record) VALUES ($1,$2,$3,$4,$5)
                    ON CONFLICT (project_id,alert_id) DO UPDATE SET record=excluded.record")
            .bind(&project.project_id).bind(&alert.alert_id).bind(&alert.event_id).bind(rule).bind(Json(alert))
            .execute(&mut **tx).await?;
    }
    sqlx::query("UPDATE projects SET revision=$2 WHERE id=$1")
        .bind(&project.project_id)
        .bind(next)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
