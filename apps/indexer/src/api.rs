use crate::{
    auth::{AuthError, AuthState},
    config::{valid_base58, Invoice},
    domain::{
        self, EventDetail, Evidence, Finality, Kind, Mode, ProjectSnapshot, Provenance, Source,
        SourceMetadata, Status, Window, RULES_VERSION,
    },
    solana::{decode, RpcClient},
    store::{Captures, Conflict, ReviewReceipt, ReviewRequest, Store},
};
use anyhow::Result;
use axum::{
    extract::{
        rejection::{JsonRejection, QueryRejection},
        Path, Query, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    time::Duration,
};
use utoipa::{IntoParams, OpenApi, ToSchema};

#[derive(Clone)]
pub struct ApiState {
    pub store: Store,
    pub auth: AuthState,
    pub rpc: Option<RpcClient>,
    pub live_project_ids: BTreeSet<String>,
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/api/openapi.json", get(openapi))
        .route("/api/projects/{projectId}/snapshot", get(snapshot))
        .route("/api/projects/{projectId}/events/{eventId}", get(event))
        .route("/api/projects/{projectId}/stream", get(stream))
        .route("/api/projects/{projectId}/evidence", get(evidence))
        .route(
            "/api/projects/{projectId}/alerts/{alertId}/reviews",
            post(read_only),
        )
        .route(
            "/api/projects/{projectId}/control-attempts",
            post(read_only),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/snapshot",
            get(scoped_snapshot),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/events/{eventId}",
            get(scoped_event),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/stream",
            get(scoped_stream),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/evidence",
            get(scoped_evidence),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/alerts/{alertId}/reviews",
            post(review),
        )
        .route(
            "/api/organizations/{orgId}/projects/{projectId}/control-attempts",
            post(control_attempt),
        )
        .with_state(state)
}

#[derive(OpenApi)]
#[openapi(
    paths(
        snapshot,
        event,
        stream,
        evidence,
        scoped_snapshot,
        scoped_event,
        scoped_stream,
        scoped_evidence,
        review,
        control_attempt
    ),
    components(schemas(
        ProjectSnapshot,
        EventDetail,
        Evidence,
        AuditEvidence,
        EvidenceFormat,
        ErrorResponse,
        Revision,
        ReviewRequest,
        ReviewReceipt,
        ControlAttempt
    )),
    info(title = "ChainProof Solana API", version = "1.0.0")
)]
struct ApiDoc;

pub fn openapi_document() -> utoipa::openapi::OpenApi {
    let mut document = ApiDoc::openapi();
    document.merge(crate::auth::openapi_document());
    document
}

async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    Json(openapi_document())
}
async fn health() -> &'static str {
    "ok"
}
async fn ready(State(state): State<ApiState>) -> Result<&'static str, ApiError> {
    sqlx::query("SELECT 1 FROM projects LIMIT 1")
        .execute(&state.store.0)
        .await
        .map_err(anyhow::Error::from)?;
    Ok("ready")
}

#[derive(Debug)]
pub enum ApiError {
    Query(&'static str),
    NotFound,
    ReadOnly,
    Conflict,
    ReviewTransition,
    Unavailable,
    Auth(AuthError),
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ErrorResponse {
    code: &'static str,
    message: &'static str,
    request_id: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Auth(error) => return error.into_response(),
            Self::Query(message) => (StatusCode::BAD_REQUEST, "INVALID_QUERY", message),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "Resource unavailable in the requested scope",
            ),
            Self::ReadOnly => (
                StatusCode::FORBIDDEN,
                "READ_ONLY_MODE",
                "Public projects are read-only",
            ),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "IDEMPOTENCY_CONFLICT",
                "Request ID already has different content",
            ),
            Self::ReviewTransition => (
                StatusCode::CONFLICT,
                "INVALID_REVIEW_TRANSITION",
                "Review status must advance one step",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "TEMPORARILY_UNAVAILABLE",
                "Data is temporarily unavailable",
            ),
        };
        (
            status,
            Json(ErrorResponse {
                code,
                message,
                request_id: uuid::Uuid::new_v4().to_string(),
            }),
        )
            .into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast_ref::<Conflict>() {
            Some(Conflict::NotFound) => Self::NotFound,
            Some(Conflict::Idempotency) => Self::Conflict,
            Some(Conflict::ReviewTransition) => Self::ReviewTransition,
            _ => {
                tracing::error!(%error, "project API operation failed");
                Self::Unavailable
            }
        }
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error)
    }
}

