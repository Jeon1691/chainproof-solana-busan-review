use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::Result;
use axum::{extract::State, response::IntoResponse, routing::post, Json, Router};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chainproof_indexer::{
    auth::{self, AuthState},
    config::Project,
    replay::{Fixture, DEMO_FIXTURE},
    store::Store,
};
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::{Client, Method, StatusCode};
use rwa_control_client::{
    accounts::{Project as ChainProject, PROJECT_DISCRIMINATOR},
    types::SpendCategory,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use solana_address::Address;
use sqlx::PgPool;
use uuid::Uuid;

const ORIGIN: &str = "http://127.0.0.1:3000";

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn hash(input: &str) -> String {
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

struct Session {
    user: String,
    secret: String,
}

impl Session {
    async fn new(pool: &PgPool, org: &str) -> Result<Self> {
        let session = Self {
            user: id(),
            secret: id(),
        };
        sqlx::query("INSERT INTO users(id) VALUES ($1)")
            .bind(&session.user)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO organization_memberships(organization_id,user_id) VALUES ($1,$2)")
            .bind(org)
            .bind(&session.user)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO sessions(session_hash,user_id) VALUES ($1,$2)")
            .bind(hash(&session.secret))
            .bind(&session.user)
            .execute(pool)
            .await?;
        Ok(session)
    }

    fn request(&self, client: &Client, method: Method, path: &str) -> reqwest::RequestBuilder {
        client
            .request(method, path)
            .header("cookie", format!("chainproof_session={}", self.secret))
            .header(
                "x-csrf-token",
                hash(&format!("chainproof-csrf:{}", self.secret)),
            )
            .header("origin", ORIGIN)
    }
}

async fn grant(
    pool: &PgPool,
    org: &str,
    user: &Session,
    project: Option<&str>,
    role: &str,
) -> Result<String> {
    let grant_id = id();
    sqlx::query("INSERT INTO role_grants(id,organization_id,user_id,project_id,role,reason) VALUES ($1,$2,$3,$4,$5,'follow-up integration')")
        .bind(&grant_id).bind(org).bind(&user.user).bind(project).bind(role).execute(pool).await?;
    Ok(grant_id)
}

async fn temporary_grant(
    pool: &PgPool,
    org: &str,
    project: Option<&str>,
    user: Option<&Session>,
    team: Option<&str>,
    role: &str,
    (starts_at, ends_at, revoked_at): (DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>),
) -> Result<String> {
    let grant_id = id();
    sqlx::query(
        "INSERT INTO role_grants(id,organization_id,user_id,team_id,project_id,role,starts_at,ends_at,
            revoked_at,recorded_at,reason)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$7,'temporary integration grant')",
    )
    .bind(&grant_id)
    .bind(org)
    .bind(user.map(|session| &session.user))
    .bind(team)
    .bind(project)
    .bind(role)
    .bind(starts_at)
    .bind(ends_at)
    .bind(revoked_at)
    .execute(pool)
    .await?;
    Ok(grant_id)
}

fn chain_project(config: &Project, requester: Address) -> Result<ChainProject> {
    Ok(ChainProject {
        discriminator: PROJECT_DISCRIMINATOR,
        project_id: [1; 32],
        initializer: requester,
        requester,
        approver: Address::new_from_array([2; 32]),
        executor: Address::new_from_array([3; 32]),
        auditor: Address::new_from_array([4; 32]),
        rwa_mint: config.rwa_mint.parse()?,
        payment_mint: config.payment_mint.parse()?,
        vault: config.vault_account.parse()?,
        token_program: "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA".parse()?,
        mint_authority: Address::new_from_array([5; 32]),
        vault_authority: Address::new_from_array([6; 32]),
        rwa_decimals: config.rwa_decimals,
        payment_decimals: config.payment_decimals,
        project_cap: config.spend_cap,
        project_used: 0,
        categories: [
            SpendCategory {
                recipient: config.categories[0].recipients[0].parse()?,
                cap: config.categories[0].cap,
                used: 0,
            },
            SpendCategory {
                recipient: config.categories[1].recipients[0].parse()?,
                cap: config.categories[1].cap,
                used: 0,
            },
        ],
        delay_slots: config.payment_delay_slots,
        approval_epoch: 0,
        governance_epoch: 0,
        bump: 255,
    })
}

