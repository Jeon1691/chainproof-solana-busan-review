use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap},
    response::IntoResponse,
    Json,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{DateTime, Utc};
use rwa_control_client::accounts::{Project as ChainProject, PROJECT_DISCRIMINATOR};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as DbJson, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::config::Project;

use super::{audit, resolve_roles_at, valid_id, AuthError, AuthState};

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(super) enum WalletRole {
    Requester,
    Approver,
    Executor,
    Auditor,
}

impl WalletRole {
    pub(super) fn parse(role: &str) -> Option<Self> {
        match role {
            "requester" => Some(Self::Requester),
            "approver" => Some(Self::Approver),
            "executor" => Some(Self::Executor),
            "auditor" => Some(Self::Auditor),
            _ => None,
        }
    }

    fn address(self, project: &ChainProject) -> String {
        match self {
            Self::Requester => project.requester,
            Self::Approver => project.approver,
            Self::Executor => project.executor,
            Self::Auditor => project.auditor,
        }
        .to_string()
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
enum FollowupStatus {
    PendingVerification,
    RotationRequired,
    Resolved,
}

#[derive(Clone, Debug, Serialize, ToSchema, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub(super) struct RoleFollowup {
    followup_id: String,
    permission_change_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expired_grant_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expired_at: Option<DateTime<Utc>>,
    user_id: String,
    role: WalletRole,
    wallet: String,
    status: FollowupStatus,
    opened_at: DateTime<Utc>,
    checked_at: Option<DateTime<Utc>>,
    finalized_slot: Option<String>,
    observed_wallet: Option<String>,
    resolved_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    minimum_slot: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub(super) struct RoleFollowups {
    followups: Vec<RoleFollowup>,
}

#[derive(Default)]
pub(super) struct Affected<'a> {
    pub user: Option<&'a str>,
    pub team: Option<&'a str>,
    pub project: Option<&'a str>,
    pub role: Option<WalletRole>,
}

#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct EffectiveWalletRole {
    project: String,
    user_id: String,
    role: WalletRole,
    wallet: String,
}

pub(super) async fn effective_wallet_roles(
    conn: &mut PgConnection,
    org: &str,
    scope: &Affected<'_>,
    at: DateTime<Utc>,
) -> Result<BTreeSet<EffectiveWalletRole>, AuthError> {
    let wallets: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT p.project_id, m.user_id, w.address
         FROM identity_projects p
         JOIN organization_memberships m ON m.organization_id=p.organization_id AND m.active
         JOIN users u ON u.id=m.user_id AND u.active
         JOIN user_wallets w ON w.organization_id=m.organization_id AND w.user_id=m.user_id
         WHERE p.organization_id=$1 AND w.connected_at <= $5 AND ($2::text IS NULL OR m.user_id=$2)
           AND ($3::text IS NULL OR EXISTS (
             SELECT 1 FROM team_memberships tm WHERE tm.organization_id=p.organization_id
             AND tm.user_id=m.user_id AND tm.team_id=$3 AND tm.active))
           AND ($4::text IS NULL OR p.project_id=$4)",
    )
    .bind(org)
    .bind(scope.user)
    .bind(scope.team)
    .bind(scope.project)
    .bind(at)
    .fetch_all(&mut *conn)
    .await?;
    let mut grouped = BTreeMap::<(String, String), Vec<String>>::new();
    for (project, user, wallet) in wallets {
        grouped.entry((project, user)).or_default().push(wallet);
    }

    let mut effective = BTreeSet::new();
    for ((project, user_id), wallets) in grouped {
        let roles = resolve_roles_at(conn, &user_id, org, Some(&project), Some(at)).await?;
        for role in roles
            .iter()
            .filter_map(|role| WalletRole::parse(role))
            .filter(|role| scope.role.is_none_or(|affected| affected == *role))
        {
            for wallet in &wallets {
                effective.insert(EffectiveWalletRole {
                    project: project.clone(),
                    user_id: user_id.clone(),
                    role,
                    wallet: wallet.clone(),
                });
            }
        }
    }
    Ok(effective)
}

pub(super) enum LossSource<'a> {
    PermissionChange { id: &'a str, actor: &'a str },
    ExpiredGrant { id: &'a str, at: DateTime<Utc> },
}

