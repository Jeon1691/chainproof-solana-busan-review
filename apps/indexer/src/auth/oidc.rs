use std::{future::Future, pin::Pin};

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue},
    response::{IntoResponse, Redirect},
    Json,
};
use openidconnect::{
    core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata},
    AccessTokenHash, AsyncHttpClient, AuthorizationCode, ClientId, CsrfToken, EndpointMaybeSet,
    EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, TokenResponse,
};
use serde::Deserialize;
use serde_json::json;

use super::{
    audit, cookie, digest, lock_organization, random_token, AuthError, AuthState, Organization,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Login {
    org_id: String,
}

#[derive(Deserialize)]
pub(super) struct Callback {
    code: String,
    state: String,
}

#[derive(sqlx::FromRow)]
struct Provider {
    issuer: String,
    client_id: String,
}

#[derive(sqlx::FromRow)]
struct LoginAttempt {
    organization_id: String,
    nonce: String,
    pkce_verifier: String,
}

type DiscoveredClient = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

#[utoipa::path(get, path="/auth/organizations",
    responses((status=200, body=Vec<Organization>), (status=503)))]
pub(super) async fn organizations(
    State(state): State<AuthState>,
) -> Result<Json<Vec<Organization>>, AuthError> {
    let organizations = sqlx::query_as::<_, Organization>(
        "SELECT o.id,o.name FROM organizations o JOIN identity_providers p ON o.id=p.organization_id
         WHERE o.discoverable ORDER BY o.id",
    )
    .fetch_all(&state.pool).await?;
    Ok(Json(organizations))
}

async fn client(state: &AuthState, org: &str) -> Result<(DiscoveredClient, String), AuthError> {
    let provider = sqlx::query_as::<_, Provider>(
        "SELECT issuer, client_id FROM identity_providers WHERE organization_id=$1",
    )
    .bind(org)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(AuthError::NOT_FOUND)?;
    let mut callback = state.public_origin()?.clone();
    callback.set_path("/auth/callback");
    let issuer = IssuerUrl::new(provider.issuer.clone()).map_err(|_| AuthError::UNAVAILABLE)?;
    let transport = OidcTransport {
        state,
        issuer: reqwest::Url::parse(&provider.issuer).map_err(|_| AuthError::UNAVAILABLE)?,
    };
    let metadata = CoreProviderMetadata::discover_async(issuer, &transport)
        .await
        .map_err(|error| {
            tracing::warn!(%error, organization_id=org, "OIDC discovery failed");
            AuthError::UNAVAILABLE
        })?;
    let client =
        CoreClient::from_provider_metadata(metadata, ClientId::new(provider.client_id), None)
            .set_redirect_uri(
                RedirectUrl::new(callback.to_string()).map_err(|_| AuthError::UNAVAILABLE)?,
            );
    Ok((client, provider.issuer))
}

#[utoipa::path(get, path="/auth/login", params(("orgId" = String, Query)),
    responses((status=303), (status=404), (status=503)))]
pub(super) async fn login(
    State(state): State<AuthState>,
    Query(login): Query<Login>,
) -> Result<impl IntoResponse, AuthError> {
    let (client, _) = client(&state, &login.org_id).await?;
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, token, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .set_pkce_challenge(challenge)
        .url();
    let browser = random_token();
    sqlx::query(
        "INSERT INTO oidc_login_attempts (state_hash,browser_hash,organization_id,nonce,pkce_verifier,expires_at)
         VALUES ($1,$2,$3,$4,$5,clock_timestamp()+interval '5 minutes')",
    ).bind(digest(token.secret())).bind(digest(&browser)).bind(&login.org_id)
        .bind(nonce.secret()).bind(verifier.secret()).execute(&state.pool).await?;
    Ok((
        [
            (
                header::SET_COOKIE,
                state.set_cookie(state.flow_cookie(), &browser, 300)?,
            ),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        Redirect::to(url.as_str()),
    ))
}

#[utoipa::path(get, path="/auth/callback", params(("code" = String, Query), ("state" = String, Query)),
    responses((status=303), (status=401), (status=403)))]
