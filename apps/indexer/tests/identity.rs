use std::time::Duration;

use anyhow::Result;
use base64::{engine::general_purpose::STANDARD, Engine};
use chainproof_indexer::{
    api::{self, ApiState},
    auth::{self, AuthState},
    replay::{Fixture, DEMO_FIXTURE},
    store::Store,
};
use ed25519_dalek::{Signer, SigningKey};
use reqwest::{Client, Response, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

const ORIGIN: &str = "http://127.0.0.1:3000";

struct Session {
    secret: String,
    user_id: String,
}

async fn local_session(pool: &PgPool, org: &str, project: &str, role: &str) -> Result<Session> {
    let user_id = Uuid::new_v4().to_string();
    let secret = Uuid::new_v4().to_string();
    let session_hash = hash(&secret);
    sqlx::query("INSERT INTO users(id) VALUES ($1)")
        .bind(&user_id)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO organization_memberships(organization_id,user_id) VALUES ($1,$2)")
        .bind(org)
        .bind(&user_id)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO sessions(session_hash,user_id) VALUES ($1,$2)")
        .bind(session_hash)
        .bind(&user_id)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO role_grants(id,organization_id,user_id,project_id,role,reason)
         VALUES ($1,$2,$3,$4,$5,'integration test')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(org)
    .bind(&user_id)
    .bind((role != "org_admin").then_some(project))
    .bind(role)
    .execute(pool)
    .await?;
    Ok(Session { secret, user_id })
}

fn hash(input: &str) -> String {
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

fn authenticated(
    client: &Client,
    method: reqwest::Method,
    url: &str,
    session: &Session,
) -> reqwest::RequestBuilder {
    client
        .request(method, url)
        .header("cookie", format!("chainproof_session={}", session.secret))
        .header(
            "x-csrf-token",
            hash(&format!("chainproof-csrf:{}", session.secret)),
        )
        .header("origin", ORIGIN)
}

async fn expect(response: Response, status: StatusCode) -> Result<Response> {
    if response.status() != status {
        anyhow::bail!(
            "expected {status}, received {}: {}",
            response.status(),
            response.text().await?
        );
    }
    Ok(response)
}

#[tokio::test]
async fn org_isolation_wallet_nonce_permission_changes_and_revocation() -> Result<()> {
    let Ok(database_url) = std::env::var("CHAINPROOF_TEST_DATABASE_URL") else {
        eprintln!(
            "Set CHAINPROOF_TEST_DATABASE_URL to run the PostgreSQL identity integration test"
        );
        return Ok(());
    };
    let pool = PgPool::connect(&database_url).await?;
    sqlx::migrate!().run(&pool).await?;
    let store = Store(pool.clone());
    let fixture: Fixture = serde_json::from_str(DEMO_FIXTURE)?;
    let tag = Uuid::new_v4().simple().to_string();
    let org_a = format!("a-{tag}");
    let org_b = format!("b-{tag}");
    let project_a = format!("a-project-{tag}");
    let project_b = format!("b-project-{tag}");
    for (org, project) in [(&org_a, &project_a), (&org_b, &project_b)] {
        sqlx::query("INSERT INTO organizations (id,name) VALUES ($1,$1)")
            .bind(org)
            .execute(&pool)
            .await?;
        let mut config = fixture.project.clone();
        config.public_demo = false;
        config.project_id.clone_from(project);
        store.register_project(&config).await?;
        sqlx::query("INSERT INTO identity_projects (organization_id,project_id) VALUES ($1,$2)")
            .bind(org)
            .bind(project)
            .execute(&pool)
            .await?;
    }

    let operator = local_session(&pool, &org_a, &project_a, "requester").await?;
    let first_admin = local_session(&pool, &org_a, &project_a, "org_admin").await?;
    let second_admin = local_session(&pool, &org_a, &project_a, "org_admin").await?;
    std::env::set_var("CHAINPROOF_ORIGIN", ORIGIN);
    let auth = AuthState::from_env(pool.clone())?;
    let app = api::router(ApiState {
        store,
        auth: auth.clone(),
        rpc: None,
        live_project_ids: Default::default(),
    })
    .merge(auth::router(auth));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let _server = tokio::spawn(async move { axum::serve(listener, app).await });
    let client = Client::new();
    let get = reqwest::Method::GET;
    let post = reqwest::Method::POST;
    let scoped = format!("{base}/api/organizations/{org_a}/projects/{project_a}");
    let outside = format!("{base}/api/organizations/{org_b}/projects/{project_b}");

    expect(
        client
            .get(format!("{scoped}/snapshot?mode=live"))
            .send()
            .await?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    expect(
        authenticated(
            &client,
            get.clone(),
            &format!("{scoped}/snapshot?mode=live"),
            &operator,
        )
        .send()
        .await?,
        StatusCode::OK,
    )
    .await?;
    for suffix in ["snapshot", "events/unknown", "stream", "evidence"] {
        expect(
            authenticated(
                &client,
                get.clone(),
                &format!("{outside}/{suffix}"),
                &operator,
            )
            .send()
            .await?,
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    expect(
        client
            .get(format!("{base}/api/projects/{project_a}/stream"))
            .send()
            .await?,
        StatusCode::NOT_FOUND,
    )
    .await?;

    let key = SigningKey::from_bytes(&[17u8; 32]);
    let address = bs58::encode(key.verifying_key().as_bytes()).into_string();
    let challenge_url = format!("{base}/api/wallets/challenge");
    let challenge_request = json!({"orgId":org_a,"address":address});
    expect(
        client
            .post(&challenge_url)
            .header("cookie", format!("chainproof_session={}", operator.secret))
            .json(&challenge_request)
            .send()
            .await?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    let challenge: Value = expect(
        authenticated(&client, post.clone(), &challenge_url, &operator)
            .json(&challenge_request)
            .send()
            .await?,
        StatusCode::OK,
    )
    .await?
    .json()
    .await?;
    let signed = key.sign(challenge["message"].as_str().unwrap().as_bytes());
    let link = json!({"orgId":org_a,"challengeId":challenge["challengeId"],"signature":STANDARD.encode(signed.to_bytes())});
    let link_url = format!("{base}/api/wallets/link");
    for status in [StatusCode::OK, StatusCode::FORBIDDEN] {
        expect(
            authenticated(&client, post.clone(), &link_url, &operator)
                .json(&link)
                .send()
                .await?,
            status,
        )
        .await?;
    }

    let token: Value = expect(
        authenticated(
            &client,
            post.clone(),
            &format!("{scoped}/service-tokens"),
            &operator,
        )
        .send()
        .await?,
        StatusCode::OK,
    )
    .await?
    .json()
    .await?;
    let token = token["token"].as_str().unwrap();
    let cli = format!("{scoped}/control-attempts");
    let cli_input = json!({"requestId":Uuid::new_v4(),"approvalId":"test","reasonCode":"predicted","observedAt":"2026-11-24T10:00:00Z"});
    let mut sse = expect(
        authenticated(&client, get.clone(), &format!("{scoped}/stream"), &operator)
            .send()
            .await?,
        StatusCode::OK,
    )
    .await?;
    let first_chunk = tokio::time::timeout(Duration::from_secs(5), sse.chunk())
        .await??
        .unwrap();
    assert!(String::from_utf8_lossy(&first_chunk).contains("event: revision"));

    let changes = format!("{base}/api/organizations/{org_a}/changes");
    let request_id = Uuid::new_v4().to_string();
    let own_grant = json!({"requestId":Uuid::new_v4(),"reason":"policy regression check","change":{
        "kind":"grantRole","userId":first_admin.user_id,"role":"approver","projectId":project_a,
    }});
    expect(
        authenticated(&client, post.clone(), &changes, &first_admin)
            .json(&own_grant)
            .send()
            .await?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    let removal = json!({"requestId":request_id,"reason":"demo role revocation","change":{
        "kind":"organizationMembership","userId":operator.user_id,"active":false,
    }});
    expect(
        authenticated(&client, post.clone(), &changes, &first_admin)
            .json(&removal)
            .send()
            .await?,
        StatusCode::ACCEPTED,
    )
    .await?;
    let approval = format!("{changes}/{request_id}/approve");
    expect(
        authenticated(&client, post.clone(), &approval, &first_admin)
            .send()
            .await?,
        StatusCode::FORBIDDEN,
    )
    .await?;
    expect(
        authenticated(&client, post.clone(), &approval, &second_admin)
            .send()
            .await?,
        StatusCode::OK,
    )
    .await?;
    expect(
        authenticated(
            &client,
            get.clone(),
            &format!("{scoped}/snapshot?mode=live"),
            &operator,
        )
        .send()
        .await?,
        StatusCode::NOT_FOUND,
    )
    .await?;
    expect(
        client
            .post(cli)
            .bearer_auth(token)
            .json(&cli_input)
            .send()
            .await?,
        StatusCode::NOT_FOUND,
    )
    .await?;
    let closed = tokio::time::timeout(Duration::from_secs(6), sse.chunk()).await??;
    assert!(
        closed.is_none(),
        "protected SSE must close after permission revocation"
    );

    expect(
        authenticated(&client, post, &format!("{base}/auth/logout"), &second_admin)
            .send()
            .await?,
        StatusCode::NO_CONTENT,
    )
    .await?;
    expect(
        authenticated(&client, get, &format!("{base}/api/session"), &second_admin)
            .send()
            .await?,
        StatusCode::UNAUTHORIZED,
    )
    .await?;
    Ok(())
}
