use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgConnection;
use utoipa::ToSchema;

use super::{
    audit, check_project, digest, ensure_membership, expiry, followups, lock_organization,
    random_token, resolve_roles, valid_id, AuthError, AuthState,
};

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChangeRequest {
    request_id: String,
    reason: String,
    change: Change,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Change {
    CreateTeam {
        team_id: String,
        name: String,
        parent_id: Option<String>,
    },
    OrganizationMembership {
        user_id: String,
        active: bool,
    },
    TeamMembership {
        team_id: String,
        user_id: String,
        active: bool,
    },
    ProjectTeam {
        project_id: String,
        team_id: String,
        active: bool,
    },
    GrantRole {
        user_id: Option<String>,
        team_id: Option<String>,
        scope_team_id: Option<String>,
        project_id: Option<String>,
        role: String,
        starts_at: Option<DateTime<Utc>>,
        ends_at: Option<DateTime<Utc>>,
    },
    RevokeRole {
        grant_id: String,
    },
}

#[derive(sqlx::FromRow)]
struct StoredChange {
    requested_by: String,
    reason: String,
    payload: Value,
    approved_by: Option<String>,
}

#[derive(sqlx::FromRow)]
struct GrantScope {
    user_id: Option<String>,
    team_id: Option<String>,
    project_id: Option<String>,
}

#[utoipa::path(get, path="/api/organizations/{orgId}/administration", params(("orgId" = String, Path)),
    responses((status=200, body=Value), (status=401), (status=403), (status=404)))]
pub(super) async fn administration(
    State(state): State<AuthState>,
    Path(org): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    let mut conn = state.pool.acquire().await?;
    let principal = state.principal(&mut conn, &headers).await?;
    ensure_membership(&mut conn, &principal.user_id, &org).await?;
    let roles = resolve_roles(&mut conn, &principal.user_id, &org, None).await?;
    let team_scopes = team_scopes(&mut conn, &org, &principal.user_id).await?;
    let project_scopes = project_scopes(&mut conn, &org, &principal.user_id).await?;
    let full = roles.iter().any(|role| role == "org_admin");
    if !full && team_scopes.is_empty() && project_scopes.is_empty() {
        return Err(AuthError::FORBIDDEN);
    }
    let value: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
         'teams', COALESCE((SELECT jsonb_agg(jsonb_build_object('id',t.id,'name',t.name,'parentId',t.parent_id) ORDER BY t.id)
           FROM teams t WHERE t.organization_id=$1 AND ($2 OR t.id=ANY($3))), '[]'),
         'members', COALESCE((SELECT jsonb_agg(jsonb_build_object('userId',m.user_id,'active',m.active) ORDER BY m.user_id)
           FROM organization_memberships m WHERE m.organization_id=$1 AND ($2 OR EXISTS(
             SELECT 1 FROM team_memberships tm WHERE tm.organization_id=$1 AND tm.user_id=m.user_id AND tm.team_id=ANY($3))
             OR EXISTS(SELECT 1 FROM role_grants g WHERE g.organization_id=$1 AND g.user_id=m.user_id AND g.project_id=ANY($4)))), '[]'),
         'projects', COALESCE((SELECT jsonb_agg(project_id ORDER BY project_id) FROM identity_projects
           WHERE organization_id=$1 AND ($2 OR project_id=ANY($4))), '[]'),
         'teamMemberships', COALESCE((SELECT jsonb_agg(jsonb_build_object('teamId',team_id,'userId',user_id,'active',active))
           FROM team_memberships WHERE organization_id=$1 AND ($2 OR team_id=ANY($3))), '[]'),
         'projectTeams', COALESCE((SELECT jsonb_agg(jsonb_build_object('teamId',team_id,'projectId',project_id))
           FROM project_teams WHERE organization_id=$1 AND ($2 OR team_id=ANY($3) OR project_id=ANY($4))), '[]'),
         'roleGrants', COALESCE((SELECT jsonb_agg(jsonb_build_object('id',id,'userId',user_id,'teamId',team_id,
             'projectId',project_id,'scopeTeamId',scope_team_id,'role',role,'startsAt',starts_at,'endsAt',ends_at,
             'revokedAt',revoked_at,'requestedBy',requested_by,'approvedBy',approved_by,'reason',reason) ORDER BY id)
           FROM role_grants WHERE organization_id=$1 AND ($2 OR project_id=ANY($4) OR scope_team_id=ANY($3))), '[]'),
         'changes', COALESCE((SELECT jsonb_agg(jsonb_build_object('requestId',id,'requestedBy',requested_by,
             'approvedBy',approved_by,'reason',reason,'change',payload,'requestedAt',requested_at,'appliedAt',applied_at) ORDER BY requested_at DESC)
           FROM (SELECT * FROM permission_changes WHERE organization_id=$1 AND ($2 OR requested_by=$5)
                 ORDER BY requested_at DESC LIMIT 100) pending), '[]'),
         'audit', COALESCE((SELECT jsonb_agg(jsonb_build_object('id',id::text,'actorId',actor_id,'action',action,
             'subjectId',subject_id,'details',details,'occurredAt',occurred_at) ORDER BY id DESC)
           FROM (SELECT * FROM auth_audit WHERE organization_id=$1 AND ($2 OR actor_id=$5)
                 ORDER BY id DESC LIMIT 100) log), '[]'))",
    ).bind(&org).bind(full).bind(team_scopes).bind(project_scopes).bind(&principal.user_id)
        .fetch_one(&mut *conn).await?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(value)))
}

