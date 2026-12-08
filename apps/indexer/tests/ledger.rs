use chainproof_indexer::{
    config::Source,
    domain::{Finality, Kind, Provenance, Reconciliation, Status, Window},
    replay::{Fixture, DEMO_FIXTURE},
    solana::{decode, Signature},
    store::{Captures, CheckpointUpdate, Conflict, Store},
};
use chrono::Utc;

fn fixture() -> Fixture {
    serde_json::from_str(DEMO_FIXTURE).unwrap()
}

fn capture(fixture: &Fixture, step: usize, observation: usize) -> Captures {
    let transaction = fixture.steps[step].observations[observation].clone();
    let events = decode(&fixture.project, &transaction, fixture.provenance).unwrap();
    Captures {
        transaction,
        events,
    }
}

#[test]
fn replay_keeps_finalized_totals_until_transition_and_never_counts_rejection() {
    let fixture = fixture();
    fixture.validate().unwrap();
    let pending = fixture
        .view(Some(2), None, Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(pending.provenance, Some(Provenance::Synthetic));
    assert_eq!(pending.summary.vault_balance.unwrap().amount_raw, "800000");
    assert_eq!(
        pending.summary.finalized_spend.unwrap().amount_raw,
        "1200000"
    );
    assert_eq!(
        pending.summary.pending_outflow.unwrap().amount_raw,
        "300000"
    );
    assert_eq!(
        pending.spend_limits[1]
            .remaining
            .as_ref()
            .unwrap()
            .amount_raw,
        "300000"
    );
    let finalized = fixture
        .view(Some(3), None, Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(
        finalized.summary.vault_balance.unwrap().amount_raw,
        "500000"
    );
    assert_eq!(
        finalized.summary.finalized_spend.unwrap().amount_raw,
        "1500000"
    );
    assert_eq!(finalized.summary.pending_outflow.unwrap().amount_raw, "0");
    let rejected = fixture
        .view(Some(4), None, Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(rejected.summary.vault_balance.unwrap().amount_raw, "500000");
    assert_eq!(
        rejected.summary.finalized_spend.unwrap().amount_raw,
        "1500000"
    );
    assert_eq!(
        rejected.spend_limits[1]
            .remaining
            .as_ref()
            .unwrap()
            .amount_raw,
        "0"
    );
    let alert = rejected
        .alerts
        .iter()
        .find(|alert| alert.reason_code == "category_cap_exceeded")
        .unwrap();
    let event = rejected
        .events
        .iter()
        .find(|event| Some(&event.event_id) == alert.event_id.as_ref())
        .unwrap();
    assert_eq!(event.amount.as_ref().unwrap().amount_raw, "50000");
    assert_eq!(event.status, Status::Rejected);
    assert_eq!(event.finality, Some(Finality::Finalized));
    let minted = rejected
        .events
        .iter()
        .find(|event| event.kind == Kind::Issuance && event.status == Status::Finalized)
        .unwrap();
    assert_eq!(minted.amount.as_ref().unwrap().amount_raw, "100000");
    assert_ne!(minted.evidence.proposer, minted.evidence.approver);
    assert!(minted.evidence.proposal_transaction.is_some());
    assert!(minted.evidence.approval_transaction.is_some());
    let slot = fixture
        .view(None, Some(645), Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(slot.summary.pending_outflow.unwrap().amount_raw, "0");
}

#[test]
fn replay_preserves_unreconciled_outflow_alert_after_invoice_registration() {
    let mut fixture = fixture();
    let meter = fixture.invoices.remove(1);
    fixture.steps[4].invoices.push(meter);
    let before = fixture
        .view(Some(3), None, Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(before.summary.vault_balance.unwrap().amount_raw, "500000");
    assert_eq!(
        before.summary.unreconciled_outflow.unwrap().amount_raw,
        "300000"
    );
    let alert = before
        .alerts
        .iter()
        .find(|alert| alert.reason_code == "missing_invoice")
        .unwrap();
    assert!(!alert.auto_cleared);
    let after = fixture
        .view(Some(4), None, Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(after.summary.finalized_spend.unwrap().amount_raw, "1500000");
    assert!(
        after
            .alerts
            .iter()
            .find(|item| item.alert_id == alert.alert_id)
            .unwrap()
            .auto_cleared
    );
}

#[tokio::test]
async fn postgres_checkpoints_retries_reconciliation_and_rollback() -> anyhow::Result<()> {
    let Ok(url) = std::env::var("CHAINPROOF_LEDGER_TEST_DATABASE_URL") else {
        eprintln!("set CHAINPROOF_LEDGER_TEST_DATABASE_URL to execute PostgreSQL integration");
        return Ok(());
    };
    let pool = sqlx::postgres::PgPoolOptions::new().connect(&url).await?;
    sqlx::migrate!().run(&pool).await?;
    let store = Store(pool.clone());
    let mut fixture = fixture();
    let id = format!("ledger-test-{}", uuid::Uuid::new_v4());
    fixture.project.project_id.clone_from(&id);
    fixture.project.public_demo = false;
    for invoice in &mut fixture.invoices {
        invoice.project_id.clone_from(&id);
    }
    let funding = capture(&fixture, 0, 0);
    fixture.project.sources = [&fixture.project.program, &fixture.project.vault_account]
        .into_iter()
        .map(|address| Source {
            address: address.clone(),
            seed_signature: funding.transaction.signature.clone(),
        })
        .collect();
    store.register_project(&fixture.project).await?;
    store.register_invoices(&id, &fixture.invoices[..1]).await?;
    assert!(store.project(&id, true).await?.is_none());
    let first = fixture.project.program.clone();
    let second = fixture.project.vault_account.clone();

    let initial = (0..=1)
        .flat_map(|step| (0..fixture.steps[step].observations.len()).map(move |i| (step, i)))
        .map(|(step, i)| capture(&fixture, step, i))
        .collect::<Vec<_>>();
    let head = Signature {
        signature: initial.last().unwrap().transaction.signature.clone(),
        slot: 630,
    };
    let advance = |address: &str, old: Option<String>, head: Signature, verified_through: u64| {
        CheckpointUpdate {
            address: address.to_owned(),
            expected: old,
            next: Some(head),
            verified_through: Some(verified_through),
            rpc_success: Some(Utc::now()),
            recovering: false,
        }
    };
    store
        .commit_batch(
            &id,
            &initial,
            Some(advance(&first, None, head.clone(), 631)),
        )
        .await?;
    let partial = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    assert!(!partial.coverage.complete);
    assert!(partial.summary.vault_balance.is_none());
    store
        .commit_batch(
            &id,
            &initial,
            Some(advance(&second, None, head.clone(), 631)),
        )
        .await?;
    let known = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    assert_eq!(known.summary.vault_balance.unwrap().amount_raw, "800000");

    let pending = capture(&fixture, 2, 0);
    store.commit_batch(&id, &[pending], None).await?;
    let pending_revision = store.revision(&id, false).await?;
    store
        .commit_batch(&id, &[capture(&fixture, 2, 0)], None)
        .await?;
    assert_eq!(store.revision(&id, false).await?, pending_revision);

    let final_capture = capture(&fixture, 3, 0);
    let next = Signature {
        signature: final_capture.transaction.signature.clone(),
        slot: 647,
    };
    let conflict = store
        .commit_batch(
            &id,
            &[final_capture],
            Some(advance(&first, None, next.clone(), 663)),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        conflict.downcast_ref::<Conflict>(),
        Some(Conflict::Cursor)
    ));
    assert_eq!(store.revision(&id, false).await?, pending_revision);
    assert_eq!(
        store.checkpoint(&fixture.project, &first).await?.cursor,
        Some(head.signature.clone())
    );

    store
        .commit_batch(
            &id,
            &[capture(&fixture, 3, 0)],
            Some(advance(
                &first,
                Some(head.signature.clone()),
                next.clone(),
                663,
            )),
        )
        .await?;
    let between = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    assert_eq!(
        between.summary.pending_outflow.unwrap().amount_raw,
        "300000"
    );
    assert_eq!(between.summary.vault_balance.unwrap().amount_raw, "800000");
    store
        .commit_batch(
            &id,
            &[capture(&fixture, 3, 0)],
            Some(advance(&second, Some(head.signature.clone()), next, 663)),
        )
        .await?;
    let unmatched = store
        .read_live(&id, false, Window::default(), None, true)
        .await?;
    let missing = unmatched
        .snapshot
        .events
        .iter()
        .find(|event| event.reconciliation == Some(Reconciliation::MissingInvoice))
        .unwrap();
    assert!(unmatched.raw.contains_key(&missing.event_id));
    assert_eq!(
        unmatched.snapshot.summary.vault_balance.unwrap().amount_raw,
        "500000"
    );

    let reconciled_revision = store.revision(&id, false).await?;
    store
        .commit_batch(&id, &[capture(&fixture, 2, 0)], None)
        .await?;
    assert_eq!(store.revision(&id, false).await?, reconciled_revision);
    store
        .register_invoices(&id, &fixture.invoices[1..2])
        .await?;
    let matched = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    assert_eq!(
        matched.summary.finalized_spend.unwrap().amount_raw,
        "1500000"
    );
    assert_eq!(
        matched.summary.unreconciled_outflow.unwrap().amount_raw,
        "0"
    );
    assert!(matched
        .alerts
        .iter()
        .any(|alert| alert.reason_code == "missing_invoice" && alert.auto_cleared));
    use chainproof_indexer::{
        domain::{ProgramUpgradeAuthority, UpgradeAuthorityStatus, VaultVerificationStatus},
        solana::VaultBalanceObservation,
    };
    let observation = |slot: u64, amount: u64| VaultBalanceObservation {
        slot,
        amount,
        observed_at: Utc::now(),
        response_body: serde_json::json!({"testSlot":slot}).to_string(),
    };
    let authority = |slot: u64, status| {
        let mut record = ProgramUpgradeAuthority::unknown(fixture.project.program.clone());
        record.status = status;
        record.observed_slot = Some(slot.to_string());
        record.response_body = Some(serde_json::json!({"authoritySlot":slot}).to_string());
        record
    };
    let before_check = store.revision(&id, false).await?;
    store
        .record_account_evidence(&id, Some(observation(664, 500001)), None)
        .await?;
    assert_eq!(store.revision(&id, false).await?, before_check);
    assert!(store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot
        .vault_verification
        .is_none());

    store
        .record_account_evidence(
            &id,
            Some(observation(631, 800000)),
            Some(authority(631, UpgradeAuthorityStatus::Upgradable)),
        )
        .await?;
    let same_slot = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    assert_eq!(
        same_slot.summary.vault_balance.unwrap().amount_raw,
        "500000"
    );
    let proof = same_slot.vault_verification.unwrap();
    assert_eq!(proof.status, VaultVerificationStatus::Matched);
    assert_eq!(proof.comparison_slot, "631");
    assert_eq!(proof.ledger_balance.unwrap().amount_raw, "800000");
    assert_eq!(proof.response_body, None);
    assert_eq!(
        same_slot.program_upgrade_authority.status,
        UpgradeAuthorityStatus::Upgradable
    );

    for slot in [660, 661] {
        store
            .record_account_evidence(&id, Some(observation(slot, 550000)), None)
            .await?;
    }
    let mismatch = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    let proof = mismatch.vault_verification.unwrap();
    assert_eq!(proof.status, VaultVerificationStatus::NeedsReview);
    assert_eq!(proof.comparison_slot, "661");
    let incidents: Vec<_> = mismatch
        .alerts
        .iter()
        .filter(|alert| alert.reason_code == "vault_balance_mismatch")
        .collect();
    assert_eq!(incidents.len(), 1);
    assert!(!incidents[0].auto_cleared);
    assert_eq!(incidents[0].amount.as_ref().unwrap().amount_raw, "50000");

    store
        .record_account_evidence(
            &id,
            Some(observation(663, 500000)),
            Some(authority(663, UpgradeAuthorityStatus::Immutable)),
        )
        .await?;
    let recovered = store
        .read_live(&id, false, Window::default(), None, true)
        .await?
        .snapshot;
    assert_eq!(
        recovered.program_upgrade_authority.status,
        UpgradeAuthorityStatus::Immutable
    );
    assert_eq!(
        recovered.program_upgrade_authority.response_body.as_deref(),
        Some(r#"{"authoritySlot":663}"#)
    );
    assert!(
        recovered
            .alerts
            .iter()
            .find(|alert| alert.reason_code == "vault_balance_mismatch")
            .unwrap()
            .auto_cleared
    );
    let past = store
        .read_live(&id, false, Window::default(), Some(631), true)
        .await?
        .snapshot;
    assert_eq!(
        past.program_upgrade_authority.status,
        UpgradeAuthorityStatus::Upgradable
    );
    assert_eq!(
        past.vault_verification.unwrap().response_body.as_deref(),
        Some(r#"{"testSlot":631}"#)
    );
    store
        .record_account_evidence(
            &id,
            None,
            Some(authority(664, UpgradeAuthorityStatus::Unknown)),
        )
        .await?;
    let live = store
        .read_live(&id, false, Window::default(), None, false)
        .await?
        .snapshot;
    assert_eq!(
        live.program_upgrade_authority.observed_slot.as_deref(),
        Some("664")
    );
    let pinned = store
        .read_live(&id, false, Window::default(), Some(663), true)
        .await?
        .snapshot;
    assert_eq!(
        pinned.program_upgrade_authority.status,
        UpgradeAuthorityStatus::Immutable
    );
    Ok(())
}

#[tokio::test]
async fn private_replay_evidence_requires_current_auditor_grant() -> anyhow::Result<()> {
    use chainproof_indexer::{
        api::{self, ApiState},
        auth::AuthState,
    };
    use reqwest::{Client, StatusCode};
    use sha2::{Digest, Sha256};
    use uuid::Uuid;

    let Ok(url) = std::env::var("CHAINPROOF_LEDGER_TEST_DATABASE_URL") else {
        eprintln!("set CHAINPROOF_LEDGER_TEST_DATABASE_URL to execute PostgreSQL integration");
        return Ok(());
    };
    let pool = sqlx::postgres::PgPoolOptions::new().connect(&url).await?;
    sqlx::migrate!().run(&pool).await?;
    let store = Store(pool.clone());
    let mut fixture = fixture();
    let id = Uuid::new_v4().to_string();
    let org = format!("replay-org-{id}");
    let project = format!("replay-project-{id}");
    fixture.project.project_id.clone_from(&project);
    fixture.project.public_demo = false;
    for invoice in &mut fixture.invoices {
        invoice.project_id.clone_from(&project);
    }

    let seed = fixture.steps[0].observations[0].signature.clone();
    fixture.project.sources = [&fixture.project.program, &fixture.project.vault_account]
        .into_iter()
        .map(|address| Source {
            address: address.clone(),
            seed_signature: seed.clone(),
        })
        .collect();
    store.import_fixture(&fixture).await?;
    sqlx::query("INSERT INTO organizations(id,name) VALUES ($1,$1)")
        .bind(&org)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO identity_projects(organization_id,project_id) VALUES ($1,$2)")
        .bind(&org)
        .bind(&project)
        .execute(&pool)
        .await?;

    let actor = Uuid::new_v4().to_string();
    let secret = Uuid::new_v4().to_string();
    let viewer_grant = Uuid::new_v4().to_string();
    let auditor_grant = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO users(id) VALUES ($1)")
        .bind(&actor)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO organization_memberships(organization_id,user_id) VALUES ($1,$2)")
        .bind(&org)
        .bind(&actor)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO sessions(session_hash,user_id) VALUES ($1,$2)")
        .bind(format!("{:x}", Sha256::digest(secret.as_bytes())))
        .bind(&actor)
        .execute(&pool)
        .await?;
    let grant = |id: &str, role: &str| {
        sqlx::query(
            "INSERT INTO role_grants(id,organization_id,user_id,project_id,role,reason)
                     VALUES ($1,$2,$3,$4,$5,'private replay integration')",
        )
        .bind(id.to_owned())
        .bind(&org)
        .bind(&actor)
        .bind(&project)
        .bind(role.to_owned())
    };
    grant(&viewer_grant, "viewer").execute(&pool).await?;

    let router = api::router(ApiState {
        store,
        auth: AuthState::from_env(pool.clone())?,
        rpc: None,
        live_project_ids: Default::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let _server = tokio::spawn(async move { axum::serve(listener, router).await });
    let client = Client::new();
    let cookie = format!("chainproof_session={secret}; __Host-chainproof_session={secret}");
    let public = format!("{base}/api/projects/{project}");
    let scoped = format!("{base}/api/organizations/{org}/projects/{project}");
    let evidence = format!(
        "{scoped}/evidence?mode=replay&scenarioId={}&replayStep=2",
        fixture.scenario_id
    );
    assert_eq!(
        client
            .get(format!("{public}/snapshot"))
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        client.get(&evidence).send().await?.status(),
        StatusCode::UNAUTHORIZED
    );
    let snapshot: serde_json::Value = client
        .get(format!("{scoped}/snapshot"))
        .header("Cookie", &cookie)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(snapshot["mode"], "replay");
    assert_eq!(
        client
            .get(&evidence)
            .header("Cookie", &cookie)
            .send()
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );

    grant(&auditor_grant, "auditor").execute(&pool).await?;
    let bundle: serde_json::Value = client
        .get(&evidence)
        .header("Cookie", &cookie)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(bundle["projectId"], project);
    assert_eq!(bundle["replayStep"], 2);
    assert_eq!(bundle["summary"]["pendingOutflow"]["amountRaw"], "300000");
    assert!(bundle["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["rawTransaction"].is_object()));
    let outside = format!("{base}/api/organizations/outside-{id}/projects/{project}/evidence?mode=replay&replayStep=2");
    assert_eq!(
        client
            .get(outside)
            .header("Cookie", &cookie)
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );

    sqlx::query("UPDATE role_grants SET revoked_at=clock_timestamp() WHERE id=$1")
        .bind(&auditor_grant)
        .execute(&pool)
        .await?;
    assert_eq!(
        client
            .get(&evidence)
            .header("Cookie", &cookie)
            .send()
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    Ok(())
}

#[test]
fn recorded_local_validator_transactions_replay() {
    let fixture: Fixture = serde_json::from_str(include_str!(
        "../../../demo/fixtures/busan-localnet-rpc.json"
    ))
    .unwrap();
    fixture.validate().unwrap();
    assert_eq!(fixture.provenance, Provenance::LocalnetRpc);
    let pending = fixture
        .view(Some(2), None, Window::default())
        .unwrap()
        .snapshot;
    assert_eq!(pending.summary.vault_balance.unwrap().amount_raw, "800000");
    assert_eq!(
        pending.summary.pending_outflow.unwrap().amount_raw,
        "300000"
    );
    let final_view = fixture.view(Some(4), None, Window::default()).unwrap();
    assert_eq!(
        final_view
            .snapshot
            .summary
            .vault_balance
            .unwrap()
            .amount_raw,
        "500000"
    );
    assert_eq!(
        final_view
            .snapshot
            .summary
            .finalized_spend
            .unwrap()
            .amount_raw,
        "1500000"
    );
    let denied = final_view
        .snapshot
        .events
        .iter()
        .find(|event| event.reason_code.as_deref() == Some("category_cap_exceeded"))
        .unwrap();
    assert_eq!(denied.finality, Some(Finality::Finalized));
    assert_eq!(
        final_view.raw[&denied.event_id]["result"]["meta"]["err"]["InstructionError"][1]["Custom"],
        6012
    );
}

#[test]
fn finalized_devnet_replay_flags_reused_invoice_and_links_auditor_cancellation() {
    let fixture: Fixture =
        serde_json::from_str(include_str!("../../../demo/fixtures/busan-devnet-rpc.json")).unwrap();
    let fixture = fixture.with_devnet_judge_steps().unwrap().unwrap();
    let data = fixture
        .view(None, None, Window::default())
        .unwrap()
        .snapshot;
    let duplicates: Vec<_> = data
        .alerts
        .iter()
        .filter(|alert| alert.reason_code == "invoice_hash_reused")
        .collect();
    assert!(
        !duplicates.is_empty(),
        "different payment approvals reuse the metering document"
    );
    assert!(duplicates.iter().all(|alert| !alert.auto_cleared));
    let waiting = data
        .alerts
        .iter()
        .find(|alert| {
            alert.reason_code == "execution_wait" && alert.cancellation_transaction.is_some()
        })
        .expect("waiting alert closed by a finalized cancellation");
    assert!(waiting.auto_cleared);
    let signature = &waiting.cancellation_transaction.as_ref().unwrap().signature;
    assert!(data
        .events
        .iter()
        .any(|event| event.kind == Kind::Cancellation
            && event
                .transaction
                .as_ref()
                .is_some_and(|transaction| &transaction.signature == signature)));
}
