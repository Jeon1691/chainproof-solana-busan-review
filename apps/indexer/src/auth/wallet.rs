use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{SecondsFormat, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    audit, ensure_membership, expiry, lock_organization, random_token, AuthError, AuthState,
};

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct AddressRequest {
    org_id: String,
    address: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LinkRequest {
    org_id: String,
    challenge_id: String,
    signature: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct WalletChallenge {
    challenge_id: String,
    message: String,
    expires_at: String,
}

#[derive(Serialize, ToSchema)]
pub(super) struct WalletLink {
    address: String,
}

pub(super) fn pubkey(address: &str) -> Result<[u8; 32], AuthError> {
    if !matches!(address.len(), 32..=44) {
        return Err(AuthError::BAD_REQUEST);
    }
    let mut bytes = [0; 32];
    if bs58::decode(address).onto(&mut bytes).ok() == Some(32)
        && bs58::encode(bytes).into_string() == address
    {
        Ok(bytes)
    } else {
        Err(AuthError::BAD_REQUEST)
    }
}

#[utoipa::path(post, path="/api/wallets/challenge", request_body=AddressRequest,
    responses((status=200, body=WalletChallenge), (status=401), (status=403)))]
pub(super) async fn challenge(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Json(input): Json<AddressRequest>,
) -> Result<impl IntoResponse, AuthError> {
    state.csrf(&headers)?;
    VerifyingKey::from_bytes(&pubkey(&input.address)?).map_err(|_| AuthError::BAD_REQUEST)?;
    let origin = state.public_origin()?;
    let issued_at = Utc::now();
    let expires_at = issued_at + chrono::Duration::minutes(5);
    let time = |value: chrono::DateTime<Utc>| value.to_rfc3339_opts(SecondsFormat::Secs, true);
    let id = Uuid::new_v4().to_string();
    let host =
        &origin[openidconnect::url::Position::BeforeHost..openidconnect::url::Position::AfterPort];
    let nonce = random_token();
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &input.org_id).await?;
    let principal = state.principal(&mut tx, &headers).await?;
    ensure_membership(&mut tx, &principal.user_id, &input.org_id).await?;
    let message = format!(
        "{host} wants you to sign in with your Solana account:\n{}\n\nLink your wallet to ChainProof.\n\nURI: {origin}\nVersion: 1\nChain ID: devnet\nNonce: {nonce}\nIssued At: {}\nExpiration Time: {}\nRequest ID: {id}\nResources:\n- {origin}organizations/{}\n- {origin}users/{}",
        input.address, time(issued_at), time(expires_at), input.org_id, principal.user_id
    );
    sqlx::query(
        "INSERT INTO wallet_challenges (id,organization_id,user_id,address,message,session_hash,expires_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    ).bind(&id).bind(&input.org_id).bind(&principal.user_id).bind(&input.address)
        .bind(&message).bind(&principal.session_hash).bind(expires_at).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(WalletChallenge {
            challenge_id: id,
            message,
            expires_at: time(expires_at),
        }),
    ))
}

#[utoipa::path(post, path="/api/wallets/link", request_body=LinkRequest,
    responses((status=200, body=WalletLink), (status=401), (status=403), (status=409)))]
pub(super) async fn link(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Json(input): Json<LinkRequest>,
) -> Result<impl IntoResponse, AuthError> {
    state.csrf(&headers)?;
    if input.signature.len() != 88 {
        return Err(AuthError::BAD_REQUEST);
    }
    let raw = STANDARD
        .decode(input.signature)
        .map_err(|_| AuthError::BAD_REQUEST)?;
    let signature = Signature::from_slice(&raw).map_err(|_| AuthError::BAD_REQUEST)?;
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &input.org_id).await?;
    let principal = state.principal(&mut tx, &headers).await?;
    ensure_membership(&mut tx, &principal.user_id, &input.org_id).await?;
    let (address, message): (String, String) = sqlx::query_as(
        "DELETE FROM wallet_challenges WHERE id=$1 AND organization_id=$2 AND user_id=$3
         AND session_hash=$4 AND expires_at > clock_timestamp() RETURNING address,message",
    )
    .bind(input.challenge_id)
    .bind(&input.org_id)
    .bind(&principal.user_id)
    .bind(&principal.session_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthError::FORBIDDEN)?;
    let key = VerifyingKey::from_bytes(&pubkey(&address)?).map_err(|_| AuthError::BAD_REQUEST)?;
    key.verify_strict(message.as_bytes(), &signature)
        .map_err(|_| AuthError::FORBIDDEN)?;
    let at = expiry::record_due(&mut tx, &input.org_id).await?;
    let changed = sqlx::query(
        "INSERT INTO user_wallets (organization_id,address,user_id,connected_at) VALUES ($1,$2,$3,$4)
         ON CONFLICT (organization_id,address) DO NOTHING",
    )
    .bind(&input.org_id)
    .bind(&address)
    .bind(&principal.user_id)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        let owner: String = sqlx::query_scalar(
            "SELECT user_id FROM user_wallets WHERE organization_id=$1 AND address=$2",
        )
        .bind(&input.org_id)
        .bind(&address)
        .fetch_one(&mut *tx)
        .await?;
        if owner != principal.user_id {
            return Err(AuthError::CONFLICT);
        }
    } else {
        audit(
            &mut tx,
            &input.org_id,
            &principal.user_id,
            "wallet.link",
            Some(&address),
            json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(WalletLink { address }))
}

#[utoipa::path(post, path="/api/wallets/unlink", request_body=AddressRequest,
    responses((status=204), (status=401), (status=403)))]
pub(super) async fn unlink(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Json(input): Json<AddressRequest>,
) -> Result<StatusCode, AuthError> {
    state.csrf(&headers)?;
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &input.org_id).await?;
    let principal = state.principal(&mut tx, &headers).await?;
    ensure_membership(&mut tx, &principal.user_id, &input.org_id).await?;
    expiry::record_due(&mut tx, &input.org_id).await?;
    let deleted = sqlx::query(
        "DELETE FROM user_wallets WHERE organization_id=$1 AND address=$2 AND user_id=$3",
    )
    .bind(&input.org_id)
    .bind(&input.address)
    .bind(&principal.user_id)
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() != 0 {
        audit(
            &mut tx,
            &input.org_id,
            &principal.user_id,
            "wallet.unlink",
            Some(&input.address),
            json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
