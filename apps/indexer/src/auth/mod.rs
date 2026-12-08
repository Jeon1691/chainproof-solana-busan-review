mod controls;
mod expiry;
mod followups;
mod oidc;
mod operations;
mod receipts;
mod wallet;

use std::collections::BTreeSet;
use std::time::Duration;

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use utoipa::{IntoParams, OpenApi, ToSchema};
use uuid::Uuid;

#[derive(Clone)]
pub struct AuthState {
    pool: PgPool,
    origin: Option<reqwest::Url>,
    rpc_url: Option<String>,
    oidc_backchannel: Option<reqwest::Url>,
    http: reqwest::Client,
}

pub struct Principal {
    pub user_id: String,
    session_hash: String,
}

#[derive(Debug)]
pub struct AuthError(StatusCode, &'static str);

impl AuthError {
    pub(super) const BAD_REQUEST: Self = Self(StatusCode::BAD_REQUEST, "INVALID_REQUEST");
    pub(super) const UNAUTHENTICATED: Self = Self(StatusCode::UNAUTHORIZED, "UNAUTHENTICATED");
    pub(super) const FORBIDDEN: Self = Self(StatusCode::FORBIDDEN, "FORBIDDEN");
    pub(super) const NOT_FOUND: Self = Self(StatusCode::NOT_FOUND, "NOT_FOUND");
    pub(super) const CONFLICT: Self = Self(StatusCode::CONFLICT, "CONFLICT");
    pub(super) const UNAVAILABLE: Self =
        Self(StatusCode::SERVICE_UNAVAILABLE, "TEMPORARILY_UNAVAILABLE");
}

impl From<sqlx::Error> for AuthError {
    fn from(error: sqlx::Error) -> Self {
        if let Some(database) = error.as_database_error() {
            if database.is_unique_violation() {
                return Self::CONFLICT;
            }
            if database.is_foreign_key_violation() || database.is_check_violation() {
                return Self::BAD_REQUEST;
            }
        }
        tracing::error!(%error, "identity repository operation failed");
        Self::UNAVAILABLE
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(json!({ "code": self.1, "message": self.1, "requestId": Uuid::new_v4() })),
        )
            .into_response()
    }
}

impl AuthState {
    pub fn from_env(pool: PgPool) -> anyhow::Result<Self> {
        let origin = std::env::var("CHAINPROOF_ORIGIN")
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| reqwest::Url::parse(&value))
            .transpose()?;
        if let Some(url) = &origin {
            let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            anyhow::ensure!(
                (url.scheme() == "https" || (url.scheme() == "http" && loopback))
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.username().is_empty()
                    && url.password().is_none(),
                "CHAINPROOF_ORIGIN must be an HTTPS origin or a loopback development origin"
            );
        }

