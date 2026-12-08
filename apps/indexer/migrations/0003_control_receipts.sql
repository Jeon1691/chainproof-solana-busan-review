ALTER TABLE control_authorizations
    ADD COLUMN message_sha256 bytea CHECK (octet_length(message_sha256) = 32),
    ADD COLUMN cluster text CHECK (cluster IN ('devnet', 'localnet')),
    ADD COLUMN program text,
    ADD COLUMN project_account text,
    ADD COLUMN authorized_after_slot numeric(20,0) CHECK (authorized_after_slot BETWEEN 0 AND 18446744073709551615),
    ADD CONSTRAINT bound_control_authorization CHECK (
        num_nonnulls(message_sha256, cluster, program, project_account, authorized_after_slot) IN (0, 5)
    ),
    ADD UNIQUE (organization_id, project_id, request_id, cluster);

CREATE TABLE control_receipts (
    organization_id text NOT NULL,
    project_id text NOT NULL,
    request_id text NOT NULL,
    cluster text NOT NULL CHECK (cluster IN ('devnet', 'localnet')),
    signature text NOT NULL,
    slot numeric(20,0) NOT NULL CHECK (slot BETWEEN 0 AND 18446744073709551615),
    approval_account text NOT NULL,
    succeeded boolean NOT NULL,
    response_body text NOT NULL,
    verified_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organization_id, project_id, request_id),
    UNIQUE (cluster, signature),
    FOREIGN KEY (organization_id, project_id, request_id, cluster)
        REFERENCES control_authorizations(organization_id, project_id, request_id, cluster)
);