#[utoipa::path(get, path="/api/organizations/{orgId}/projects/{projectId}/audit", params(("orgId" = String, Path), ("projectId" = String, Path)),
    responses((status=200, body=Value), (status=401), (status=403), (status=404)))]
pub(super) async fn project_audit(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    state
        .authorize_project(&headers, &org, &project, "audit")
        .await?;
    let value: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('audit',COALESCE(jsonb_agg(
           jsonb_build_object('id',id::text,'actorId',actor_id,'action',action,
             'subjectId',subject_id,'details',details,'occurredAt',occurred_at)
           ORDER BY id DESC),'[]'))
         FROM (SELECT * FROM auth_audit WHERE organization_id=$1 AND (
             details->>'projectId'=$2 OR
             (action IN ('cli.issue','cli.revoke') AND subject_id=$2) OR
             details#>>'{after,projectId}'=$2 OR
             details#>>'{before,project_id}'=$2
         ) ORDER BY id DESC LIMIT 100) log",
    )
    .bind(org)
    .bind(project)
    .fetch_one(&state.pool)
    .await?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(value)))
}

async fn team_scopes(
    conn: &mut PgConnection,
    org: &str,
    user: &str,
) -> Result<Vec<String>, AuthError> {
    Ok(sqlx::query_scalar(
        "SELECT scope_team_id FROM role_grants WHERE organization_id=$1 AND user_id=$2
         AND role='team_admin' AND revoked_at IS NULL AND starts_at <= clock_timestamp()
         AND (ends_at IS NULL OR ends_at > clock_timestamp())",
    )
    .bind(org)
    .bind(user)
    .fetch_all(conn)
    .await?)
}

async fn project_scopes(
    conn: &mut PgConnection,
    org: &str,
    user: &str,
) -> Result<Vec<String>, AuthError> {
    let projects: Vec<String> =
        sqlx::query_scalar("SELECT project_id FROM identity_projects WHERE organization_id=$1")
            .bind(org)
            .fetch_all(&mut *conn)
            .await?;
    let mut scopes = Vec::new();
    for project in projects {
        let roles = resolve_roles(conn, user, org, Some(&project)).await?;
        if roles.iter().any(|role| role == "project_admin") {
            scopes.push(project);
        }
    }
    Ok(scopes)
}

