use axum::{
    extract::{Path, State},
    http::{header, HeaderMap},
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;

use super::{
    audit, followups::fetch_finalized_project, receipts, valid_id, wallet::pubkey, AuthError,
    AuthState,
};

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlRequest {
    request_id: String,
    approval_id: String,
    address: String,
    action: Action,
    transaction_message: String,
}

#[derive(Copy, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    ProposeIssuance,
    ApproveIssuance,
    Issue,
    ProposePayment,
    ApprovePayment,
    Pay,
    CancelPayment,
    ProposeRoleUpdate,
    ApproveRoleUpdate,
    UpdateRole,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::ProposeIssuance => "propose_issuance",
            Self::ApproveIssuance => "approve_issuance",
            Self::Issue => "issue",
            Self::ProposePayment => "propose_payment",
            Self::ApprovePayment => "approve_payment",
            Self::Pay => "pay",
            Self::CancelPayment => "cancel_payment",
            Self::ProposeRoleUpdate => "propose_role_update",
            Self::ApproveRoleUpdate => "approve_role_update",
            Self::UpdateRole => "update_role",
        }
    }

    fn permission(self) -> &'static str {
        match self {
            Self::ProposeIssuance | Self::ProposePayment | Self::ProposeRoleUpdate => "request",
            Self::ApproveIssuance | Self::ApprovePayment | Self::ApproveRoleUpdate => "approve",
            Self::Issue | Self::Pay | Self::UpdateRole => "execute",
            Self::CancelPayment => "review",
        }
    }

    fn original_proposal(self) -> Option<Self> {
        match self {
            Self::ApproveIssuance => Some(Self::ProposeIssuance),
            Self::ApprovePayment => Some(Self::ProposePayment),
            Self::ApproveRoleUpdate => Some(Self::ProposeRoleUpdate),
            _ => None,
        }
    }

    fn wallet_allowed(self, roles: &Roles, wallet: &str) -> bool {
        match self {
            Self::ProposeIssuance
            | Self::Issue
            | Self::ProposePayment
            | Self::ProposeRoleUpdate
            | Self::UpdateRole => wallet == roles.requester,
            Self::ApproveIssuance | Self::ApprovePayment | Self::ApproveRoleUpdate => {
                wallet == roles.approver
            }
            Self::Pay => wallet == roles.executor,
            Self::CancelPayment => wallet == roles.auditor || wallet == roles.approver,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub(super) struct Roles {
    requester: String,
    approver: String,
    executor: String,
    auditor: String,
}

async fn project_config(
    conn: &mut PgConnection,
    organization: &str,
    project: &str,
) -> Result<crate::config::Project, AuthError> {
    sqlx::query_scalar::<_, sqlx::types::Json<crate::config::Project>>(
        "SELECT p.config FROM projects p JOIN identity_projects o ON o.project_id=p.id
         WHERE o.organization_id=$1 AND p.id=$2",
    )
    .bind(organization)
    .bind(project)
    .fetch_optional(conn)
    .await?
    .map(|value| value.0)
    .ok_or(AuthError::NOT_FOUND)
}

async fn project_roles(
    state: &AuthState,
    config: &crate::config::Project,
) -> Result<Roles, AuthError> {
    let (_, chain) = fetch_finalized_project(state, config, None).await?;
    Ok(Roles {
        requester: chain.requester.to_string(),
        approver: chain.approver.to_string(),
        executor: chain.executor.to_string(),
        auditor: chain.auditor.to_string(),
    })
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ControlCategory {
    category_id: String,
    cap: String,
    recipients: Vec<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlConfig {
    cluster: String,
    project_account: String,
    program: String,
    vault_account: String,
    payment_mint: String,
    payment_decimals: u8,
    rwa_mint: String,
    rwa_decimals: u8,
    payment_delay_slots: u64,
    categories: Vec<ControlCategory>,
    roles: Option<Roles>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlAuthorization {
    authorized: bool,
    request_id: String,
}

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/controls/config",
    params(("orgId" = String, Path), ("projectId" = String, Path)),
    responses((status=200, body=ControlConfig), (status=401), (status=404)))]
pub(super) async fn configuration(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    state
        .authorize_project(&headers, &org, &project, "view")
        .await?;
    let mut conn = state.pool.acquire().await?;
    let config = project_config(&mut conn, &org, &project).await?;
    drop(conn);
    let roles = project_roles(&state, &config).await.ok();
    let categories = config
        .categories
        .into_iter()
        .map(|category| ControlCategory {
            category_id: category.category_id,
            cap: category.cap.to_string(),
            recipients: category.recipients,
        })
        .collect();
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(ControlConfig {
            cluster: config.cluster,
            project_account: config.project_account,
            program: config.program,
            vault_account: config.vault_account,
            payment_mint: config.payment_mint,
            payment_decimals: config.payment_decimals,
            rwa_mint: config.rwa_mint,
            rwa_decimals: config.rwa_decimals,
            payment_delay_slots: config.payment_delay_slots,
            categories,
            roles,
        }),
    ))
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/controls/authorize",
    params(("orgId" = String, Path), ("projectId" = String, Path)), request_body=ControlRequest,
    responses((status=200, body=ControlAuthorization), (status=401), (status=403), (status=404), (status=409), (status=503)))]