        let oidc_backchannel = std::env::var("CHAINPROOF_OIDC_BACKCHANNEL")
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| reqwest::Url::parse(&value))
            .transpose()?;
        if let Some(url) = &oidc_backchannel {
            anyhow::ensure!(
                matches!(url.scheme(), "http" | "https")
                    && url.has_host()
                    && url.path() == "/"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "CHAINPROOF_OIDC_BACKCHANNEL must be an HTTP origin"
            );
        }

        Ok(Self {
            pool,
            oidc_backchannel,
            origin,
            rpc_url: std::env::var("SOLANA_RPC_URL")
                .ok()
                .filter(|value| !value.is_empty()),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()?,
        })
    }

    fn public_origin(&self) -> Result<&reqwest::Url, AuthError> {
        self.origin.as_ref().ok_or(AuthError::UNAVAILABLE)
    }

    fn session_cookie(&self) -> &'static str {
        if self
            .origin
            .as_ref()
            .is_some_and(|url| url.scheme() == "https")
        {
            "__Host-chainproof_session"
        } else {
            "chainproof_session"
        }
    }

    fn flow_cookie(&self) -> &'static str {
        if self
            .origin
            .as_ref()
            .is_some_and(|url| url.scheme() == "https")
        {
            "__Host-chainproof_oidc"
        } else {
            "chainproof_oidc"
        }
    }

    fn set_cookie(&self, name: &str, value: &str, age: u32) -> Result<String, AuthError> {
        let secure = if self.public_origin()?.scheme() == "https" {
            "; Secure"
        } else {
            ""
        };
        Ok(format!(
            "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}"
        ))
    }

    fn session_secret<'a>(&self, headers: &'a HeaderMap) -> Result<&'a str, AuthError> {
        cookie(headers, self.session_cookie()).ok_or(AuthError::UNAUTHENTICATED)
    }

    fn csrf(&self, headers: &HeaderMap) -> Result<(), AuthError> {
        let origin = self.public_origin()?.origin().ascii_serialization();
        let csrf = csrf_token(self.session_secret(headers)?);
        let supplied = headers
            .get("x-csrf-token")
            .and_then(|value| value.to_str().ok());
        if headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            != Some(origin.as_str())
            || !supplied.is_some_and(|value| constant_time_eq(csrf.as_bytes(), value.as_bytes()))
        {
            return Err(AuthError::FORBIDDEN);
        }
        Ok(())
    }

    async fn principal(
        &self,
        conn: &mut PgConnection,
        headers: &HeaderMap,
    ) -> Result<Principal, AuthError> {
        let session_hash = digest(self.session_secret(headers)?);
        let user_id = sqlx::query_scalar::<_, String>(
            "UPDATE sessions s SET last_used_at = clock_timestamp()
             FROM users u WHERE s.session_hash = $1 AND u.id = s.user_id AND u.active
                 AND s.revoked_at IS NULL
                 AND s.created_at > clock_timestamp() - interval '8 hours'
                 AND s.last_used_at > clock_timestamp() - interval '30 minutes'
             RETURNING s.user_id",
        )
        .bind(&session_hash)
        .fetch_optional(conn)
        .await?
        .ok_or(AuthError::UNAUTHENTICATED)?;
        Ok(Principal {
            user_id,
            session_hash,
        })
    }

    pub async fn authorize_project(
        &self,
        headers: &HeaderMap,
        org_id: &str,
        project_id: &str,
        permission: &str,
    ) -> Result<Principal, AuthError> {
        let mut conn = self.pool.acquire().await?;
        let principal = self.principal(&mut conn, headers).await?;
        check_project(
            &mut conn,
            &principal.user_id,
            org_id,
            project_id,
            permission,
        )
        .await?;
        Ok(principal)
    }

    pub async fn authorize_project_write(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        headers: &HeaderMap,
        org_id: &str,
        project_id: &str,
        permission: &str,
    ) -> Result<Principal, AuthError> {
        self.csrf(headers)?;
        lock_organization(tx, org_id).await?;
        let principal = self.principal(tx, headers).await?;
        check_project(tx, &principal.user_id, org_id, project_id, permission).await?;
        Ok(principal)
    }

    pub async fn revalidate_project(
        &self,
        headers: &HeaderMap,
        org_id: &str,
        project_id: &str,
        permission: &str,
    ) -> Result<(), AuthError> {
        let mut conn = self.pool.acquire().await?;
        let user_id = sqlx::query_scalar::<_, String>(
            "SELECT s.user_id FROM sessions s JOIN users u ON u.id=s.user_id
             WHERE s.session_hash=$1 AND s.revoked_at IS NULL AND u.active
               AND s.created_at > clock_timestamp() - interval '8 hours'
               AND s.last_used_at > clock_timestamp() - interval '30 minutes'",
        )
        .bind(digest(self.session_secret(headers)?))
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(AuthError::UNAUTHENTICATED)?;
        check_project(&mut conn, &user_id, org_id, project_id, permission).await
    }

    pub async fn authorize_cli(
        &self,
        headers: &HeaderMap,
        org_id: &str,
        project_id: &str,
        permission: &str,
    ) -> Result<String, AuthError> {
        let mut conn = self.pool.acquire().await?;
        self.check_cli(&mut conn, headers, org_id, project_id, permission)
            .await
    }

    pub async fn authorize_cli_write(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        headers: &HeaderMap,
        org_id: &str,
        project_id: &str,
        permission: &str,
    ) -> Result<String, AuthError> {
        lock_organization(tx, org_id).await?;
        self.check_cli(tx, headers, org_id, project_id, permission)
            .await
    }

    async fn check_cli(
        &self,
        conn: &mut PgConnection,
        headers: &HeaderMap,
        org_id: &str,
        project_id: &str,
        permission: &str,
    ) -> Result<String, AuthError> {
        if permission != "request" && permission != "execute" {
            return Err(AuthError::FORBIDDEN);
        }
        let raw = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or(AuthError::UNAUTHENTICATED)?;
        let user_id = sqlx::query_scalar::<_, String>(
            "SELECT t.user_id FROM service_tokens t JOIN users u ON u.id=t.user_id
             WHERE t.token_hash=$1 AND t.organization_id=$2 AND t.project_id=$3
             AND u.active AND t.expires_at > clock_timestamp() AND t.revoked_at IS NULL",
        )
        .bind(digest(raw))
        .bind(org_id)
        .bind(project_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(AuthError::NOT_FOUND)?;
        check_project(conn, &user_id, org_id, project_id, permission).await?;
        Ok(user_id)
    }
}