#[derive(Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
struct SnapshotQuery {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    mode: Option<Mode>,
    scenario_id: Option<String>,
    as_of_slot: Option<String>,
    replay_step: Option<usize>,
}

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
struct EvidenceQuery {
    mode: Option<Mode>,
    scenario_id: Option<String>,
    as_of_slot: Option<String>,
    replay_step: Option<usize>,
    rules_version: Option<String>,
    format: Option<EvidenceFormat>,
}

#[derive(Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum EvidenceFormat {
    Json,
    Csv,
}

struct View {
    snapshot: ProjectSnapshot,
    raw: BTreeMap<String, Value>,
    invoices: Vec<Invoice>,
}

async fn view(
    state: &ApiState,
    project_id: &str,
    public: bool,
    query: SnapshotQuery,
    include_raw: bool,
) -> Result<View, ApiError> {
    if query
        .from
        .zip(query.to)
        .is_some_and(|(from, to)| from >= to)
    {
        return Err(ApiError::Query("from must precede to"));
    }
    let slot = query
        .as_of_slot
        .map(|slot| {
            if slot.is_empty() || !slot.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ApiError::Query("invalid slot"));
            }
            slot.parse::<u64>()
                .map_err(|_| ApiError::Query("invalid slot"))
        })
        .transpose()?;
    state
        .store
        .project(project_id, public)
        .await?
        .ok_or(ApiError::NotFound)?;
    let selected_mode = match query.mode {
        Some(mode) => Some(mode),
        None if query.scenario_id.is_some() || query.replay_step.is_some() => Some(Mode::Replay),
        None if state.live_project_ids.contains(project_id)
            || state.store.has_verified_live_history(project_id).await? =>
        {
            Some(Mode::Live)
        }
        None => None,
    };
    let fixture = if selected_mode != Some(Mode::Live) {
        state
            .store
            .fixture(project_id, query.scenario_id.as_deref(), public)
            .await?
    } else {
        None
    };
    let mode = selected_mode.unwrap_or(if fixture.is_some() {
        Mode::Replay
    } else {
        Mode::Live
    });
    let window = Window {
        from: query.from,
        to: query.to,
    };
    match mode {
        Mode::Replay => {
            if slot.is_some() && query.replay_step.is_some() {
                return Err(ApiError::Query("choose a replay step or a slot"));
            }
            let fixture = fixture.ok_or(ApiError::NotFound)?;
            let replay = fixture
                .view(query.replay_step, slot, window)
                .map_err(|error| {
                    tracing::debug!(%error, "replay view rejected");
                    ApiError::Query("request is outside the available replay range")
                })?;
            Ok(View {
                snapshot: replay.snapshot,
                raw: if include_raw {
                    replay.raw
                } else {
                    BTreeMap::new()
                },
                invoices: replay.invoices,
            })
        }
        Mode::Live => {
            if query.replay_step.is_some() || query.scenario_id.is_some() {
                return Err(ApiError::Query("live query contains replay selectors"));
            }
            if let Some(slot) = slot {
                let latest = state
                    .store
                    .read_live(project_id, public, Window::default(), None, false)
                    .await?;
                if latest
                    .snapshot
                    .as_of_slot
                    .as_deref()
                    .and_then(|slot| slot.parse::<u64>().ok())
                    .is_none_or(|latest| slot > latest)
                {
                    return Err(ApiError::Query(
                        "requested slot exceeds verified source ranges",
                    ));
                }
            }
            let mut data = state
                .store
                .read_live(project_id, public, window, slot, include_raw)
                .await?;
            if public {
                for alert in &mut data.snapshot.alerts {
                    // The demonstration review is published verbatim. Other operator notes remain private.
                    const TRANSFER_ALERT: &str = "devnet:36cPRmT77ZqTMX59MWmfTBQx66WCHdik8CYqREfyVrezHVSubDMTKqnzpWHfrU8aXtVMVGGNUDnVQvqqwT6dpCQ8:0:outer:program_upgrade_authority_transferred";
                    const PUBLIC_REASON: &str = "예정된 Squads Vault 이전입니다. Devnet 확정 거래와 Vault PDA 및 2-of-3·24시간 설정을 대조했습니다.";
                    if project_id != "busan-demo"
                        || alert.alert_id != TRANSFER_ALERT
                        || alert.review_status != domain::ReviewStatus::Resolved
                        || alert.review_reason.as_deref() != Some(PUBLIC_REASON)
                    {
                        alert.review_reason = None;
                    }
                }
                for event in data
                    .snapshot
                    .events
                    .iter_mut()
                    .filter(|event| event.source == Source::Preflight)
                {
                    event.evidence.details.clear();
                }
            }
            Ok(View {
                snapshot: data.snapshot,
                raw: data.raw,
                invoices: data.invoices,
            })
        }
    }
}

