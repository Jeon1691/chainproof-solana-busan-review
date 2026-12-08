use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use borsh::BorshDeserialize;
use ed25519_dalek::{Signature, VerifyingKey};
use rwa_control_client::{instructions::*, programs::RWA_CONTROL_ID};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use solana_address::Address;
use solana_message::VersionedMessage;
use sqlx::PgConnection;
use utoipa::ToSchema;

use super::{audit, controls::Action, valid_id, AuthError, AuthState};

const MAX_TRANSACTION_BYTES: usize = 1232;
const SINGLE_SIGNATURE_PREFIX_BYTES: usize = 1 + 64;
const MAX_MESSAGE_BYTES: usize = MAX_TRANSACTION_BYTES - SINGLE_SIGNATURE_PREFIX_BYTES;

pub(super) struct ControlScope<'a> {
    pub action: Action,
    pub address: &'a str,
    pub approval_id: &'a str,
    pub program: &'a str,
    pub project_account: &'a str,
}

impl ControlScope<'_> {
    pub(super) fn authorization_hash(&self, encoded: &str) -> Result<Vec<u8>, AuthError> {
        let message = decode_base64(encoded, MAX_MESSAGE_BYTES).ok_or(AuthError::BAD_REQUEST)?;
        self.approval_account(&message)
            .ok_or(AuthError::BAD_REQUEST)?;
        Ok(Sha256::digest(message).to_vec())
    }

    fn approval_account(&self, bytes: &[u8]) -> Option<Address> {
        let message: VersionedMessage = bincode::deserialize(bytes).ok()?;
        message.sanitize().ok()?;
        let VersionedMessage::V0(v0) = &message else {
            return None;
        };
        if !v0.address_table_lookups.is_empty()
            || v0.header.num_required_signatures != 1
            || message.serialize() != bytes
        {
            return None;
        }
        let [instruction] = v0.instructions.as_slice() else {
            return None;
        };
        let account = |position| {
            let index: &u8 = instruction.accounts.get(position)?;
            v0.account_keys.get(usize::from(*index))
        };
        let project: Address = self.project_account.parse().ok()?;
        let signer: Address = self.address.parse().ok()?;
        let mut approval_id = [0; 32];
        hex::decode_to_slice(self.approval_id, &mut approval_id).ok()?;
        let (seed, discriminator, account_count) = match self.action {
            Action::ProposeIssuance => (b"issuance".as_slice(), PROPOSE_ISSUANCE_DISCRIMINATOR, 6),
            Action::ApproveIssuance => (b"issuance".as_slice(), APPROVE_ISSUANCE_DISCRIMINATOR, 3),
            Action::Issue => (b"issuance".as_slice(), ISSUE_DISCRIMINATOR, 7),
            Action::ProposePayment => (b"payment".as_slice(), PROPOSE_PAYMENT_DISCRIMINATOR, 6),
            Action::ApprovePayment => (b"payment".as_slice(), APPROVE_PAYMENT_DISCRIMINATOR, 3),
            Action::Pay => (b"payment".as_slice(), PAY_DISCRIMINATOR, 8),
            Action::CancelPayment => (b"payment".as_slice(), CANCEL_PAYMENT_DISCRIMINATOR, 3),
            Action::ProposeRoleUpdate => (
                b"role_update".as_slice(),
                PROPOSE_ROLE_UPDATE_DISCRIMINATOR,
                4,
            ),
            Action::ApproveRoleUpdate => (
                b"role_update".as_slice(),
                APPROVE_ROLE_UPDATE_DISCRIMINATOR,
                3,
            ),
            Action::UpdateRole => (b"role_update".as_slice(), UPDATE_ROLE_DISCRIMINATOR, 3),
        };
        let (approval, _) = Address::try_find_program_address(
            &[seed, project.as_ref(), &approval_id],
            &RWA_CONTROL_ID,
        )?;
        if self.program != RWA_CONTROL_ID.to_string()
            || v0
                .account_keys
                .get(usize::from(instruction.program_id_index))
                != Some(&RWA_CONTROL_ID)
            || v0.account_keys.first() != Some(&signer)
            || instruction.accounts.len() != account_count
            || account(0) != Some(&project)
            || account(1) != Some(&approval)
            || instruction.accounts[2] != 0
            || !instruction.data.starts_with(&discriminator)
        {
            return None;
        }
        let args = &instruction.data[8..];
        let valid_args = match self.action {
            Action::ProposeIssuance => {
                ProposeIssuanceInstructionArgs::try_from_slice(args)
                    .ok()?
                    .id
                    == approval_id
            }
            Action::ProposePayment => {
                ProposePaymentInstructionArgs::try_from_slice(args).ok()?.id == approval_id
            }
            Action::ProposeRoleUpdate => {
                ProposeRoleUpdateInstructionArgs::try_from_slice(args)
                    .ok()?
                    .id
                    == approval_id
            }
            Action::Issue => IssueInstructionArgs::try_from_slice(args).is_ok(),
            Action::Pay => PayInstructionArgs::try_from_slice(args).is_ok(),
            Action::CancelPayment => CancelPaymentInstructionArgs::try_from_slice(args).is_ok(),
            Action::ApproveIssuance
            | Action::ApprovePayment
            | Action::ApproveRoleUpdate
            | Action::UpdateRole => args.is_empty(),
        };
        valid_args.then_some(approval)
    }
}