async fn authorize_change(
    conn: &mut PgConnection,
    org: &str,
    actor: &str,
    change: &Change,
    approving: bool,
) -> Result<(), AuthError> {
    ensure_membership(conn, actor, org).await?;
    let org_admin = resolve_roles(conn, actor, org, None)
        .await?
        .iter()
        .any(|role| role == "org_admin");
    let grant = if let Change::RevokeRole { grant_id } = change {
        Some(
            sqlx::query_as::<_, GrantScope>(
                "SELECT user_id,team_id,project_id FROM role_grants
             WHERE organization_id=$1 AND id=$2 AND revoked_at IS NULL",
            )
            .bind(org)
            .bind(grant_id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(AuthError::NOT_FOUND)?,
        )
    } else {
        None
    };

    let subject = match change {
        Change::OrganizationMembership {
            user_id,
            active: true,
        }
        | Change::TeamMembership {
            user_id,
            active: true,
            ..
        } => Some(user_id.as_str()),
        Change::GrantRole { user_id, .. } => user_id.as_deref(),
        _ => None,
    };
    if subject == Some(actor) {
        return Err(AuthError::FORBIDDEN);
    }
    let subject_team = match change {
        Change::GrantRole { team_id, .. } => team_id.as_deref(),
        Change::ProjectTeam {
            team_id,
            active: true,
            ..
        } => Some(team_id.as_str()),
        _ => None,
    };
    if let Some(team_id) = subject_team {
        let team_contains_actor: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM team_memberships WHERE organization_id=$1 AND team_id=$2 AND user_id=$3 AND active)",
        ).bind(org).bind(team_id).bind(actor).fetch_one(&mut *conn).await?;
        if team_contains_actor {
            return Err(AuthError::FORBIDDEN);
        }
    }
    if org_admin {
        return Ok(());
    }
    if approving {
        return Err(AuthError::FORBIDDEN);
    }
    match change {
        Change::TeamMembership { team_id, .. }
        | Change::CreateTeam {
            parent_id: Some(team_id),
            ..
        } => {
            if team_scopes(conn, org, actor).await?.contains(team_id) {
                return Ok(());
            }
        }
        Change::GrantRole {
            project_id: Some(project_id),
            role,
            ..
        } if role != "org_admin" && role != "team_admin" => {
            check_project(conn, actor, org, project_id, "admin").await?;
            return Ok(());
        }
        Change::RevokeRole { .. } => {
            if let Some(project_id) = grant.as_ref().and_then(|g| g.project_id.as_deref()) {
                check_project(conn, actor, org, project_id, "admin").await?;
                return Ok(());
            }
        }
        _ => {}
    }
    Err(AuthError::FORBIDDEN)
}

#[utoipa::path(post, path="/api/organizations/{orgId}/changes", params(("orgId" = String, Path)), request_body=ChangeRequest,
    responses((status=202, body=Value), (status=401), (status=403), (status=404)))]
pub(super) async fn request_change(
    State(state): State<AuthState>,
    Path(org): Path<String>,
    headers: HeaderMap,
    Json(input): Json<ChangeRequest>,
) -> Result<impl IntoResponse, AuthError> {
    if !valid_id(&input.request_id) || input.reason.trim().is_empty() || input.reason.len() > 1000 {
        return Err(AuthError::BAD_REQUEST);
    }
    state.csrf(&headers)?;
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &org).await?;
    let principal = state.principal(&mut tx, &headers).await?;
    authorize_change(&mut tx, &org, &principal.user_id, &input.change, false).await?;
    let payload = serde_json::to_value(&input.change).map_err(|_| AuthError::BAD_REQUEST)?;
    let inserted = sqlx::query(
        "INSERT INTO permission_changes (organization_id,id,requested_by,reason,payload)
         VALUES ($1,$2,$3,$4,$5) ON CONFLICT (organization_id,id) DO NOTHING",
    )
    .bind(&org)
    .bind(&input.request_id)
    .bind(&principal.user_id)
    .bind(&input.reason)
    .bind(&payload)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        let prior = load_change(&mut tx, &org, &input.request_id).await?;
        if prior.requested_by != principal.user_id
            || prior.reason != input.reason
            || prior.payload != payload
        {
            return Err(AuthError::CONFLICT);
        }
    } else {
        audit(
            &mut tx,
            &org,
            &principal.user_id,
            "permission.request",
            Some(&input.request_id),
            json!({"reason": input.reason, "change": payload}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"requestId":input.request_id})),
    ))
}

async fn load_change(
    conn: &mut PgConnection,
    org: &str,
    id: &str,
) -> Result<StoredChange, AuthError> {
    sqlx::query_as::<_, StoredChange>(
        "SELECT requested_by,reason,payload,approved_by FROM permission_changes WHERE organization_id=$1 AND id=$2",
    ).bind(org).bind(id).fetch_optional(conn).await?.ok_or(AuthError::NOT_FOUND)
}

#[utoipa::path(post, path="/api/organizations/{orgId}/changes/{requestId}/approve", params(("orgId" = String, Path), ("requestId" = String, Path)),
    responses((status=200, body=Value), (status=401), (status=403), (status=404)))]