fn query<T>(input: Result<Query<T>, QueryRejection>) -> Result<T, ApiError> {
    input
        .map(|Query(query)| query)
        .map_err(|_| ApiError::Query("invalid query parameters"))
}

#[utoipa::path(get, path="/api/projects/{projectId}/snapshot", params(("projectId" = String, Path), SnapshotQuery),
    responses((status=200, body=ProjectSnapshot), (status=400, body=ErrorResponse), (status=404, body=ErrorResponse), (status=503, body=ErrorResponse)))]
async fn snapshot(
    State(state): State<ApiState>,
    Path(project): Path<String>,
    input: Result<Query<SnapshotQuery>, QueryRejection>,
) -> Result<Json<ProjectSnapshot>, ApiError> {
    Ok(Json(
        view(&state, &project, true, query(input)?, false)
            .await?
            .snapshot,
    ))
}

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/snapshot",
    params(("orgId" = String, Path), ("projectId" = String, Path), SnapshotQuery),
    responses((status=200, body=ProjectSnapshot), (status=400, body=ErrorResponse), (status=401, body=ErrorResponse), (status=403, body=ErrorResponse), (status=404, body=ErrorResponse)))]
async fn scoped_snapshot(
    State(state): State<ApiState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
    input: Result<Query<SnapshotQuery>, QueryRejection>,
) -> Result<Json<ProjectSnapshot>, ApiError> {
    state
        .auth
        .authorize_project(&headers, &org, &project, "view")
        .await?;
    Ok(Json(
        view(&state, &project, false, query(input)?, false)
            .await?
            .snapshot,
    ))
}

async fn event_at(
    state: &ApiState,
    project: &str,
    event_id: &str,
    public: bool,
    input: SnapshotQuery,
) -> Result<Json<EventDetail>, ApiError> {
    let view = view(state, project, public, input, true).await?;
    let mut detail = view
        .snapshot
        .events
        .into_iter()
        .find(|event| event.event_id == event_id)
        .ok_or(ApiError::NotFound)?;
    detail.raw_transaction = view.raw.get(event_id).cloned();
    Ok(Json(detail))
}

#[utoipa::path(get, path="/api/projects/{projectId}/events/{eventId}", params(("projectId" = String, Path), ("eventId" = String, Path), SnapshotQuery),
    responses((status=200, body=EventDetail), (status=400, body=ErrorResponse), (status=404, body=ErrorResponse)))]
async fn event(
    State(state): State<ApiState>,
    Path((project, event)): Path<(String, String)>,
    input: Result<Query<SnapshotQuery>, QueryRejection>,
) -> Result<Json<EventDetail>, ApiError> {
    event_at(&state, &project, &event, true, query(input)?).await
}

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/events/{eventId}",
    params(("orgId" = String, Path), ("projectId" = String, Path), ("eventId" = String, Path), SnapshotQuery),
    responses((status=200, body=EventDetail), (status=401, body=ErrorResponse), (status=403, body=ErrorResponse), (status=404, body=ErrorResponse)))]
