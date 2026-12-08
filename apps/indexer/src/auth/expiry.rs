use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use sqlx::PgConnection;

use super::{
    followups::{self, Affected, LossSource, WalletRole},
    lock_organization, AuthError, AuthState,
};

pub(super) const ACTOR: &str = "system:role-expiry";

#[derive(sqlx::FromRow)]
struct ExpiringGrant {
    id: String,
    user_id: Option<String>,
    team_id: Option<String>,
    project_id: Option<String>,
    scope_team_id: Option<String>,
    role: String,
    ends_at: DateTime<Utc>,
    applies_to_project: bool,
}

// Keep this predicate aligned with the partial index for pending expirations.
const DUE: &str = "g.expiry_processed_at IS NULL AND g.ends_at IS NOT NULL AND isfinite(g.ends_at)
    AND (g.revoked_at IS NULL OR g.revoked_at >= g.ends_at)
    AND g.recorded_at < g.ends_at";

impl AuthState {
    pub async fn run_role_expiries(self) {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if let Err(error) = self.sweep_role_expiries().await {
                tracing::error!(?error, "temporary role expiry sweep failed");
            }
        }
    }

    pub async fn sweep_role_expiries(&self) -> Result<(), AuthError> {
        let organizations: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT DISTINCT g.organization_id FROM role_grants g
             WHERE {DUE} AND g.ends_at <= statement_timestamp() ORDER BY g.organization_id"
        ))
        .fetch_all(&self.pool)
        .await?;
        let mut failure = None;
        for org in organizations {
            if let Err(error) = self.sweep_organization(&org).await {
                tracing::error!(organization_id = %org, ?error, "could not record role expirations");
                failure = Some(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    async fn sweep_organization(&self, org: &str) -> Result<(), AuthError> {
        let mut tx = self.pool.begin().await?;
        lock_organization(&mut tx, org).await?;
        record_due(&mut tx, org).await?;
        tx.commit().await?;
        Ok(())
    }
}

// Call while holding the organization lock and before changing any role, membership or wallet link.
// The returned database timestamp is also the effective time of that change.
pub(super) async fn record_due(
    conn: &mut PgConnection,
    org: &str,
) -> Result<DateTime<Utc>, AuthError> {
    let at = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *conn)
        .await?;
    let grants = sqlx::query_as::<_, ExpiringGrant>(&format!(
        "SELECT g.id, g.user_id, g.team_id, g.project_id, g.scope_team_id, g.role, g.ends_at,
                (g.team_id IS NULL OR EXISTS (
                    SELECT 1 FROM project_teams p WHERE p.organization_id=g.organization_id
                    AND p.project_id=g.project_id AND p.team_id=g.team_id
                )) AS applies_to_project
         FROM role_grants g WHERE {DUE} AND g.organization_id=$1 AND g.ends_at <= $2
         ORDER BY g.ends_at,g.id"
    ))
    .bind(org)
    .bind(at)
    .fetch_all(&mut *conn)
    .await?;

    for grant in grants {
        let mut followup_ids = Vec::new();
        if let Some(role) = WalletRole::parse(&grant.role).filter(|_| grant.applies_to_project) {
            let scope = Affected {
                user: grant.user_id.as_deref(),
                team: grant.team_id.as_deref(),
                project: grant.project_id.as_deref(),
                role: Some(role),
            };
            // PostgreSQL stores timestamptz to microsecond precision. Evaluate both sides of
            // the same boundary so successor grants starting at ends_at take effect immediately.
            let prior = grant
                .ends_at
                .checked_sub_signed(TimeDelta::microseconds(1))
                .ok_or(AuthError::UNAVAILABLE)?;
            let before = followups::effective_wallet_roles(conn, org, &scope, prior).await?;
            let after = followups::effective_wallet_roles(conn, org, &scope, grant.ends_at).await?;
            followup_ids = followups::record_losses(
                conn,
                org,
                LossSource::ExpiredGrant {
                    id: &grant.id,
                    at: grant.ends_at,
                },
                &before,
                &after,
            )
            .await?;
        }
        sqlx::query(
            "INSERT INTO auth_audit (organization_id, actor_id, action, subject_id, details, occurred_at)
             VALUES ($1,$2,'permission.expire',$3,$4,$5)",
        )
        .bind(org)
        .bind(ACTOR)
        .bind(&grant.id)
        .bind(json!({
            "projectId": grant.project_id, "userId": grant.user_id, "teamId": grant.team_id,
            "scopeTeamId": grant.scope_team_id, "role": grant.role, "expiredAt": grant.ends_at,
            "onchainActionPending": !followup_ids.is_empty(), "onchainFollowupIds": followup_ids,
        }))
        .bind(grant.ends_at)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE role_grants SET expiry_processed_at=$3 WHERE organization_id=$1 AND id=$2",
        )
        .bind(org)
        .bind(&grant.id)
        .bind(at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(at)
}