fn decode_base64(encoded: &str, max_bytes: usize) -> Option<Vec<u8>> {
    if encoded.len() > max_bytes.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    (bytes.len() <= max_bytes).then_some(bytes)
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReceiptRequest {
    request_id: String,
    signature: String,
}

#[derive(Serialize, ToSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum ReceiptStatus {
    Pending,
    Succeeded,
    Failed,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlReceipt {
    request_id: String,
    signature: String,
    status: ReceiptStatus,
    slot: Option<String>,
    approval_account: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Authorization {
    address: String,
    approval_id: String,
    action: String,
    cluster: String,
    program: String,
    project_account: String,
    message_sha256: Vec<u8>,
    authorized_after_slot: String,
}

#[derive(sqlx::FromRow)]
struct StoredReceipt {
    signature: String,
    slot: String,
    approval_account: String,
    succeeded: bool,
}

impl StoredReceipt {
    fn response(self, request: ReceiptRequest) -> Result<ControlReceipt, AuthError> {
        if self.signature != request.signature {
            return Err(AuthError::CONFLICT);
        }
        Ok(ControlReceipt {
            request_id: request.request_id,
            signature: self.signature,
            status: if self.succeeded {
                ReceiptStatus::Succeeded
            } else {
                ReceiptStatus::Failed
            },
            slot: Some(self.slot),
            approval_account: Some(self.approval_account),
        })
    }
}

async fn stored_receipt(
    conn: &mut PgConnection,
    org: &str,
    project: &str,
    request_id: &str,
) -> Result<Option<StoredReceipt>, AuthError> {
    Ok(sqlx::query_as(
        "SELECT signature, slot::text AS slot, approval_account, succeeded FROM control_receipts
         WHERE organization_id=$1 AND project_id=$2 AND request_id=$3",
    )
    .bind(org)
    .bind(project)
    .bind(request_id)
    .fetch_optional(conn)
    .await?)
}

async fn rpc(state: &AuthState, method: &str, params: Value) -> Result<(Value, String), AuthError> {
    let url = state.rpc_url.as_deref().ok_or(AuthError::UNAVAILABLE)?;
    let response = state
        .http
        .post(url)
        .json(&json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}))
        .send()
        .await
        .map_err(|_| AuthError::UNAVAILABLE)?
        .error_for_status()
        .map_err(|_| AuthError::UNAVAILABLE)?
        .text()
        .await
        .map_err(|_| AuthError::UNAVAILABLE)?;
    let mut body: Value = serde_json::from_str(&response).map_err(|_| AuthError::UNAVAILABLE)?;
    if body.get("error").is_some() {
        return Err(AuthError::UNAVAILABLE);
    }
    let result = body
        .as_object_mut()
        .and_then(|body| body.remove("result"))
        .ok_or(AuthError::UNAVAILABLE)?;
    Ok((result, response))
}