async fn scoped_event(
    State(state): State<ApiState>,
    Path((org, project, event)): Path<(String, String, String)>,
    headers: HeaderMap,
    input: Result<Query<SnapshotQuery>, QueryRejection>,
) -> Result<Json<EventDetail>, ApiError> {
    state
        .auth
        .authorize_project(&headers, &org, &project, "view")
        .await?;
    event_at(&state, &project, &event, false, query(input)?).await
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Revision {
    project_id: String,
    revision: String,
}

async fn revision_stream(
    state: ApiState,
    project: String,
    access: Option<(String, HeaderMap)>,
) -> Result<Response, ApiError> {
    let public = access.is_none();
    let initial = state
        .store
        .revision(&project, public)
        .await?
        .ok_or(ApiError::NotFound)?;
    let events = async_stream::stream! {
        let mut revision = initial;
        yield revision_event(&project, revision);
        let mut timer = tokio::time::interval(Duration::from_secs(2));
        let mut heartbeat = tokio::time::Instant::now();
        timer.tick().await;
        loop {
            timer.tick().await;
            if let Some((org, headers)) = &access {
                if state.auth.revalidate_project(headers, org, &project, "view").await.is_err() { break; }
            }
            let Ok(Some(current)) = state.store.revision(&project, public).await else { break; };
            if current > revision {
                revision = current;
                yield revision_event(&project, revision);
            }
            if heartbeat.elapsed() >= Duration::from_secs(12) {
                heartbeat = tokio::time::Instant::now();
                if let Ok((Some(slot), last_success)) = state.store.coverage_heartbeat(&project).await {
                    yield Ok(Event::default().event("heartbeat").json_data(json!({
                        "projectId": project, "revision": revision.to_string(),
                        "lastVerifiedSlot": slot, "lastRpcSuccessAt": last_success,
                    })).expect("heartbeat serializes"));
                }
            }
        }
    };
    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::new())
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", "no".parse().expect("static header"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-cache, no-store".parse().expect("static header"),
    );
    Ok(response)
}

fn revision_event(project: &str, revision: i64) -> Result<Event, Infallible> {
    let id = revision.to_string();
    Ok(Event::default()
        .event("revision")
        .id(id.clone())
        .json_data(Revision {
            project_id: project.to_string(),
            revision: id,
        })
        .expect("revision serializes"))
}

#[utoipa::path(get, path="/api/projects/{projectId}/stream", params(("projectId" = String, Path)),
    responses((status=200, description="Revision notification SSE", body=String, content_type="text/event-stream"), (status=404, body=ErrorResponse)))]
async fn stream(
    State(state): State<ApiState>,
    Path(project): Path<String>,
) -> Result<Response, ApiError> {
    revision_stream(state, project, None).await
}

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/stream", params(("orgId" = String, Path), ("projectId" = String, Path)),
    responses((status=200, description="Revision notification SSE", body=String, content_type="text/event-stream"), (status=401, body=ErrorResponse), (status=404, body=ErrorResponse)))]
async fn scoped_stream(
    State(state): State<ApiState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    state
        .auth
        .authorize_project(&headers, &org, &project, "view")
        .await?;
    revision_stream(state, project, Some((org, headers))).await
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct AuditEvidence {
    schema_version: u8,
    rules_version: &'static str,
    project_id: String,
    cluster: String,
    mode: Mode,
    scenario_id: Option<String>,
    replay_step: Option<usize>,
    as_of_slot: Option<String>,
    provenance: Option<Provenance>,
    programs: Vec<domain::Program>,
    vault_account: String,
    vault_verification: Option<domain::VaultVerification>,
    program_upgrade_authority: domain::ProgramUpgradeAuthority,
    coverage: domain::Coverage,
    summary: domain::Summary,
    spend_limits: Vec<domain::SpendLimit>,
    invoices: Vec<Invoice>,
    alerts: Vec<domain::Alert>,
    events: Vec<EventDetail>,
}

#[utoipa::path(get, path="/api/projects/{projectId}/evidence", params(("projectId" = String, Path), EvidenceQuery),
    responses((status=200, content((AuditEvidence = "application/json"), (String = "text/csv"))), (status=400, body=ErrorResponse), (status=404, body=ErrorResponse)))]
async fn evidence(
    State(state): State<ApiState>,
    Path(project): Path<String>,
    input: Result<Query<EvidenceQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    export(&state, &project, true, query(input)?).await
}

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/evidence",
    params(("orgId" = String, Path), ("projectId" = String, Path), EvidenceQuery),
    responses((status=200, content((AuditEvidence = "application/json"), (String = "text/csv"))), (status=401, body=ErrorResponse), (status=403, body=ErrorResponse), (status=404, body=ErrorResponse)))]