pub(super) async fn authorize(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<ControlRequest>,
) -> Result<impl IntoResponse, AuthError> {
    state.csrf(&headers)?;
    if !valid_id(&input.request_id)
        || input.approval_id.len() != 64
        || !input
            .approval_id
            .bytes()
            .all(|value| value.is_ascii_digit() || matches!(value, b'a'..=b'f'))
    {
        return Err(AuthError::BAD_REQUEST);
    }
    pubkey(&input.address)?;
    let permission = input.action.permission();
    // An approver can cancel the payment they approved. The on-chain program checks
    // the approval account itself, including who originally approved it.
    let permission = if input.action == Action::CancelPayment {
        match state
            .authorize_project(&headers, &org, &project, "review")
            .await
        {
            Ok(_) => "review",
            Err(AuthError(axum::http::StatusCode::FORBIDDEN, _)) => "approve",
            Err(error) => return Err(error),
        }
    } else {
        permission
    };
    state
        .authorize_project(&headers, &org, &project, permission)
        .await?;
    let mut conn = state.pool.acquire().await?;
    let config = project_config(&mut conn, &org, &project).await?;
    drop(conn);
    let message_sha256 = receipts::ControlScope {
        action: input.action,
        address: &input.address,
        approval_id: &input.approval_id,
        program: &config.program,
        project_account: &config.project_account,
    }
    .authorization_hash(&input.transaction_message)?;
    let roles = project_roles(&state, &config).await?;
    if !input.action.wallet_allowed(&roles, &input.address) {
        return Err(AuthError::FORBIDDEN);
    }
    let authorized_after_slot = receipts::authorization_slot(&state).await?.to_string();
    let mut tx = state.pool.begin().await?;
    let actor = state
        .authorize_project_write(&mut tx, &headers, &org, &project, permission)
        .await?;
    if config != project_config(&mut tx, &org, &project).await? {
        return Err(AuthError::CONFLICT);
    }
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_wallets WHERE organization_id=$1 AND address=$2 AND user_id=$3)",
    ).bind(&org).bind(&input.address).bind(&actor.user_id).fetch_one(&mut *tx).await?;
    if !linked {
        return Err(AuthError::FORBIDDEN);
    }
    if let Some(original) = input.action.original_proposal() {
        let independent_proposal: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM control_authorizations a
             JOIN control_receipts r USING (organization_id, project_id, request_id)
             WHERE a.organization_id=$1 AND a.project_id=$2 AND a.approval_id=$3 AND a.action=$4
               AND a.user_id<>$5 AND r.cluster=$6 AND a.program=$7 AND a.project_account=$8 AND r.succeeded)",
        ).bind(&org).bind(&project).bind(&input.approval_id).bind(original.name())
            .bind(&actor.user_id).bind(&config.cluster).bind(&config.program).bind(&config.project_account)
            .fetch_one(&mut *tx).await?;
        if !independent_proposal {
            return Err(AuthError::FORBIDDEN);
        }
    }
    let inserted = sqlx::query(
        "INSERT INTO control_authorizations (organization_id,project_id,request_id,approval_id,action,user_id,address,
                                            message_sha256,cluster,program,project_account,authorized_after_slot)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12::text::numeric)
         ON CONFLICT (organization_id,project_id,request_id) DO NOTHING",
    ).bind(&org).bind(&project).bind(&input.request_id).bind(&input.approval_id).bind(input.action.name())
        .bind(&actor.user_id).bind(&input.address).bind(&message_sha256).bind(&config.cluster)
        .bind(&config.program).bind(&config.project_account).bind(&authorized_after_slot)
        .execute(&mut *tx).await?.rows_affected();
    if inserted == 0 {
        let same: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM control_authorizations
             WHERE organization_id=$1 AND project_id=$2 AND request_id=$3
               AND approval_id=$4 AND action=$5 AND user_id=$6 AND address=$7 AND message_sha256=$8
               AND cluster=$9 AND program=$10 AND project_account=$11)",
        )
        .bind(&org)
        .bind(&project)
        .bind(&input.request_id)
        .bind(&input.approval_id)
        .bind(input.action.name())
        .bind(&actor.user_id)
        .bind(&input.address)
        .bind(&message_sha256)
        .bind(&config.cluster)
        .bind(&config.program)
        .bind(&config.project_account)
        .fetch_one(&mut *tx)
        .await?;
        if !same {
            return Err(AuthError::CONFLICT);
        }
    } else {
        audit(&mut tx, &org, &actor.user_id, "control.authorize", Some(&input.request_id), json!({
            "projectId":project,"approvalId":input.approval_id,"action":input.action.name(),"address":input.address,
            "cluster":config.cluster,"messageSha256":hex::encode(message_sha256)
        })).await?;
    }
    tx.commit().await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(ControlAuthorization {
            authorized: true,
            request_id: input.request_id,
        }),
    ))
}