pub(super) async fn approve_change(
    State(state): State<AuthState>,
    Path((org, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    state.csrf(&headers)?;
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &org).await?;
    let principal = state.principal(&mut tx, &headers).await?;
    ensure_membership(&mut tx, &principal.user_id, &org).await?;
    let change = load_change(&mut tx, &org, &id).await?;
    if change.requested_by == principal.user_id {
        return Err(AuthError::FORBIDDEN);
    }
    if let Some(approver) = change.approved_by {
        return if approver == principal.user_id {
            Ok(Json(json!({"requestId":id,"applied":true})))
        } else {
            Err(AuthError::CONFLICT)
        };
    }
    let operation: Change =
        serde_json::from_value(change.payload.clone()).map_err(|_| AuthError::UNAVAILABLE)?;
    authorize_change(&mut tx, &org, &principal.user_id, &operation, true).await?;
    authorize_change(&mut tx, &org, &change.requested_by, &operation, false).await?;
    let before = before_change(&mut tx, &org, &operation).await?;
    let affected = revocation_scope(&operation, &before);
    let at = expiry::record_due(&mut tx, &org).await?;
    let prior_roles = if let Some(scope) = &affected {
        Some(followups::effective_wallet_roles(&mut tx, &org, scope, at).await?)
    } else {
        None
    };
    apply_change(
        &mut tx,
        &org,
        &id,
        &change,
        &principal.user_id,
        &operation,
        at,
    )
    .await?;
    let followup_ids = match (affected, prior_roles) {
        (Some(scope), Some(prior)) => {
            let current = followups::effective_wallet_roles(&mut tx, &org, &scope, at).await?;
            followups::record_losses(
                &mut tx,
                &org,
                followups::LossSource::PermissionChange {
                    id: &id,
                    actor: &principal.user_id,
                },
                &prior,
                &current,
            )
            .await?
        }
        _ => Vec::new(),
    };
    sqlx::query(
        "UPDATE permission_changes SET approved_by=$3,applied_at=$4 WHERE organization_id=$1 AND id=$2",
    ).bind(&org).bind(&id).bind(&principal.user_id).bind(at).execute(&mut *tx).await?;
    sqlx::query(
        "UPDATE organizations SET authorization_revision=authorization_revision+1 WHERE id=$1",
    )
    .bind(&org)
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, &org, &principal.user_id, "permission.apply", Some(&id),
        json!({"requestedBy":change.requested_by,"reason":change.reason,"before":before,"after":change.payload,"onchainActionPending":!followup_ids.is_empty(),
               "onchainFollowupIds":followup_ids})).await?;
    tx.commit().await?;
    Ok(Json(json!({"requestId":id,"applied":true})))
}

async fn before_change(
    conn: &mut PgConnection,
    org: &str,
    change: &Change,
) -> Result<Value, AuthError> {
    let (sql, key, second) = match change {
        Change::OrganizationMembership { user_id, .. } => (
            "SELECT to_jsonb(m) FROM organization_memberships m WHERE organization_id=$1 AND user_id=$2 AND $3::text IS NULL",
            user_id, None,
        ),
        Change::TeamMembership { team_id,user_id,.. } => (
            "SELECT to_jsonb(m) FROM team_memberships m WHERE organization_id=$1 AND team_id=$2 AND user_id=$3",
            team_id, Some(user_id),
        ),
        Change::ProjectTeam { project_id,team_id,.. } => (
            "SELECT to_jsonb(p) FROM project_teams p WHERE organization_id=$1 AND project_id=$2 AND team_id=$3",
            project_id, Some(team_id),
        ),
        Change::RevokeRole { grant_id } => (
            "SELECT to_jsonb(g) FROM role_grants g WHERE organization_id=$1 AND id=$2 AND $3::text IS NULL",
            grant_id, None,
        ),
        _ => return Ok(Value::Null),
    };
    Ok(sqlx::query_scalar::<_, Value>(sql)
        .bind(org)
        .bind(key)
        .bind(second)
        .fetch_optional(conn)
        .await?
        .unwrap_or(Value::Null))
}

