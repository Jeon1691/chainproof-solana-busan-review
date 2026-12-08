CREATE TABLE vault_balance_checks (
    project_id text NOT NULL REFERENCES projects(id),
    comparison_slot numeric(20,0) NOT NULL CHECK (comparison_slot BETWEEN 0 AND 18446744073709551615),
    observed_amount_raw numeric(20,0) NOT NULL CHECK (observed_amount_raw BETWEEN 0 AND 18446744073709551615),
    verification jsonb NOT NULL,
    response_body text NOT NULL,
    PRIMARY KEY (project_id, comparison_slot)
);

CREATE TABLE program_authority_observations (
    project_id text NOT NULL REFERENCES projects(id),
    observed_slot numeric(20,0) NOT NULL CHECK (observed_slot BETWEEN 0 AND 18446744073709551615),
    observation jsonb NOT NULL,
    response_body text NOT NULL,
    PRIMARY KEY (project_id, observed_slot)
);

CREATE UNIQUE INDEX vault_one_open_balance_incident ON alerts(project_id)
    WHERE rule_id = 'vault_balance_mismatch' AND (record->>'autoCleared') = 'false';
