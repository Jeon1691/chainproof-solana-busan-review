INSERT INTO users (id, active) VALUES ('system:role-expiry', false);

ALTER TABLE role_grants
    ADD COLUMN recorded_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    ADD COLUMN expiry_processed_at timestamptz,
    ADD UNIQUE (organization_id, project_id, id, ends_at);

-- Earlier team and wallet membership state is not available for historical expirations.
-- Scheduled expirations on existing grants are tracked from this migration forward.
ALTER TABLE role_grants ALTER COLUMN recorded_at SET DEFAULT clock_timestamp();

CREATE INDEX role_grants_expiry_due ON role_grants (organization_id, ends_at, id)
    WHERE expiry_processed_at IS NULL AND ends_at IS NOT NULL AND isfinite(ends_at)
      AND (revoked_at IS NULL OR revoked_at >= ends_at)
      AND recorded_at < ends_at;

ALTER TABLE onchain_role_followups
    ALTER COLUMN permission_change_id DROP NOT NULL,
    ADD COLUMN expired_grant_id text,
    ADD COLUMN expired_at timestamptz,
    ADD CHECK ((expired_grant_id IS NULL) = (expired_at IS NULL)),
    ADD CHECK (num_nonnulls(permission_change_id, expired_grant_id) = 1),
    ADD FOREIGN KEY (organization_id, project_id, expired_grant_id, expired_at)
        REFERENCES role_grants (organization_id, project_id, id, ends_at),
    ADD UNIQUE (organization_id, project_id, expired_at, user_id, role, wallet);