async fn scoped_evidence(
    State(state): State<ApiState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
    input: Result<Query<EvidenceQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    state
        .auth
        .authorize_project(&headers, &org, &project, "evidence")
        .await?;
    export(&state, &project, false, query(input)?).await
}

async fn export(
    state: &ApiState,
    project: &str,
    public: bool,
    input: EvidenceQuery,
) -> Result<Response, ApiError> {
    if input
        .rules_version
        .as_deref()
        .is_some_and(|version| version != RULES_VERSION)
    {
        return Err(ApiError::Query("unsupported rules version"));
    }
    if input.as_of_slot.is_some() == input.replay_step.is_some() {
        return Err(ApiError::Query("choose a replay step or a slot"));
    }
    let View {
        snapshot,
        raw,
        mut invoices,
    } = view(
        state,
        project,
        public,
        SnapshotQuery {
            mode: input
                .mode
                .or(input.scenario_id.as_ref().map(|_| Mode::Replay)),
            scenario_id: input.scenario_id,
            as_of_slot: input.as_of_slot,
            replay_step: input.replay_step,
            ..Default::default()
        },
        true,
    )
    .await?;
    let mut events = snapshot.events;
    for event in &mut events {
        event.raw_transaction = raw.get(&event.event_id).cloned();
    }
    invoices.retain(|invoice| {
        events
            .iter()
            .any(|event| event.payment_id.as_ref() == Some(&invoice.payment_id))
    });
    invoices.sort_by(|left, right| {
        (&left.payment_id, left.version).cmp(&(&right.payment_id, right.version))
    });
    let data = AuditEvidence {
        schema_version: snapshot.schema_version,
        rules_version: RULES_VERSION,
        project_id: snapshot.project_id,
        cluster: snapshot.cluster,
        mode: snapshot.mode,
        scenario_id: snapshot.scenario_id,
        replay_step: snapshot.replay_step,
        as_of_slot: snapshot.as_of_slot,
        provenance: snapshot.provenance,
        programs: snapshot.programs,
        vault_account: snapshot.vault_account,
        vault_verification: snapshot.vault_verification,
        program_upgrade_authority: snapshot.program_upgrade_authority,
        coverage: snapshot.coverage,
        summary: snapshot.summary,
        spend_limits: snapshot.spend_limits,
        invoices,
        alerts: snapshot.alerts,
        events,
    };
    match input.format.unwrap_or(EvidenceFormat::Json) {
        EvidenceFormat::Json => Ok((
            [(
                header::CONTENT_DISPOSITION,
                "attachment; filename=evidence.json",
            )],
            Json(data),
        )
            .into_response()),
        EvidenceFormat::Csv => {
            let body = csv_export(&data)?;
            Ok((
                [
                    (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
                    (
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=review.csv",
                    ),
                ],
                body,
            )
                .into_response())
        }
    }
}

fn csv_export(data: &AuditEvidence) -> Result<Vec<u8>> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record([
        "cluster",
        "projectId",
        "rulesVersion",
        "asOfSlot",
        "complete",
        "program",
        "eventId",
        "kind",
        "status",
        "source",
        "finality",
        "provenance",
        "slot",
        "signature",
        "instructionIndex",
        "innerInstructionIndex",
        "approvalId",
        "paymentId",
        "documentHash",
        "mint",
        "amountRaw",
        "decimals",
        "recipientAccount",
        "reconciliation",
        "reasonCode",
        "proposalSignature",
        "approvalSignature",
        "programUpgradeStatus",
        "programUpgradeAuthority",
        "programUpgradeObservationSlot",
        "programUpgradeProvenance",
        "vaultVerificationStatus",
        "vaultComparisonSlot",
        "vaultLedgerBalanceRaw",
        "vaultObservedBalanceRaw",
    ])?;
    let upgrade = &data.program_upgrade_authority;
    let upgrade_status = enum_text(upgrade.status)?;
    let upgrade_provenance = upgrade
        .provenance
        .map(enum_text)
        .transpose()?
        .unwrap_or_default();
    let vault = data.vault_verification.as_ref();
    let vault_status = vault
        .map(|proof| enum_text(proof.status))
        .transpose()?
        .unwrap_or_default();
    for event in &data.events {
        let transaction = event.transaction.as_ref();
        writer.write_record([
            csv_text(&data.cluster),
            csv_text(&data.project_id),
            data.rules_version.to_string(),
            data.as_of_slot.clone().unwrap_or_default(),
            data.coverage.complete.to_string(),
            data.programs
                .first()
                .map(|program| csv_text(&program.address))
                .unwrap_or_default(),
            csv_text(&event.event_id),
            enum_text(event.kind)?,
            enum_text(event.status)?,
            enum_text(event.source)?,
            event
                .finality
                .map(enum_text)
                .transpose()?
                .unwrap_or_default(),
            enum_text(event.source_metadata.provenance)?,
            transaction
                .map(|value| value.slot.to_string())
                .unwrap_or_default(),
            transaction
                .map(|value| csv_text(&value.signature))
                .unwrap_or_default(),
            transaction
                .map(|value| value.instruction_index.to_string())
                .unwrap_or_default(),
            transaction
                .and_then(|value| value.inner_instruction_index.map(|index| index.to_string()))
                .unwrap_or_default(),
            csv_nullable(&event.approval_id),
            csv_nullable(&event.payment_id),
            csv_nullable(&event.evidence.document_hash),
            event
                .amount
                .as_ref()
                .map(|value| csv_text(&value.mint))
                .unwrap_or_default(),
            event
                .amount
                .as_ref()
                .map(|value| value.amount_raw.clone())
                .unwrap_or_default(),
            event
                .amount
                .as_ref()
                .map(|value| value.decimals.to_string())
                .unwrap_or_default(),
            csv_nullable(&event.recipient_account),
            event
                .reconciliation
                .map(|result| result.code().to_string())
                .unwrap_or_default(),
            csv_nullable(&event.reason_code),
            event
                .evidence
                .proposal_transaction
                .as_ref()
                .map(|reference| csv_text(&reference.signature))
                .unwrap_or_default(),
            event
                .evidence
                .approval_transaction
                .as_ref()
                .map(|reference| csv_text(&reference.signature))
                .unwrap_or_default(),
            upgrade_status.clone(),
            csv_nullable(&upgrade.authority),
            upgrade.observed_slot.clone().unwrap_or_default(),
            upgrade_provenance.clone(),
            vault_status.clone(),
            vault
                .map(|proof| proof.comparison_slot.clone())
                .unwrap_or_default(),
            vault
                .and_then(|proof| proof.ledger_balance.as_ref())
                .map(|amount| amount.amount_raw.clone())
                .unwrap_or_default(),
            vault
                .map(|proof| proof.observed_balance.amount_raw.clone())
                .unwrap_or_default(),
        ])?;
    }
    writer.flush()?;
    writer
        .into_inner()
        .map_err(|error| error.into_error().into())
}