pub fn router(state: AuthState) -> Router {
    Router::new()
        .route("/auth/organizations", get(oidc::organizations))
        .route("/auth/login", get(oidc::login))
        .route("/auth/callback", get(oidc::callback))
        .route("/auth/logout", post(logout))
        .route("/api/session", get(session))
        .route("/api/wallets/challenge", post(wallet::challenge))
        .route("/api/wallets/link", post(wallet::link))
        .route("/api/wallets/unlink", post(wallet::unlink))
        .route(
            "/api/organizations/{org_id}/administration",
            get(operations::administration),
        )
        .route(
            "/api/organizations/{org_id}/changes",
            post(operations::request_change),
        )
        .route(
            "/api/organizations/{org_id}/changes/{request_id}/approve",
            post(operations::approve_change),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/service-tokens",
            post(operations::issue_token),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/service-tokens/revoke",
            post(operations::revoke_tokens),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/audit",
            get(operations::project_audit),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/role-followups",
            get(followups::list),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/role-followups/{followupId}/verify",
            post(followups::verify),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/controls/config",
            get(controls::configuration),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/controls/authorize",
            post(controls::authorize),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/controls/receipt",
            post(receipts::receipt),
        )
        .with_state(state)
}

#[derive(Serialize, sqlx::FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Organization {
    id: String,
    name: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
struct Scope {
    org_id: Option<String>,
    project_id: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct SessionResponse {
    user_id: String,
    organizations: Vec<Organization>,
    csrf_token: String,
    roles: Vec<String>,
    permissions: Vec<&'static str>,
    projects: Vec<String>,
    wallets: Vec<String>,
}

#[utoipa::path(get, path="/api/session", params(Scope),
    responses((status=200, body=SessionResponse), (status=401), (status=404)))]