#[derive(Clone)]
struct TestRpc {
    state: Arc<Mutex<(u64, ChainProject)>>,
    program: String,
    project_account: String,
}

async fn rpc(State(rpc): State<TestRpc>, Json(request): Json<Value>) -> Json<Value> {
    assert_eq!(request["method"], "getAccountInfo");
    assert_eq!(request["params"][0], rpc.project_account);
    assert_eq!(request["params"][1]["commitment"], "finalized");
    assert!(request["params"][1]["minContextSlot"].as_u64().unwrap() >= 100);
    let state = rpc.state.lock().unwrap();
    Json(
        json!({"jsonrpc":"2.0","id":1,"result":{"context":{"slot":state.0},
        "value":{"owner":rpc.program,"executable":false,"data":[STANDARD.encode(borsh::to_vec(&state.1).unwrap()),"base64"]}}}),
    )
}

#[tokio::test]
async fn permission_loss_opens_only_the_affected_followup_and_finalized_rpc_resolves_it(
) -> Result<()> {
    let Ok(url) = std::env::var("CHAINPROOF_LEDGER_TEST_DATABASE_URL") else {
        return Ok(());
    };
    let pool = PgPool::connect(&url).await?;
    sqlx::migrate!().run(&pool).await?;
    let org = id();
    sqlx::query("INSERT INTO organizations(id,name) VALUES ($1,$1)")
        .bind(&org)
        .execute(&pool)
        .await?;
    let fixture: Fixture = serde_json::from_str(DEMO_FIXTURE)?;
    let mut project = fixture.project;
    project.cluster = "localnet".into();
    project.public_demo = false;
    project.project_id = id();
    let mut other = project.clone();
    other.project_id = id();
    for config in [&project, &other] {
        Store(pool.clone()).register_project(config).await?;
        sqlx::query("INSERT INTO identity_projects(organization_id,project_id) VALUES ($1,$2)")
            .bind(&org)
            .bind(&config.project_id)
            .execute(&pool)
            .await?;
    }
    sqlx::query("INSERT INTO sync_state(project_id,cluster,source_address,verified_through_slot) VALUES ($1,$2,$3,100)")
        .bind(&project.project_id).bind(&project.cluster).bind(&project.program).execute(&pool).await?;

    let requester = Session::new(&pool, &org).await?;
    let auditor = Session::new(&pool, &org).await?;
    let admin = Session::new(&pool, &org).await?;
    let approver = Session::new(&pool, &org).await?;
    let old_wallet = Address::new_from_array([7; 32]);
    let new_wallet = Address::new_from_array([8; 32]);
    sqlx::query("INSERT INTO user_wallets(organization_id,address,user_id) VALUES ($1,$2,$3)")
        .bind(&org)
        .bind(old_wallet.to_string())
        .bind(&requester.user)
        .execute(&pool)
        .await?;
    let duplicate = grant(
        &pool,
        &org,
        &requester,
        Some(&project.project_id),
        "requester",
    )
    .await?;
    let last = grant(
        &pool,
        &org,
        &requester,
        Some(&project.project_id),
        "requester",
    )
    .await?;
    let sibling_grant = grant(
        &pool,
        &org,
        &requester,
        Some(&other.project_id),
        "requester",
    )
    .await?;
    grant(&pool, &org, &auditor, Some(&project.project_id), "auditor").await?;
    grant(&pool, &org, &auditor, Some(&other.project_id), "auditor").await?;
    grant(&pool, &org, &admin, None, "org_admin").await?;
    grant(&pool, &org, &approver, None, "org_admin").await?;

    let rpc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let rpc_state = TestRpc {
        state: Arc::new(Mutex::new((99, chain_project(&project, old_wallet)?))),
        program: project.program.clone(),
        project_account: project.project_account.clone(),
    };
    std::env::set_var("CHAINPROOF_ORIGIN", ORIGIN);
    std::env::set_var(
        "SOLANA_RPC_URL",
        format!("http://{}", rpc_listener.local_addr()?),
    );
    let mock = Router::new()
        .route("/", post(rpc))
        .with_state(rpc_state.clone());
    let _rpc = tokio::spawn(async move { axum::serve(rpc_listener, mock).await });
    let auth = AuthState::from_env(pool.clone())?;
    let router = auth::router(auth.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}/api/organizations/{org}", listener.local_addr()?);
    let _api = tokio::spawn(async move { axum::serve(listener, router).await });
    let client = Client::new();
    let followups = format!("{base}/projects/{}/role-followups", project.project_id);
    let other_list = format!("{base}/projects/{}/role-followups", other.project_id);

    for (role_grant, expected) in [(duplicate, false), (last, true)] {
        let change = id();
        let response = admin.request(&client, Method::POST, &format!("{base}/changes"))
            .json(&json!({"requestId":change,"reason":"test revocation","change":{"kind":"revokeRole","grantId":role_grant}}))
            .send().await?;
        assert_eq!(
            response.status(),
            StatusCode::ACCEPTED,
            "{}",
            response.text().await?
        );
        approver
            .request(
                &client,
                Method::POST,
                &format!("{base}/changes/{change}/approve"),
            )
            .send()
            .await?
            .error_for_status()?;
        let pending: bool = sqlx::query_scalar(
            "SELECT (details->>'onchainActionPending')::boolean FROM auth_audit
             WHERE organization_id=$1 AND action='permission.apply' AND subject_id=$2",
        )
        .bind(&org)
        .bind(&change)
        .fetch_one(&pool)
        .await?;
        assert_eq!(pending, expected);
    }
    let items: Value = auditor
        .request(&client, Method::GET, &followups)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(items["followups"].as_array().unwrap().len(), 1);
    assert_eq!(items["followups"][0]["status"], "pending_verification");
    assert_eq!(items["followups"][0]["wallet"], old_wallet.to_string());
    assert!(items["followups"][0].get("expiredGrantId").is_none());
    let other_items: Value = auditor
        .request(&client, Method::GET, &other_list)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(other_items["followups"], json!([]));
    let followup_id = items["followups"][0]["followupId"].as_str().unwrap();
    let verify = format!("{followups}/{followup_id}/verify");

    assert_eq!(
        requester
            .request(&client, Method::GET, &followups)
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    let unprotected = client
        .post(&verify)
        .header("cookie", format!("chainproof_session={}", auditor.secret))
        .send()
        .await?;
    assert_eq!(unprotected.status(), StatusCode::FORBIDDEN);
    let obscured = format!("{other_list}/{followup_id}/verify");
    assert_eq!(
        auditor
            .request(&client, Method::POST, &obscured)
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        auditor
            .request(&client, Method::POST, &verify)
            .send()
            .await?
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    rpc_state.state.lock().unwrap().0 = 100;
    let still_active: Value = auditor
        .request(&client, Method::POST, &verify)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(still_active["status"], "rotation_required");
    assert_eq!(still_active["finalizedSlot"], "100");
    assert_eq!(still_active["observedWallet"], old_wallet.to_string());

    *rpc_state.state.lock().unwrap() = (101, chain_project(&project, new_wallet)?);
    let resolved: Value = auditor
        .request(&client, Method::POST, &verify)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(resolved["status"], "resolved");
    assert_eq!(resolved["finalizedSlot"], "101");
    assert_eq!(resolved["observedWallet"], new_wallet.to_string());
    assert!(resolved["resolvedAt"].is_string());
    let again: Value = auditor
        .request(&client, Method::POST, &verify)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(again, resolved);

    // Expiration denies authorization before any sweep. Unlinking must record the loss while
    // the old wallet's link is still available to the expiry worker.
    let requester_wallet = old_wallet.to_string();
    let (connected_at, expired_at): (DateTime<Utc>, DateTime<Utc>) = sqlx::query_as(
        "UPDATE user_wallets SET connected_at=clock_timestamp() - interval '2 hours'
         WHERE organization_id=$1 AND user_id=$2
         RETURNING connected_at, connected_at + interval '1 hour'",
    )
    .bind(&org)
    .bind(&requester.user)
    .fetch_one(&pool)
    .await?;
    let expired_grant = temporary_grant(
        &pool,
        &org,
        Some(&project.project_id),
        Some(&requester),
        None,
        "requester",
        (connected_at, expired_at, None),
    )
    .await?;
    assert_eq!(
        requester
            .request(&client, Method::GET, &followups)
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    let (prefix, _) = base.split_once("/api/organizations/").unwrap();
    requester
        .request(
            &client,
            Method::POST,
            &format!("{prefix}/api/wallets/unlink"),
        )
        .json(&json!({"orgId": org, "address": requester_wallet}))
        .send()
        .await?
        .error_for_status()?;
    let entries: Value = auditor
        .request(&client, Method::GET, &followups)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let expiry = &entries["followups"][0];
    assert_eq!(expiry["permissionChangeId"], Value::Null);
    assert_eq!(expiry["expiredGrantId"], expired_grant);
    assert_eq!(expiry["expiredAt"], json!(expired_at));
    assert_eq!(expiry["status"], "pending_verification");
    assert_eq!(expiry["wallet"], requester_wallet);
    let expiry_id = expiry["followupId"].as_str().unwrap();
    let expiry_verify = format!("{followups}/{expiry_id}/verify");
    *rpc_state.state.lock().unwrap() = (102, chain_project(&project, old_wallet)?);
    let rotation: Value = auditor
        .request(&client, Method::POST, &expiry_verify)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(rotation["status"], "rotation_required");
    *rpc_state.state.lock().unwrap() = (103, chain_project(&project, new_wallet)?);
    let resolution: Value = auditor
        .request(&client, Method::POST, &expiry_verify)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(resolution["expiredGrantId"], expired_grant);
    assert_eq!(resolution["status"], "resolved");

    // A request checked before a competing revocation must check again after acquiring the
    // organization's transaction lock. The lock holder writes the same grant row as revokeRole.
    let call = requester
        .request(&client, Method::POST, &other_list)
        .build()?;
    assert!(auth
        .authorize_project(call.headers(), &org, &other.project_id, "request")
        .await
        .is_ok());
    let mut revoking = pool.begin().await?;
    sqlx::query("SELECT id FROM organizations WHERE id=$1 FOR UPDATE")
        .bind(&org)
        .fetch_one(&mut *revoking)
        .await?;
    sqlx::query("UPDATE role_grants SET revoked_at=clock_timestamp() WHERE id=$1")
        .bind(&sibling_grant)
        .execute(&mut *revoking)
        .await?;
    let mut writing = pool.begin().await?;
    let mut recheck = std::pin::pin!(auth.authorize_project_write(
        &mut writing,
        call.headers(),
        &org,
        &other.project_id,
        "request",
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut recheck)
            .await
            .is_err()
    );
    revoking.commit().await?;
    let result = tokio::time::timeout(Duration::from_secs(3), &mut recheck).await?;
    assert_eq!(
        result
            .err()
            .expect("authorization is revoked")
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    Ok(())
}

#[tokio::test]
async fn concurrent_sweeps_track_exact_role_loss_and_preserve_grant_overlap() -> Result<()> {
    let Ok(url) = std::env::var("CHAINPROOF_LEDGER_TEST_DATABASE_URL") else {
        return Ok(());
    };
    let pool = PgPool::connect(&url).await?;
    sqlx::migrate!().run(&pool).await?;
    let org = id();
    let other_org = id();
    for org in [&org, &other_org] {
        sqlx::query("INSERT INTO organizations(id,name) VALUES ($1,$1)")
            .bind(org)
            .execute(&pool)
            .await?;
    }
    let fixture: Fixture = serde_json::from_str(DEMO_FIXTURE)?;
    let mut project = fixture.project;
    project.project_id = id();
    let mut sibling = project.clone();
    sibling.project_id = id();
    let mut tenant = project.clone();
    tenant.project_id = id();
    for (org, project) in [(&org, &project), (&org, &sibling), (&other_org, &tenant)] {
        Store(pool.clone()).register_project(project).await?;
        sqlx::query("INSERT INTO identity_projects (organization_id,project_id) VALUES ($1,$2)")
            .bind(org)
            .bind(&project.project_id)
            .execute(&pool)
            .await?;
    }
    let direct = Session::new(&pool, &org).await?;
    let successor = Session::new(&pool, &org).await?;
    let late_link = Session::new(&pool, &org).await?;
    let foreign = Session::new(&pool, &other_org).await?;
    let at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp() - interval '1 hour'")
        .fetch_one(&pool)
        .await?;
    let starts = at - TimeDelta::hours(1);
    let first = at - TimeDelta::microseconds(1);
    let team = id();
    sqlx::query("INSERT INTO teams(organization_id,id,name) VALUES ($1,$2,$2)")
        .bind(&org)
        .bind(&team)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO project_teams(organization_id,project_id,team_id) VALUES ($1,$2,$3)")
        .bind(&org)
        .bind(&project.project_id)
        .bind(&team)
        .execute(&pool)
        .await?;
    for member in [&direct, &successor, &late_link] {
        sqlx::query(
            "INSERT INTO team_memberships(organization_id,team_id,user_id) VALUES ($1,$2,$3)",
        )
        .bind(&org)
        .bind(&team)
        .bind(&member.user)
        .execute(&pool)
        .await?;
    }
    let wallet = Address::new_from_array([9; 32]).to_string();
    for (org, user, address, connected_at) in [
        (&org, &direct, wallet.clone(), starts),
        (
            &org,
            &successor,
            Address::new_from_array([10; 32]).to_string(),
            starts,
        ),
        (
            &org,
            &late_link,
            Address::new_from_array([11; 32]).to_string(),
            at + TimeDelta::microseconds(1),
        ),
        (&other_org, &foreign, wallet.clone(), starts),
    ] {
        sqlx::query("INSERT INTO user_wallets(organization_id,address,user_id,connected_at) VALUES ($1,$2,$3,$4)")
            .bind(org).bind(address).bind(&user.user).bind(connected_at).execute(&pool).await?;
    }
    let mut expiring = Vec::new();
    for (user, team, role, project, ends) in [
        (
            Some(&direct),
            None,
            "executor",
            Some(&project.project_id),
            first,
        ),
        (
            Some(&direct),
            None,
            "executor",
            Some(&project.project_id),
            at,
        ),
        (
            None,
            Some(team.as_str()),
            "executor",
            Some(&project.project_id),
            at,
        ),
        (Some(&direct), None, "org_admin", None, at),
    ] {
        expiring.push(
            temporary_grant(
                &pool,
                &org,
                project.map(String::as_str),
                user,
                team,
                role,
                (starts, ends, None),
            )
            .await?,
        );
    }
    temporary_grant(
        &pool,
        &org,
        Some(&project.project_id),
        Some(&successor),
        None,
        "executor",
        (at, Utc::now() + TimeDelta::hours(1), None),
    )
    .await?;
    temporary_grant(
        &pool,
        &org,
        Some(&project.project_id),
        Some(&direct),
        None,
        "auditor",
        (starts, at, Some(first)),
    )
    .await?;
    grant(&pool, &org, &direct, Some(&sibling.project_id), "executor").await?;
    grant(
        &pool,
        &other_org,
        &foreign,
        Some(&tenant.project_id),
        "executor",
    )
    .await?;

    let auth = AuthState::from_env(pool.clone())?;
    let (left, right) = tokio::join!(auth.sweep_role_expiries(), auth.sweep_role_expiries());
    left.expect("first expiry sweep succeeds");
    right.expect("second expiry sweep succeeds");
    auth.sweep_role_expiries()
        .await
        .expect("expiry sweep is retryable");
    type ExpiryRecord = (String, String, String, DateTime<Utc>, Option<String>);
    let followups: Vec<ExpiryRecord> = sqlx::query_as(
        "SELECT project_id,user_id,wallet,expired_at,permission_change_id
         FROM onchain_role_followups WHERE organization_id IN ($1,$2)",
    )
    .bind(&org)
    .bind(&other_org)
    .fetch_all(&pool)
    .await?;
    assert_eq!(
        followups,
        vec![(project.project_id, direct.user, wallet, at, None)]
    );
    let audits: Vec<(String, String, DateTime<Utc>, bool)> = sqlx::query_as(
        "SELECT subject_id,actor_id,occurred_at,(details->>'onchainActionPending')::boolean
         FROM auth_audit WHERE organization_id=$1 AND action='permission.expire' ORDER BY id",
    )
    .bind(&org)
    .fetch_all(&pool)
    .await?;
    assert_eq!(audits.len(), expiring.len());
    assert_eq!(
        audits[0],
        (
            expiring[0].clone(),
            "system:role-expiry".into(),
            first,
            false
        )
    );
    for (grant_id, actor, occurred_at, _) in &audits[1..] {
        assert!(expiring[1..].contains(grant_id));
        assert_eq!(actor, "system:role-expiry");
        assert_eq!(*occurred_at, at);
    }
    assert_eq!(audits.iter().filter(|row| row.3).count(), 1);
    let approval_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM permission_changes WHERE organization_id IN ($1,$2)",
    )
    .bind(&org)
    .bind(&other_org)
    .fetch_one(&pool)
    .await?;
    assert_eq!(approval_count, 0);
    Ok(())
}