fn revocation_scope<'a>(change: &'a Change, before: &'a Value) -> Option<followups::Affected<'a>> {
    use followups::{Affected, WalletRole};

    let scope = match change {
        Change::OrganizationMembership {
            user_id,
            active: false,
        }
        | Change::TeamMembership {
            user_id,
            active: false,
            ..
        } => Affected {
            user: Some(user_id),
            ..Affected::default()
        },
        Change::ProjectTeam {
            team_id,
            project_id,
            active: false,
        } => Affected {
            team: Some(team_id),
            project: Some(project_id),
            ..Affected::default()
        },
        Change::RevokeRole { .. } => Affected {
            user: before.get("user_id").and_then(Value::as_str),
            team: before.get("team_id").and_then(Value::as_str),
            project: Some(before.get("project_id").and_then(Value::as_str)?),
            role: Some(WalletRole::parse(
                before.get("role").and_then(Value::as_str)?,
            )?),
        },
        _ => return None,
    };
    Some(scope)
}

async fn apply_change(
    conn: &mut PgConnection,
    org: &str,
    id: &str,
    request: &StoredChange,
    approver: &str,
    change: &Change,
    at: DateTime<Utc>,
) -> Result<(), AuthError> {
    match change {
        Change::CreateTeam {
            team_id,
            name,
            parent_id,
        } => {
            if !valid_id(team_id) || name.trim().is_empty() || name.len() > 200 {
                return Err(AuthError::BAD_REQUEST);
            }
            sqlx::query(
                "INSERT INTO teams (organization_id,id,name,parent_id) VALUES ($1,$2,$3,$4)",
            )
            .bind(org)
            .bind(team_id)
            .bind(name)
            .bind(parent_id)
            .execute(conn)
            .await?;
            Ok(())
        }
        Change::OrganizationMembership { user_id, active } => {
            sqlx::query(
                "INSERT INTO organization_memberships (organization_id,user_id,active) VALUES ($1,$2,$3)
                 ON CONFLICT (organization_id,user_id) DO UPDATE SET active=excluded.active",
            ).bind(org).bind(user_id).bind(active).execute(&mut *conn).await?;
            if !*active {
                sqlx::query(
                    "UPDATE role_grants SET revoked_at=$3
                             WHERE organization_id=$1 AND user_id=$2 AND revoked_at IS NULL",
                )
                .bind(org)
                .bind(user_id)
                .bind(at)
                .execute(&mut *conn)
                .await?;
                sqlx::query("UPDATE team_memberships SET active=false WHERE organization_id=$1 AND user_id=$2")
                    .bind(org).bind(user_id).execute(&mut *conn).await?;
                revoke_for(conn, org, Some(user_id), None, None).await?;
            }
            Ok(())
        }
        Change::TeamMembership {
            team_id,
            user_id,
            active,
        } => {
            if *active {
                ensure_membership(conn, user_id, org).await?;
            }
            sqlx::query(
                "INSERT INTO team_memberships (organization_id,team_id,user_id,active) VALUES ($1,$2,$3,$4)
                 ON CONFLICT (organization_id,team_id,user_id) DO UPDATE SET active=excluded.active",
            ).bind(org).bind(team_id).bind(user_id).bind(active).execute(&mut *conn).await?;
            if !*active {
                revoke_for(conn, org, Some(user_id), None, None).await?;
            }
            Ok(())
        }
        Change::ProjectTeam {
            project_id,
            team_id,
            active,
        } => {
            if *active {
                sqlx::query("INSERT INTO project_teams (organization_id,project_id,team_id) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING")
                    .bind(org).bind(project_id).bind(team_id).execute(&mut *conn).await?;
            } else {
                sqlx::query("DELETE FROM project_teams WHERE organization_id=$1 AND project_id=$2 AND team_id=$3")
                    .bind(org).bind(project_id).bind(team_id).execute(&mut *conn).await?;
                revoke_for(conn, org, None, Some(team_id), Some(project_id)).await?;
            }
            Ok(())
        }
        Change::GrantRole {
            user_id,
            team_id,
            scope_team_id,
            project_id,
            role,
            starts_at,
            ends_at,
        } => {
            if let Some(user) = user_id {
                ensure_membership(conn, user, org).await?;
            }
            if let (Some(team), Some(project)) = (team_id, project_id) {
                let linked: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM project_teams WHERE organization_id=$1 AND project_id=$2 AND team_id=$3)",
                ).bind(org).bind(project).bind(team).fetch_one(&mut *conn).await?;
                if !linked {
                    return Err(AuthError::NOT_FOUND);
                }
            }
            sqlx::query(
                "INSERT INTO role_grants (id,organization_id,user_id,team_id,scope_team_id,project_id,role,starts_at,ends_at,requested_by,approved_by,reason,recorded_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,COALESCE($8,$13),$9,$10,$11,$12,$13)",
            ).bind(id).bind(org).bind(user_id).bind(team_id).bind(scope_team_id).bind(project_id)
                .bind(role).bind(starts_at).bind(ends_at).bind(&request.requested_by).bind(approver)
                .bind(&request.reason).bind(at).execute(conn).await?;
            Ok(())
        }
        Change::RevokeRole { grant_id } => {
            let scope = sqlx::query_as::<_, GrantScope>(
                "UPDATE role_grants SET revoked_at=$3
                 WHERE organization_id=$1 AND id=$2 AND revoked_at IS NULL RETURNING user_id,team_id,project_id",
            ).bind(org).bind(grant_id).bind(at).fetch_optional(&mut *conn).await?.ok_or(AuthError::NOT_FOUND)?;
            revoke_for(
                conn,
                org,
                scope.user_id.as_deref(),
                scope.team_id.as_deref(),
                scope.project_id.as_deref(),
            )
            .await?;
            Ok(())
        }
    }
}

