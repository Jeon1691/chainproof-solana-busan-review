CREATE TABLE projects (
    id text PRIMARY KEY,
    config jsonb NOT NULL,
    public_demo boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0)
);

CREATE TABLE raw_transactions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    cluster text NOT NULL,
    signature text NOT NULL,
    commitment text NOT NULL CHECK (commitment IN ('confirmed', 'finalized')),
    slot numeric(20,0) NOT NULL CHECK (slot BETWEEN 0 AND 18446744073709551615),
    observed_at timestamptz NOT NULL,
    response_body text NOT NULL,
    response_hash bytea NOT NULL,
    UNIQUE (cluster, signature, commitment, response_hash)
);

CREATE TABLE event_observations (
    project_id text NOT NULL REFERENCES projects(id),
    raw_transaction_id bigint NOT NULL REFERENCES raw_transactions(id),
    event_id text NOT NULL,
    event jsonb NOT NULL,
    PRIMARY KEY (project_id, raw_transaction_id, event_id)
);

CREATE TABLE observed_transactions (
    project_id text NOT NULL REFERENCES projects(id),
    signature text NOT NULL,
    commitment text NOT NULL CHECK (commitment IN ('confirmed', 'finalized')),
    raw_transaction_id bigint NOT NULL REFERENCES raw_transactions(id),
    PRIMARY KEY (project_id, signature)
);

CREATE TABLE ledger_events (
    project_id text NOT NULL REFERENCES projects(id),
    cluster text NOT NULL,
    signature text NOT NULL,
    outer_instruction_index integer NOT NULL CHECK (outer_instruction_index >= 0),
    inner_instruction_index integer NOT NULL CHECK (inner_instruction_index >= -1),
    event_id text NOT NULL,
    commitment text NOT NULL CHECK (commitment IN ('confirmed', 'finalized')),
    amount_raw numeric(20,0) CHECK (amount_raw BETWEEN 0 AND 18446744073709551615),
    raw_transaction_id bigint NOT NULL REFERENCES raw_transactions(id),
    event jsonb NOT NULL,
    PRIMARY KEY (project_id, cluster, signature, outer_instruction_index, inner_instruction_index),
    UNIQUE (project_id, event_id)
);

CREATE TABLE invoices (
    project_id text NOT NULL REFERENCES projects(id),
    payment_id text NOT NULL,
    version bigint NOT NULL CHECK (version > 0),
    record jsonb NOT NULL,
    registered_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (project_id, payment_id, version)
);

CREATE TABLE reconciliations (
    project_id text NOT NULL,
    event_id text NOT NULL,
    payment_id text,
    invoice_version bigint,
    rules_version text NOT NULL,
    result text NOT NULL,
    PRIMARY KEY (project_id, event_id),
    FOREIGN KEY (project_id, event_id) REFERENCES ledger_events (project_id, event_id)
);

CREATE UNIQUE INDEX reconciliation_one_match_per_payment
    ON reconciliations (project_id, payment_id) WHERE result = 'matched';

CREATE TABLE alerts (
    project_id text NOT NULL REFERENCES projects(id),
    alert_id text NOT NULL,
    event_id text,
    rule_id text NOT NULL,
    record jsonb NOT NULL,
    PRIMARY KEY (project_id, alert_id)
);

CREATE UNIQUE INDEX alert_one_per_event_rule
    ON alerts (project_id, event_id, rule_id) WHERE event_id IS NOT NULL;

CREATE TABLE alert_reviews (
    project_id text NOT NULL,
    alert_id text NOT NULL,
    request_id text NOT NULL,
    actor text NOT NULL,
    request jsonb NOT NULL,
    response jsonb NOT NULL,
    reviewed_at timestamptz NOT NULL,
    PRIMARY KEY (project_id, request_id),
    FOREIGN KEY (project_id, alert_id) REFERENCES alerts (project_id, alert_id)
);

CREATE INDEX alert_recent_review ON alert_reviews (project_id, alert_id, reviewed_at DESC);

CREATE TABLE control_attempts (
    project_id text NOT NULL REFERENCES projects(id),
    request_id text NOT NULL,
    request jsonb NOT NULL,
    event jsonb NOT NULL,
    PRIMARY KEY (project_id, request_id)
);

CREATE TABLE sync_state (
    project_id text NOT NULL REFERENCES projects(id),
    cluster text NOT NULL,
    source_address text NOT NULL,
    signature text,
    verified_slot numeric(20,0) CHECK (verified_slot BETWEEN 0 AND 18446744073709551615),
    verified_through_slot numeric(20,0) CHECK (verified_through_slot BETWEEN 0 AND 18446744073709551615),
    last_rpc_success_at timestamptz,
    tracking_started_at timestamptz NOT NULL DEFAULT CURRENT_TIMESTAMP,
    delayed boolean NOT NULL DEFAULT false,
    recovering boolean NOT NULL DEFAULT true,
    PRIMARY KEY (project_id, cluster, source_address),
    CHECK ((signature IS NULL) = (verified_slot IS NULL))
);

CREATE TABLE replay_scenarios (
    project_id text NOT NULL REFERENCES projects(id),
    scenario_id text NOT NULL,
    digest bytea NOT NULL,
    fixture jsonb NOT NULL,
    PRIMARY KEY (project_id, scenario_id)
);
