CREATE TABLE organizations (
    id text PRIMARY KEY,
    name text NOT NULL,
    discoverable boolean NOT NULL DEFAULT false,
    authorization_revision bigint NOT NULL DEFAULT 0
);
CREATE TABLE identity_providers (
    organization_id text PRIMARY KEY REFERENCES organizations(id),
    issuer text NOT NULL UNIQUE,
    client_id text NOT NULL
);
CREATE TABLE users (
    id text PRIMARY KEY,
    active boolean NOT NULL DEFAULT true
);
CREATE TABLE user_identities (
    issuer text NOT NULL,
    subject text NOT NULL,
    user_id text NOT NULL REFERENCES users(id),
    PRIMARY KEY (issuer, subject)
);
CREATE TABLE organization_memberships (
    organization_id text NOT NULL REFERENCES organizations(id),
    user_id text NOT NULL REFERENCES users(id),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (organization_id, user_id)
);
CREATE TABLE identity_projects (
    organization_id text NOT NULL REFERENCES organizations(id),
    project_id text NOT NULL REFERENCES projects(id) UNIQUE,
    PRIMARY KEY (organization_id, project_id)
);
CREATE TABLE teams (
    organization_id text NOT NULL REFERENCES organizations(id),
    id text NOT NULL,
    name text NOT NULL,
    parent_id text,
    PRIMARY KEY (organization_id, id),
    FOREIGN KEY (organization_id, parent_id) REFERENCES teams(organization_id, id)
);
CREATE TABLE team_memberships (
    organization_id text NOT NULL,
    team_id text NOT NULL,
    user_id text NOT NULL,
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (organization_id, team_id, user_id),
    FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id),
    FOREIGN KEY (organization_id, user_id) REFERENCES organization_memberships(organization_id, user_id)
);
CREATE TABLE project_teams (
    organization_id text NOT NULL,
    project_id text NOT NULL,
    team_id text NOT NULL,
    PRIMARY KEY (organization_id, project_id, team_id),
    FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id),
    FOREIGN KEY (organization_id, project_id) REFERENCES identity_projects(organization_id, project_id)
);
CREATE TABLE role_grants (
    id text PRIMARY KEY,
    organization_id text NOT NULL REFERENCES organizations(id),
    user_id text,
    team_id text,
    scope_team_id text,
    project_id text,
    role text NOT NULL CHECK (role IN ('org_admin','team_admin','project_admin','requester','approver','executor','auditor','viewer')),
    starts_at timestamptz NOT NULL DEFAULT now(),
    ends_at timestamptz,
    revoked_at timestamptz,
    requested_by text REFERENCES users(id),
    approved_by text REFERENCES users(id),
    reason text NOT NULL,
    CHECK (num_nonnulls(user_id, team_id) = 1),
    CHECK (ends_at IS NULL OR ends_at > starts_at),
    CHECK (
        (role = 'org_admin' AND project_id IS NULL AND scope_team_id IS NULL AND user_id IS NOT NULL)
        OR (role = 'team_admin' AND project_id IS NULL AND scope_team_id IS NOT NULL AND user_id IS NOT NULL)
        OR (role NOT IN ('org_admin','team_admin') AND project_id IS NOT NULL AND scope_team_id IS NULL)
    ),
    FOREIGN KEY (organization_id, user_id) REFERENCES organization_memberships(organization_id, user_id),
    FOREIGN KEY (organization_id, team_id) REFERENCES teams(organization_id, id),
    FOREIGN KEY (organization_id, scope_team_id) REFERENCES teams(organization_id, id),
    FOREIGN KEY (organization_id, project_id) REFERENCES identity_projects(organization_id, project_id)
);
CREATE INDEX role_grants_scope ON role_grants(organization_id, project_id, user_id, team_id)
    WHERE revoked_at IS NULL;
CREATE TABLE sessions (
    session_hash text PRIMARY KEY,
    user_id text NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz
);
CREATE TABLE oidc_login_attempts (
    state_hash text PRIMARY KEY,
    browser_hash text NOT NULL,
    organization_id text NOT NULL REFERENCES identity_providers(organization_id),
    nonce text NOT NULL,
    pkce_verifier text NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE TABLE service_tokens (
    token_hash text PRIMARY KEY,
    organization_id text NOT NULL,
    project_id text NOT NULL,
    user_id text NOT NULL,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    FOREIGN KEY (organization_id, project_id) REFERENCES identity_projects(organization_id, project_id),
    FOREIGN KEY (organization_id, user_id) REFERENCES organization_memberships(organization_id, user_id)
);
CREATE TABLE user_wallets (
    organization_id text NOT NULL,
    address text NOT NULL,
    user_id text NOT NULL,
    connected_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, address),
    FOREIGN KEY (organization_id, user_id) REFERENCES organization_memberships(organization_id, user_id)
);
CREATE TABLE wallet_challenges (
    id text PRIMARY KEY,
    organization_id text NOT NULL,
    user_id text NOT NULL,
    address text NOT NULL,
    message text NOT NULL,
    session_hash text NOT NULL REFERENCES sessions(session_hash),
    expires_at timestamptz NOT NULL,
    FOREIGN KEY (organization_id, user_id) REFERENCES organization_memberships(organization_id, user_id)
);
CREATE TABLE permission_changes (
    organization_id text NOT NULL REFERENCES organizations(id),
    id text NOT NULL,
    requested_by text NOT NULL REFERENCES users(id),
    approved_by text REFERENCES users(id),
    reason text NOT NULL,
    payload jsonb NOT NULL,
    requested_at timestamptz NOT NULL DEFAULT now(),
    applied_at timestamptz,
    PRIMARY KEY (organization_id, id)
);
CREATE TABLE auth_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    organization_id text NOT NULL REFERENCES organizations(id),
    actor_id text NOT NULL REFERENCES users(id),
    action text NOT NULL,
    subject_id text,
    details jsonb NOT NULL,
    occurred_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX auth_audit_org ON auth_audit(organization_id, id DESC);

CREATE TABLE control_authorizations (
    organization_id text NOT NULL,
    project_id text NOT NULL,
    request_id text NOT NULL,
    approval_id text NOT NULL,
    action text NOT NULL,
    user_id text NOT NULL REFERENCES users(id),
    address text NOT NULL,
    authorized_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(organization_id, project_id, request_id),
    FOREIGN KEY(organization_id, project_id) REFERENCES identity_projects(organization_id, project_id)
);
CREATE INDEX control_authorizations_approval ON control_authorizations
    (organization_id, project_id, approval_id, action);