async fn revoke_for(
    conn: &mut PgConnection,
    org: &str,
    user: Option<&str>,
    team: Option<&str>,
    project: Option<&str>,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE service_tokens s SET revoked_at=clock_timestamp() WHERE s.organization_id=$1
         AND s.revoked_at IS NULL AND ($4::text IS NULL OR s.project_id=$4)
         AND (s.user_id=$2 OR EXISTS(SELECT 1 FROM team_memberships m WHERE m.organization_id=$1
             AND m.team_id=$3 AND m.user_id=s.user_id AND m.active))",
    )
    .bind(org)
    .bind(user)
    .bind(team)
    .bind(project)
    .execute(conn)
    .await?;
    Ok(())
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/service-tokens", params(("orgId" = String, Path), ("projectId" = String, Path)),
    responses((status=200, body=Value), (status=401), (status=403), (status=404)))]
pub(super) async fn issue_token(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, AuthError> {
    let mut tx = state.pool.begin().await?;
    let token = random_token();
    state.csrf(&headers)?;
    lock_organization(&mut tx, &org).await?;
    let actor = state.principal(&mut tx, &headers).await?;
    check_project(&mut tx, &actor.user_id, &org, &project, "view").await?;
    let permissions =
        super::permissions(&resolve_roles(&mut tx, &actor.user_id, &org, Some(&project)).await?);
    if !permissions.contains("request") && !permissions.contains("execute") {
        return Err(AuthError::FORBIDDEN);
    }
    let expires_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO service_tokens (token_hash,organization_id,project_id,user_id,expires_at)
         VALUES ($1,$2,$3,$4,clock_timestamp()+interval '15 minutes') RETURNING expires_at",
    )
    .bind(digest(&token))
    .bind(&org)
    .bind(&project)
    .bind(&actor.user_id)
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut tx,
        &org,
        &actor.user_id,
        "cli.issue",
        Some(&project),
        json!({"expiresAt":expires_at}),
    )
    .await?;
    tx.commit().await?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(json!({"token":token,"expiresAt":expires_at})),
    ))
}

#[utoipa::path(post, path="/api/organizations/{orgId}/projects/{projectId}/service-tokens/revoke", params(("orgId" = String, Path), ("projectId" = String, Path)),
    responses((status=204), (status=401), (status=403), (status=404)))]
pub(super) async fn revoke_tokens(
    State(state): State<AuthState>,
    Path((org, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, AuthError> {
    state.csrf(&headers)?;
    let mut tx = state.pool.begin().await?;
    lock_organization(&mut tx, &org).await?;
    let actor = state.principal(&mut tx, &headers).await?;
    check_project(&mut tx, &actor.user_id, &org, &project, "view").await?;
    revoke_for(&mut tx, &org, Some(&actor.user_id), None, Some(&project)).await?;
    audit(
        &mut tx,
        &org,
        &actor.user_id,
        "cli.revoke",
        Some(&project),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