pub(super) async fn authorization_slot(state: &AuthState) -> Result<u64, AuthError> {
    let (result, _) = rpc(state, "getSlot", json!([{"commitment":"confirmed"}])).await?;
    result.as_u64().ok_or(AuthError::UNAVAILABLE)
}

fn verify_receipt(
    result: &Value,
    authorization: &Authorization,
    signature: &str,
) -> Result<StoredReceipt, AuthError> {
    let slot = result
        .get("slot")
        .and_then(Value::as_u64)
        .ok_or(AuthError::UNAVAILABLE)?;
    let lower_bound: u64 = authorization
        .authorized_after_slot
        .parse()
        .map_err(|_| AuthError::UNAVAILABLE)?;
    let succeeded = match result.pointer("/meta/err") {
        Some(Value::Null) => true,
        Some(Value::Object(_) | Value::String(_)) => false,
        _ => return Err(AuthError::UNAVAILABLE),
    };
    let transaction = result
        .get("transaction")
        .and_then(Value::as_array)
        .ok_or(AuthError::UNAVAILABLE)?;
    let [encoded, encoding] = transaction.as_slice() else {
        return Err(AuthError::UNAVAILABLE);
    };
    if encoding.as_str() != Some("base64") {
        return Err(AuthError::UNAVAILABLE);
    }
    let wire = encoded
        .as_str()
        .and_then(|text| decode_base64(text, MAX_TRANSACTION_BYTES))
        .ok_or(AuthError::UNAVAILABLE)?;
    let expected_signature = bs58::decode(signature)
        .into_vec()
        .map_err(|_| AuthError::BAD_REQUEST)?;
    let Some((prefix, message)) = wire.split_at_checked(SINGLE_SIGNATURE_PREFIX_BYTES) else {
        return Err(AuthError::FORBIDDEN);
    };
    if slot <= lower_bound
        || prefix[0] != 1
        || prefix[1..] != expected_signature
        || Sha256::digest(message).as_slice() != authorization.message_sha256
    {
        return Err(AuthError::FORBIDDEN);
    }
    let signer = super::wallet::pubkey(&authorization.address)?;
    let key = VerifyingKey::from_bytes(&signer).map_err(|_| AuthError::FORBIDDEN)?;
    let signature_bytes =
        Signature::from_slice(&expected_signature).map_err(|_| AuthError::FORBIDDEN)?;
    key.verify_strict(message, &signature_bytes)
        .map_err(|_| AuthError::FORBIDDEN)?;
    let scope = ControlScope {
        action: serde_json::from_value(json!(authorization.action))
            .map_err(|_| AuthError::UNAVAILABLE)?,
        address: &authorization.address,
        approval_id: &authorization.approval_id,
        program: &authorization.program,
        project_account: &authorization.project_account,
    };
    let approval_account = scope
        .approval_account(message)
        .ok_or(AuthError::FORBIDDEN)?;
    Ok(StoredReceipt {
        signature: signature.to_owned(),
        slot: slot.to_string(),
        approval_account: approval_account.to_string(),
        succeeded,
    })
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/controls/receipt",
    params(("orgId" = String, Path), ("projectId" = String, Path)), request_body=ReceiptRequest,
    responses((status=200, body=ControlReceipt), (status=202, body=ControlReceipt), (status=400), (status=401), (status=403), (status=404), (status=409), (status=503)))]