async fn session(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Query(scope): Query<Scope>,
) -> Result<impl IntoResponse, AuthError> {
    let mut conn = state.pool.acquire().await?;
    let principal = state.principal(&mut conn, &headers).await?;
    let organizations = sqlx::query_as::<_, Organization>(
        "SELECT o.id, o.name FROM organizations o JOIN organization_memberships m
         ON o.id=m.organization_id WHERE m.user_id=$1 AND m.active ORDER BY o.id",
    )
    .bind(&principal.user_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut roles = Vec::new();
    let mut projects = Vec::new();
    let mut wallets = Vec::new();
    if let Some(org) = scope.org_id.as_deref() {
        ensure_membership(&mut conn, &principal.user_id, org).await?;
        roles = resolve_roles(
            &mut conn,
            &principal.user_id,
            org,
            scope.project_id.as_deref(),
        )
        .await?;
        let candidates = sqlx::query_scalar::<_, String>(
            "SELECT project_id FROM identity_projects WHERE organization_id=$1 ORDER BY project_id",
        )
        .bind(org)
        .fetch_all(&mut *conn)
        .await?;
        for project in candidates {
            let project_roles =
                resolve_roles(&mut conn, &principal.user_id, org, Some(&project)).await?;
            if permissions(&project_roles).contains("view") {
                projects.push(project);
            }
        }
        wallets = sqlx::query_scalar::<_, String>(
            "SELECT address FROM user_wallets WHERE organization_id=$1 AND user_id=$2 ORDER BY address",
        )
        .bind(org).bind(&principal.user_id).fetch_all(&mut *conn).await?;
    } else if scope.project_id.is_some() {
        return Err(AuthError::BAD_REQUEST);
    }
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(SessionResponse {
            user_id: principal.user_id,
            organizations,
            csrf_token: csrf_token(state.session_secret(&headers)?),
            permissions: permissions(&roles).into_iter().collect(),
            roles,
            projects,
            wallets,
        }),
    ))
}

#[utoipa::path(post, path="/auth/logout", responses((status=204), (status=401), (status=403)))]
async fn logout(
    State(state): State<AuthState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    state.csrf(&headers)?;
    let session_hash = digest(state.session_secret(&headers)?);
    sqlx::query("UPDATE sessions SET revoked_at=clock_timestamp() WHERE session_hash=$1 AND revoked_at IS NULL")
        .bind(session_hash).execute(&state.pool).await?;
    Ok((
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            state.set_cookie(state.session_cookie(), "", 0)?,
        )],
    ))
}

async fn ensure_membership(
    conn: &mut PgConnection,
    user: &str,
    org: &str,
) -> Result<(), AuthError> {
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM organization_memberships m JOIN users u ON u.id=m.user_id
         WHERE m.organization_id=$1 AND m.user_id=$2 AND m.active AND u.active)",
    )
    .bind(org)
    .bind(user)
    .fetch_one(conn)
    .await?;
    if active {
        Ok(())
    } else {
        Err(AuthError::NOT_FOUND)
    }
}

async fn check_project(
    conn: &mut PgConnection,
    user: &str,
    org: &str,
    project: &str,
    permission: &str,
) -> Result<(), AuthError> {
    ensure_membership(conn, user, org).await?;
    let roles = resolve_roles(conn, user, org, Some(project)).await?;
    let effective = permissions(&roles);
    if !effective.contains("view") {
        return Err(AuthError::NOT_FOUND);
    }
    if !effective.contains(permission) {
        return Err(AuthError::FORBIDDEN);
    }
    Ok(())
}

async fn resolve_roles(
    conn: &mut PgConnection,
    user: &str,
    org: &str,
    project: Option<&str>,
) -> Result<Vec<String>, AuthError> {
    resolve_roles_at(conn, user, org, project, None).await
}