pub(super) async fn callback(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Query(input): Query<Callback>,
) -> Result<impl IntoResponse, AuthError> {
    let browser = cookie(&headers, state.flow_cookie()).ok_or(AuthError::UNAUTHENTICATED)?;
    let attempt = sqlx::query_as::<_, LoginAttempt>(
        "DELETE FROM oidc_login_attempts WHERE state_hash=$1 AND browser_hash=$2 AND expires_at > clock_timestamp()
         RETURNING organization_id,nonce,pkce_verifier",
    ).bind(digest(&input.state)).bind(digest(browser)).fetch_optional(&state.pool).await?
        .ok_or(AuthError::UNAUTHENTICATED)?;
    let (client, issuer) = client(&state, &attempt.organization_id).await?;
    let transport = OidcTransport {
        state: &state,
        issuer: reqwest::Url::parse(&issuer).map_err(|_| AuthError::UNAVAILABLE)?,
    };
    let token = client
        .exchange_code(AuthorizationCode::new(input.code))
        .map_err(|_| AuthError::UNAVAILABLE)?
        .set_pkce_verifier(PkceCodeVerifier::new(attempt.pkce_verifier))
        .request_async(&transport)
        .await
        .map_err(|_| AuthError::UNAUTHENTICATED)?;
    let id_token = token.id_token().ok_or(AuthError::UNAUTHENTICATED)?;
    let verifier = client.id_token_verifier();
    let claims = id_token
        .claims(&verifier, &Nonce::new(attempt.nonce))
        .map_err(|_| AuthError::UNAUTHENTICATED)?;
    if let Some(expected) = claims.access_token_hash() {
        let alg = id_token
            .signing_alg()
            .map_err(|_| AuthError::UNAUTHENTICATED)?;
        let key = id_token
            .signing_key(&verifier)
            .map_err(|_| AuthError::UNAUTHENTICATED)?;
        let actual = AccessTokenHash::from_token(token.access_token(), alg, key)
            .map_err(|_| AuthError::UNAUTHENTICATED)?;
        if &actual != expected {
            return Err(AuthError::UNAUTHENTICATED);
        }
    }
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &attempt.organization_id).await?;
    let user_id = sqlx::query_scalar::<_, String>(
        "SELECT u.id FROM user_identities i JOIN users u ON u.id=i.user_id
         JOIN organization_memberships m ON m.user_id=u.id
         JOIN identity_providers p ON p.organization_id=m.organization_id AND p.issuer=i.issuer
         WHERE i.issuer=$1 AND i.subject=$2 AND m.organization_id=$3 AND u.active AND m.active",
    )
    .bind(&issuer)
    .bind(claims.subject().as_str())
    .bind(&attempt.organization_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthError::FORBIDDEN)?;
    let secret = random_token();
    if let Ok(previous) = state.session_secret(&headers) {
        sqlx::query("UPDATE sessions SET revoked_at=clock_timestamp() WHERE session_hash=$1 AND revoked_at IS NULL")
            .bind(digest(previous)).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO sessions (session_hash,user_id) VALUES ($1,$2)")
        .bind(digest(&secret))
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        &attempt.organization_id,
        &user_id,
        "session.login",
        None,
        json!({}),
    )
    .await?;
    tx.commit().await?;

    let mut cookies = HeaderMap::new();
    for value in [
        state.set_cookie(state.session_cookie(), &secret, 28_800)?,
        state.set_cookie(state.flow_cookie(), "", 0)?,
    ] {
        cookies.append(
            header::SET_COOKIE,
            HeaderValue::from_str(&value).map_err(|_| AuthError::UNAVAILABLE)?,
        );
    }
    cookies.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((cookies, Redirect::to("/operations")))
}

// Issuer, JWKS metadata and authorization URLs stay public. A Compose deployment can
// route same-origin backchannel requests over its private Keycloak service network.
struct OidcTransport<'a> {
    state: &'a AuthState,
    issuer: reqwest::Url,
}

impl<'a> AsyncHttpClient<'a> for OidcTransport<'_> {
    type Error = std::io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, Self::Error>> + Send + 'a>>;

    fn call(&'a self, mut request: HttpRequest) -> Self::Future {
        Box::pin(async move {
            let target =
                reqwest::Url::parse(&request.uri().to_string()).map_err(std::io::Error::other)?;
            if let Some(backchannel) = &self.state.oidc_backchannel {
                if self.issuer.origin() == target.origin() {
                    let mut routed = backchannel.clone();
                    routed.set_path(target.path());
                    routed.set_query(target.query());
                    *request.uri_mut() = routed.as_str().parse().map_err(std::io::Error::other)?;
                }
            }
            AsyncHttpClient::call(&self.state.http, request)
                .await
                .map_err(std::io::Error::other)
        })
    }
}