pub(super) async fn receipt(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<ReceiptRequest>,
) -> Result<impl IntoResponse, AuthError> {
    state.csrf(&headers)?;
    if !valid_id(&input.request_id) || !crate::config::valid_base58(&input.signature, 64) {
        return Err(AuthError::BAD_REQUEST);
    }
    let actor = state
        .authorize_project(&headers, &org, &project, "view")
        .await?;
    let mut conn = state.pool.acquire().await?;
    let authorization: Authorization = sqlx::query_as(
        "SELECT address, approval_id, action, cluster, program, project_account,
                message_sha256, authorized_after_slot::text AS authorized_after_slot
         FROM control_authorizations
         WHERE organization_id=$1 AND project_id=$2 AND request_id=$3 AND user_id=$4
           AND message_sha256 IS NOT NULL",
    )
    .bind(&org)
    .bind(&project)
    .bind(&input.request_id)
    .bind(&actor.user_id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(AuthError::NOT_FOUND)?;
    let cache = [(header::CACHE_CONTROL, "private, no-store")];
    if let Some(stored) = stored_receipt(&mut conn, &org, &project, &input.request_id).await? {
        return Ok((StatusCode::OK, cache, Json(stored.response(input)?)));
    }
    drop(conn);

    let (result, rpc_body) = rpc(
        &state,
        "getTransaction",
        json!([input.signature, {
            "encoding":"base64", "commitment":"finalized", "maxSupportedTransactionVersion":0
        }]),
    )
    .await?;
    if result.is_null() {
        return Ok((
            StatusCode::ACCEPTED,
            cache,
            Json(ControlReceipt {
                request_id: input.request_id,
                signature: input.signature,
                status: ReceiptStatus::Pending,
                slot: None,
                approval_account: None,
            }),
        ));
    }
    let verified = verify_receipt(&result, &authorization, &input.signature)?;

    let mut tx = state.pool.begin().await?;
    let final_actor = state
        .authorize_project_write(&mut tx, &headers, &org, &project, "view")
        .await?;
    if final_actor.user_id != actor.user_id {
        return Err(AuthError::FORBIDDEN);
    }
    if let Some(stored) = stored_receipt(&mut tx, &org, &project, &input.request_id).await? {
        let response = stored.response(input)?;
        tx.commit().await?;
        return Ok((StatusCode::OK, cache, Json(response)));
    }
    sqlx::query(
        "INSERT INTO control_receipts (organization_id,project_id,request_id,cluster,signature,slot,approval_account,succeeded,response_body)
         VALUES ($1,$2,$3,$4,$5,$6::text::numeric,$7,$8,$9)",
    )
    .bind(&org).bind(&project).bind(&input.request_id).bind(&authorization.cluster)
    .bind(&verified.signature).bind(&verified.slot).bind(&verified.approval_account)
    .bind(verified.succeeded).bind(rpc_body).execute(&mut *tx).await?;
    audit(&mut tx, &org, &actor.user_id, "control.finalized", Some(&input.request_id), json!({
        "projectId":project, "approvalId":authorization.approval_id,
        "action":authorization.action, "address":authorization.address, "cluster":authorization.cluster,
        "signature":verified.signature, "slot":verified.slot, "approvalAccount":verified.approval_account,
        "succeeded":verified.succeeded, "messageSha256":hex::encode(authorization.message_sha256),
    })).await?;
    tx.commit().await?;
    Ok((StatusCode::OK, cache, Json(verified.response(input)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use solana_message::v0;

    const ID: [u8; 32] = [8; 32];
    const PROJECT: Address = Address::new_from_array([9; 32]);

    fn approval() -> Address {
        Address::find_program_address(&[b"payment", PROJECT.as_ref(), &ID], &RWA_CONTROL_ID).0
    }

    fn proposal(signer: Address, approval: Address, id: [u8; 32], amount: u64) -> Vec<u8> {
        let instruction = ProposePayment {
            project: PROJECT,
            payment_approval: approval,
            proposer: signer,
            payment_mint: Address::new_from_array([10; 32]),
            recipient: Address::new_from_array([11; 32]),
            system_program: Address::default(),
        }
        .instruction(ProposePaymentInstructionArgs {
            id,
            document_hash: [12; 32],
            amount,
            expires_at_slot: 100,
            category: 1,
        });
        VersionedMessage::V0(
            v0::Message::try_compile(&signer, &[instruction], &[], Default::default()).unwrap(),
        )
        .serialize()
    }

    fn rpc_result(message: &[u8], signing_key: &SigningKey, slot: u64) -> (Value, String) {
        let signature = signing_key.sign(message).to_bytes();
        let mut wire = vec![1];
        wire.extend(signature);
        wire.extend(message);
        (
            json!({"slot": slot, "transaction": [STANDARD.encode(wire), "base64"], "meta": {"err": null}}),
            bs58::encode(signature).into_string(),
        )
    }

    #[test]
    fn authorizes_only_the_declared_project_signer_action_and_approval() {
        let signer = Address::new_from_array([13; 32]);
        let scope = ControlScope {
            action: Action::ProposePayment,
            address: &signer.to_string(),
            approval_id: &hex::encode(ID),
            program: &RWA_CONTROL_ID.to_string(),
            project_account: &PROJECT.to_string(),
        };
        let pda = approval();
        let message = proposal(signer, pda, ID, 42);
        let encoded = STANDARD.encode(&message);
        assert_eq!(
            scope.authorization_hash(&encoded).unwrap(),
            Sha256::digest(&message).to_vec()
        );
        assert_eq!(scope.approval_account(&message), Some(pda));
        assert_eq!(
            scope.approval_account(&proposal(signer, pda, [14; 32], 42)),
            None
        );
        assert_eq!(
            scope.approval_account(&proposal(signer, Address::new_from_array([15; 32]), ID, 42)),
            None
        );
        assert_eq!(
            scope.approval_account(&proposal(Address::new_from_array([16; 32]), pda, ID, 42)),
            None
        );
        let wrong_action = ControlScope {
            action: Action::ApprovePayment,
            ..scope
        };
        assert!(wrong_action.authorization_hash(&encoded).is_err());
        let wrong_project = ControlScope {
            project_account: &Address::default().to_string(),
            ..scope
        };
        assert!(wrong_project.authorization_hash(&encoded).is_err());
    }

    #[test]
    fn receipt_requires_the_exact_message_signature_and_slot_and_keeps_failed_outcomes() {
        let key = SigningKey::from_bytes(&[17; 32]);
        let signer = Address::new_from_array(key.verifying_key().to_bytes());
        let message = proposal(signer, approval(), ID, 42);
        let authorization = Authorization {
            address: signer.to_string(),
            approval_id: hex::encode(ID),
            action: "propose_payment".into(),
            cluster: "localnet".into(),
            program: RWA_CONTROL_ID.to_string(),
            project_account: PROJECT.to_string(),
            message_sha256: Sha256::digest(&message).to_vec(),
            authorized_after_slot: "50".into(),
        };
        let (mut result, signature) = rpc_result(&message, &key, 51);
        let receipt = verify_receipt(&result, &authorization, &signature).unwrap();
        assert!(receipt.succeeded);
        assert_eq!(receipt.approval_account, approval().to_string());
        assert_eq!(receipt.slot, "51");

        let (different_amount, different_signature) =
            rpc_result(&proposal(signer, approval(), ID, 43), &key, 51);
        assert!(verify_receipt(&different_amount, &authorization, &different_signature).is_err());
        let (forged, forged_signature) =
            rpc_result(&message, &SigningKey::from_bytes(&[18; 32]), 51);
        assert!(verify_receipt(&forged, &authorization, &forged_signature).is_err());
        assert!(verify_receipt(&result, &authorization, &forged_signature).is_err());
        let (past, past_signature) = rpc_result(&message, &key, 50);
        assert!(verify_receipt(&past, &authorization, &past_signature).is_err());

        result["meta"]["err"] = json!({"InstructionError": [0, {"Custom": 6007}]});
        let failed = verify_receipt(&result, &authorization, &signature).unwrap();
        assert!(!failed.succeeded);
        result["meta"] = Value::Null;
        assert!(verify_receipt(&result, &authorization, &signature).is_err());
    }
}