async fn resolve_roles_at(
    conn: &mut PgConnection,
    user: &str,
    org: &str,
    project: Option<&str>,
    at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Vec<String>, AuthError> {
    if let Some(project) = project {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM identity_projects WHERE organization_id=$1 AND project_id=$2)",
        ).bind(org).bind(project).fetch_one(&mut *conn).await?;
        if !exists {
            return Err(AuthError::NOT_FOUND);
        }
    }
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT g.role FROM role_grants g
         WHERE g.organization_id=$1
           AND (g.revoked_at IS NULL OR g.revoked_at > $4)
           AND ($4::timestamptz IS NULL OR g.recorded_at <= $4)
           AND g.starts_at <= COALESCE($4, clock_timestamp())
           AND (g.ends_at IS NULL OR g.ends_at > COALESCE($4, clock_timestamp()))
           AND (g.role='org_admin' OR ($3::text IS NULL AND g.role='team_admin') OR g.project_id=$3)
           AND (g.user_id=$2 OR (
             g.team_id IS NOT NULL AND EXISTS(
                 SELECT 1 FROM team_memberships m JOIN project_teams p
                   ON p.organization_id=m.organization_id AND p.team_id=m.team_id
                 WHERE m.organization_id=g.organization_id AND m.team_id=g.team_id
                   AND m.user_id=$2 AND m.active AND p.project_id=g.project_id)))
         ORDER BY g.role",
    )
    .bind(org)
    .bind(user)
    .bind(project)
    .bind(at)
    .fetch_all(conn)
    .await?)
}

fn permissions(roles: &[String]) -> BTreeSet<&'static str> {
    roles
        .iter()
        .flat_map(|role| match role.as_str() {
            "org_admin" | "project_admin" => &["view", "admin"][..],
            "team_admin" => &["admin"][..],
            "requester" => &["view", "request"][..],
            "approver" => &["view", "approve"][..],
            "executor" => &["view", "execute"][..],
            "auditor" => &["view", "audit", "review", "evidence"][..],
            "viewer" => &["view"][..],
            _ => &[],
        })
        .copied()
        .collect()
}

async fn lock_organization(conn: &mut PgConnection, org: &str) -> Result<(), AuthError> {
    sqlx::query_scalar::<_, i64>(
        "SELECT authorization_revision FROM organizations WHERE id=$1 FOR UPDATE",
    )
    .bind(org)
    .fetch_optional(conn)
    .await?
    .ok_or(AuthError::NOT_FOUND)?;
    Ok(())
}

async fn audit(
    conn: &mut PgConnection,
    org: &str,
    actor: &str,
    action: &str,
    subject: Option<&str>,
    details: serde_json::Value,
) -> Result<(), AuthError> {
    sqlx::query("INSERT INTO auth_audit (organization_id, actor_id, action, subject_id, details) VALUES ($1,$2,$3,$4,$5)")
        .bind(org).bind(actor).bind(action).bind(subject).bind(details)
        .execute(conn).await?;
    Ok(())
}

fn digest(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

fn csrf_token(secret: &str) -> String {
    digest(&format!("chainproof-csrf:{secret}"))
}

fn random_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .fold(0u8, |mismatch, (a, b)| mismatch | (a ^ b))
            == 0
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(key, value)| (key == name && !value.is_empty()).then_some(value))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|char| char.is_ascii_alphanumeric() || matches!(char, b'-' | b'_'))
}

#[derive(OpenApi)]
#[openapi(
    paths(
        session,
        logout,
        oidc::organizations,
        oidc::login,
        oidc::callback,
        wallet::challenge,
        wallet::link,
        wallet::unlink,
        controls::configuration,
        controls::authorize,
        receipts::receipt,
        operations::administration,
        operations::request_change,
        operations::approve_change,
        operations::project_audit,
        followups::list,
        followups::verify,
        operations::issue_token,
        operations::revoke_tokens
    ),
    components(schemas(
        Organization,
        SessionResponse,
        wallet::AddressRequest,
        wallet::LinkRequest,
        wallet::WalletChallenge,
        wallet::WalletLink,
        controls::ControlRequest,
        controls::Roles,
        controls::ControlConfig,
        controls::ControlAuthorization,
        receipts::ReceiptRequest,
        receipts::ControlReceipt,
        operations::ChangeRequest,
        followups::RoleFollowup,
        followups::RoleFollowups
    ))
)]
struct AuthDoc;

pub fn openapi_document() -> utoipa::openapi::OpenApi {
    AuthDoc::openapi()
}