fn csv_nullable(value: &Option<String>) -> String {
    value.as_deref().map(csv_text).unwrap_or_default()
}

fn csv_text(value: &str) -> String {
    if value
        .trim_start_matches([' ', '\t', '\r', '\n'])
        .starts_with(['=', '+', '-', '@'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        format!("'{value}")
    } else {
        value.to_owned()
    }
}

fn enum_text(value: impl Serialize) -> Result<String> {
    Ok(serde_json::to_value(value)?
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

async fn read_only() -> ApiError {
    ApiError::ReadOnly
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/alerts/{alertId}/reviews",
    params(("orgId" = String, Path), ("projectId" = String, Path), ("alertId" = String, Path)), request_body=ReviewRequest,
    responses((status=200, body=ReviewReceipt), (status=401, body=ErrorResponse), (status=403, body=ErrorResponse), (status=404, body=ErrorResponse), (status=409, body=ErrorResponse)))]
async fn review(
    State(state): State<ApiState>,
    Path((org, project, alert)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Result<Json<ReviewRequest>, JsonRejection>,
) -> Result<Json<ReviewReceipt>, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::Query("invalid review request"))?;
    if !valid_id(&body.request_id) || body.reason.trim().is_empty() || body.reason.len() > 1000 {
        return Err(ApiError::Query("request ID and review reason are required"));
    }
    let mut tx = state.store.0.begin().await.map_err(anyhow::Error::from)?;
    let principal = state
        .auth
        .authorize_project_write(&mut tx, &headers, &org, &project, "review")
        .await?;
    let receipt = Store::save_review(&mut tx, &project, &alert, &principal.user_id, &body).await?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    Ok(Json(receipt))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ControlAttempt {
    request_id: String,
    approval_id: String,
    reason_code: String,
    observed_at: DateTime<Utc>,
    signature: Option<String>,
    kind: Option<Kind>,
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/control-attempts", params(("orgId" = String, Path), ("projectId" = String, Path)),
    request_body=ControlAttempt,
    responses((status=200, body=EventDetail), (status=401, body=ErrorResponse), (status=403, body=ErrorResponse), (status=404, body=ErrorResponse), (status=409, body=ErrorResponse)))]
async fn control_attempt(
    State(state): State<ApiState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
    body: Result<Json<ControlAttempt>, JsonRejection>,
) -> Result<Json<EventDetail>, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::Query("invalid control attempt"))?;
    if !valid_id(&body.request_id)
        || !valid_id(&body.approval_id)
        || !valid_id(&body.reason_code)
        || body
            .signature
            .as_deref()
            .is_some_and(|signature| !valid_base58(signature, 64))
        || body.kind.is_some_and(|kind| {
            !matches!(kind, Kind::Payment | Kind::Issuance | Kind::AuthorityChange)
        })
    {
        return Err(ApiError::Query("invalid control attempt identifiers"));
    }
    state
        .auth
        .authorize_cli(&headers, &org, &project, "execute")
        .await?;
    let mut proof = Evidence::default();
    let mut verified = None;
    if let Some(signature) = &body.signature {
        let config = state
            .store
            .project(&project, false)
            .await?
            .ok_or(ApiError::NotFound)?;
        let rpc = state.rpc.as_ref().ok_or(ApiError::Unavailable)?;
        let mut found = rpc.transaction(signature, Finality::Finalized).await?;
        if found.is_none() {
            found = rpc.transaction(signature, Finality::Confirmed).await?;
        }
        proof.details.push(match &found {
            Some(capture) => format!(
                "RPC observed supplied signature at {}",
                capture.finality.as_str()
            ),
            None => {
                "RPC did not return the supplied signature at confirmed or finalized commitment"
                    .into()
            }
        });
        if let Some(capture) = found {
            let provenance = if config.cluster == "devnet" {
                Provenance::DevnetRpc
            } else {
                Provenance::LocalnetRpc
            };
            let events = decode(&config, &capture, provenance)?;
            if events.is_empty() {
                return Err(ApiError::Query(
                    "signature does not reference a project event",
                ));
            }
            verified = Some(Captures {
                transaction: capture,
                events,
            });
        }
    }
    let event = EventDetail {
        event_id: format!("preflight:{}", body.request_id),
        kind: body.kind.unwrap_or(Kind::Payment),
        status: Status::Rejected,
        source: Source::Preflight,
        finality: None,
        transaction: None,
        approval_id: Some(body.approval_id.clone()),
        payment_id: None,
        category_id: None,
        amount: None,
        source_account: None,
        recipient_account: None,
        reason_code: Some(body.reason_code.clone()),
        reconciliation: None,
        occurred_at: None,
        observed_at: body.observed_at,
        source_metadata: SourceMetadata {
            provenance: Provenance::OperatorPreflight,
            observed_at: body.observed_at,
        },
        evidence: proof,
        raw_transaction: None,
    };
    let mut tx = state.store.0.begin().await.map_err(anyhow::Error::from)?;
    let actor = state
        .auth
        .authorize_cli_write(&mut tx, &headers, &org, &project, "execute")
        .await?;
    let event = Store::save_attempt(
        &mut tx,
        &project,
        &body.request_id,
        json!({"actor": actor, "request": body}),
        event,
        verified,
    )
    .await?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    Ok(Json(event))
}

fn valid_id(input: &str) -> bool {
    !input.is_empty()
        && input.len() <= 128
        && input
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:".contains(&byte))
}