pub(super) async fn record_losses(
    conn: &mut PgConnection,
    org: &str,
    source: LossSource<'_>,
    before: &BTreeSet<EffectiveWalletRole>,
    after: &BTreeSet<EffectiveWalletRole>,
) -> Result<Vec<String>, AuthError> {
    let (change_id, grant_id, expired_at, actor) = match source {
        LossSource::PermissionChange { id, actor } => (Some(id), None, None, actor),
        LossSource::ExpiredGrant { id, at } => (None, Some(id), Some(at), super::expiry::ACTOR),
    };
    let mut ids = Vec::new();
    for loss in before.difference(after) {
        let id = Uuid::new_v4().to_string();
        let inserted = sqlx::query(
            "INSERT INTO onchain_role_followups
               (organization_id, project_id, id, permission_change_id, user_id, role, wallet,
                expired_grant_id, expired_at, minimum_slot)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,(SELECT MAX(verified_through_slot) FROM sync_state WHERE project_id=$2))
             ON CONFLICT (organization_id, project_id, expired_at, user_id, role, wallet) DO NOTHING",
        )
        .bind(org).bind(&loss.project).bind(&id).bind(change_id)
        .bind(&loss.user_id).bind(loss.role).bind(&loss.wallet).bind(grant_id).bind(expired_at)
        .execute(&mut *conn).await?;
        if inserted.rows_affected() == 0 {
            continue;
        }
        let mut details = json!({
            "projectId": loss.project, "permissionChangeId": change_id, "userId": loss.user_id,
            "role": loss.role, "wallet": loss.wallet, "status": FollowupStatus::PendingVerification,
        });
        if let Some(expired_at) = expired_at {
            details["expiredGrantId"] = json!(grant_id);
            details["expiredAt"] = json!(expired_at);
        }
        audit(conn, org, actor, "role_followup.opened", Some(&id), details).await?;
        ids.push(id);
    }
    Ok(ids)
}

const COLUMNS: &str =
    "id AS followup_id, permission_change_id, expired_grant_id, expired_at, user_id, role, wallet, status, opened_at,
    checked_at, finalized_slot::text, observed_wallet, resolved_at, minimum_slot::text";

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/role-followups",
    params(("orgId" = String, Path), ("projectId" = String, Path)),
    responses((status=200, body=RoleFollowups), (status=401), (status=403), (status=404)))]
pub(super) async fn list(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    state
        .authorize_project(&headers, &org, &project, "audit")
        .await?;
    let followups = sqlx::query_as::<_, RoleFollowup>(&format!(
        "SELECT {COLUMNS} FROM onchain_role_followups WHERE organization_id=$1 AND project_id=$2
         ORDER BY (resolved_at IS NOT NULL), opened_at DESC, id"
    ))
    .bind(org)
    .bind(project)
    .fetch_all(&state.pool)
    .await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(RoleFollowups { followups }),
    ))
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/role-followups/{followupId}/verify",
    params(("orgId" = String, Path), ("projectId" = String, Path), ("followupId" = String, Path)),
    responses((status=200, body=RoleFollowup), (status=401), (status=403), (status=404), (status=503)))]
pub(super) async fn verify(
    State(state): State<AuthState>,
    Path((org, project, id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    state
        .authorize_project(&headers, &org, &project, "audit")
        .await?;
    state.csrf(&headers)?;
    if !valid_id(&id) {
        return Err(AuthError::NOT_FOUND);
    }
    let mut conn = state.pool.acquire().await?;
    let initial = load(&mut conn, &org, &project, &id).await?;
    let cache = [(header::CACHE_CONTROL, "private, no-store")];
    if initial.status == FollowupStatus::Resolved {
        return Ok((cache, Json(initial)));
    }
    let config = project_config(&mut conn, &org, &project).await?;
    let minimum = floor(&mut conn, &project, &initial).await?;
    drop(conn);

    let (slot, chain) = fetch_finalized_project(&state, &config, minimum).await?;
    let observed = initial.role.address(&chain);
    let mut tx = state.pool.begin().await?;
    let verifier = state
        .authorize_project_write(&mut tx, &headers, &org, &project, "audit")
        .await?;
    let current = load(&mut tx, &org, &project, &id).await?;
    if current.status == FollowupStatus::Resolved {
        return Ok((cache, Json(current)));
    }
    if project_config(&mut tx, &org, &project).await? != config
        || floor(&mut tx, &project, &current)
            .await?
            .is_some_and(|minimum| slot < minimum)
    {
        return Err(AuthError::UNAVAILABLE);
    }
    if current.finalized_slot.as_deref() == Some(slot.to_string().as_str()) {
        if current.observed_wallet.as_deref() != Some(&observed) {
            return Err(AuthError::UNAVAILABLE);
        }
        return Ok((cache, Json(current)));
    }

    let status = if observed == current.wallet {
        FollowupStatus::RotationRequired
    } else {
        FollowupStatus::Resolved
    };
    let updated = sqlx::query_as::<_, RoleFollowup>(&format!(
        "UPDATE onchain_role_followups SET status=$4, observed_wallet=$5, finalized_slot=$6::text::numeric,
            checked_at=clock_timestamp(), resolved_at=CASE WHEN $4='resolved' THEN clock_timestamp() END
         WHERE organization_id=$1 AND project_id=$2 AND id=$3 RETURNING {COLUMNS}"
    ))
    .bind(&org).bind(&project).bind(&id).bind(status).bind(&observed).bind(slot.to_string())
    .fetch_one(&mut *tx).await?;
    let mut details = json!({
        "projectId": project, "permissionChangeId": updated.permission_change_id,
        "role": updated.role, "wallet": updated.wallet, "status": updated.status,
        "observedWallet": observed, "finalizedSlot": slot.to_string(), "cluster": config.cluster,
        "program": config.program, "projectAccount": config.project_account,
    });
    if let Some(expired_at) = updated.expired_at {
        details["expiredGrantId"] = json!(updated.expired_grant_id);
        details["expiredAt"] = json!(expired_at);
    }
    audit(
        &mut tx,
        &org,
        &verifier.user_id,
        "role_followup.verified",
        Some(&id),
        details,
    )
    .await?;
    tx.commit().await?;
    Ok((cache, Json(updated)))
}

async fn load(
    conn: &mut PgConnection,
    org: &str,
    project: &str,
    id: &str,
) -> Result<RoleFollowup, AuthError> {
    sqlx::query_as::<_, RoleFollowup>(&format!(
        "SELECT {COLUMNS} FROM onchain_role_followups WHERE organization_id=$1 AND project_id=$2 AND id=$3"
    )).bind(org).bind(project).bind(id).fetch_optional(conn).await?.ok_or(AuthError::NOT_FOUND)
}

async fn floor(
    conn: &mut PgConnection,
    project: &str,
    row: &RoleFollowup,
) -> Result<Option<u64>, AuthError> {
    let latest: Option<String> = sqlx::query_scalar(
        "SELECT MAX(verified_through_slot)::text FROM sync_state WHERE project_id=$1",
    )
    .bind(project)
    .fetch_one(conn)
    .await?;
    let minimum = [
        latest.as_deref(),
        row.minimum_slot.as_deref(),
        row.finalized_slot.as_deref(),
    ]
    .into_iter()
    .flatten()
    .try_fold(None::<u64>, |floor, value| {
        let slot = value.parse::<u64>().map_err(|_| AuthError::UNAVAILABLE)?;
        Ok::<_, AuthError>(floor.max(Some(slot)))
    })?;
    Ok(minimum)
}

async fn project_config(
    conn: &mut PgConnection,
    org: &str,
    project: &str,
) -> Result<Project, AuthError> {
    let config: Option<DbJson<Project>> = sqlx::query_scalar(
        "SELECT p.config FROM projects p JOIN identity_projects i ON i.project_id=p.id
         WHERE i.organization_id=$1 AND p.id=$2",
    )
    .bind(org)
    .bind(project)
    .fetch_optional(conn)
    .await?;
    config.map(|row| row.0).ok_or(AuthError::NOT_FOUND)
}

pub(super) async fn fetch_finalized_project(
    state: &AuthState,
    config: &Project,
    floor: Option<u64>,
) -> Result<(u64, ChainProject), AuthError> {
    if !matches!(config.cluster.as_str(), "devnet" | "localnet") {
        return Err(AuthError::FORBIDDEN);
    }
    let endpoint = state.rpc_url.as_deref().ok_or(AuthError::UNAVAILABLE)?;
    let mut options = json!({"encoding": "base64", "commitment": "finalized"});
    if let Some(slot) = floor {
        options["minContextSlot"] = json!(slot);
    }
    let response: Value = state.http.post(endpoint).json(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "getAccountInfo", "params": [config.project_account, options],
    })).send().await.map_err(|_| AuthError::UNAVAILABLE)?.error_for_status().map_err(|_| AuthError::UNAVAILABLE)?
        .json().await.map_err(|_| AuthError::UNAVAILABLE)?;
    let slot = response
        .pointer("/result/context/slot")
        .and_then(Value::as_u64)
        .filter(|slot| floor.is_none_or(|minimum| *slot >= minimum))
        .ok_or(AuthError::UNAVAILABLE)?;
    let value = response
        .pointer("/result/value")
        .ok_or(AuthError::UNAVAILABLE)?;
    if value.get("owner").and_then(Value::as_str) != Some(&config.program)
        || value.get("executable").and_then(Value::as_bool) != Some(false)
        || value.pointer("/data/1").and_then(Value::as_str) != Some("base64")
    {
        return Err(AuthError::UNAVAILABLE);
    }
    let data = value
        .pointer("/data/0")
        .and_then(Value::as_str)
        .ok_or(AuthError::UNAVAILABLE)?;
    let bytes = STANDARD.decode(data).map_err(|_| AuthError::UNAVAILABLE)?;
    if bytes.len() != ChainProject::LEN || bytes.get(..8) != Some(PROJECT_DISCRIMINATOR.as_slice())
    {
        return Err(AuthError::UNAVAILABLE);
    }
    let project = ChainProject::from_bytes(&bytes).map_err(|_| AuthError::UNAVAILABLE)?;
    if project.rwa_mint.to_string() != config.rwa_mint
        || project.payment_mint.to_string() != config.payment_mint
        || project.vault.to_string() != config.vault_account
        || project.payment_decimals != config.payment_decimals
        || project.rwa_decimals != config.rwa_decimals
    {
        return Err(AuthError::UNAVAILABLE);
    }
    Ok((slot, project))
}
