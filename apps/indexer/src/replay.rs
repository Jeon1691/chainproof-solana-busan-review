use crate::{
    config::{validate_invoices, Invoice, Project},
    domain::{
        build_view, Alert, Coverage, CoverageStatus, Finality, LedgerEvent, Mode, ProjectSnapshot,
        Provenance, ReplayStep, ViewInput, Window, RULES_VERSION,
    },
    solana::{decode, CapturedTransaction},
};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const DEMO_FIXTURE: &str = include_str!("../../../demo/fixtures/busan-logistics.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    pub schema_version: u8,
    pub scenario_id: String,
    pub rules_version: String,
    pub provenance: Provenance,
    pub project: Project,
    pub invoices: Vec<Invoice>,
    pub steps: Vec<FixtureStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureStep {
    pub label: String,
    pub observed_at: DateTime<Utc>,
    #[serde(with = "crate::domain::integer")]
    pub verified_slot: u64,
    pub complete: bool,
    pub observations: Vec<CapturedTransaction>,
    #[serde(default)]
    pub invoices: Vec<Invoice>,
}

pub struct ReplayView {
    pub snapshot: ProjectSnapshot,
    pub raw: BTreeMap<String, Value>,
    pub invoices: Vec<Invoice>,
}

impl Fixture {
    pub fn with_devnet_judge_steps(&self) -> Result<Option<Self>> {
        if self.scenario_id != "busan-devnet-capture"
            || self.project.project_account != "6p6i3DR4p9QMVW63gEjMPFWiKSuMm6R7P1mJx4VRRKrn"
            || self.provenance != Provenance::DevnetRpc
        {
            return Ok(None);
        }
        let mut fixture = self.clone();
        fixture.scenario_id = "busan-devnet-audit-replay".into();
        fixture
            .steps
            .extend(serde_json::from_str::<Vec<FixtureStep>>(include_str!(
                "../../../demo/fixtures/devnet-judge-replay-steps.json"
            ))?);
        fixture.validate()?;
        Ok(Some(fixture))
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1
            || self.rules_version != RULES_VERSION
            || self.scenario_id.is_empty()
            || self.steps.is_empty()
        {
            bail!("unsupported or empty replay fixture");
        }
        if !matches!(
            self.provenance,
            Provenance::Synthetic | Provenance::DevnetRpc | Provenance::LocalnetRpc
        ) || (self.provenance == Provenance::DevnetRpc && self.project.cluster != "devnet")
        {
            bail!("fixture provenance does not match its data");
        }
        self.project.validate()?;
        let mut all_invoices = self.invoices.clone();
        let mut previous_slot = 0;
        let mut previous_time = None;
        for (index, step) in self.steps.iter().enumerate() {
            if step.label.is_empty()
                || step.verified_slot < previous_slot
                || previous_time.is_some_and(|time| step.observed_at < time)
            {
                bail!("inconsistent time or slot at replay step {index}");
            }
            for observation in &step.observations {
                if observation.observed_at > step.observed_at
                    || previous_time.is_some_and(|time| observation.observed_at < time)
                {
                    bail!("observation outside replay step {index}");
                }
                if decode(&self.project, observation, self.provenance)?
                    .iter()
                    .any(|event| {
                        observation.finality == Finality::Finalized
                            && event.transaction.slot > step.verified_slot
                    })
                {
                    bail!("finalized observation beyond replay step's verified slot {index}");
                }
            }
            all_invoices.extend(step.invoices.iter().cloned());
            previous_slot = step.verified_slot;
            previous_time = Some(step.observed_at);
        }
        validate_invoices(&self.project, &all_invoices)?;
        Ok(())
    }

    pub fn view(
        &self,
        step: Option<usize>,
        slot: Option<u64>,
        window: Window,
    ) -> Result<ReplayView> {
        let index = match (step, slot) {
            (Some(index), None) if index < self.steps.len() => index,
            (None, None) => self.steps.len().checked_sub(1).context("empty fixture")?,
            (None, Some(slot)) => {
                if self
                    .steps
                    .last()
                    .is_none_or(|step| slot > step.verified_slot)
                {
                    bail!("requested slot exceeds the replay range");
                }
                self.steps
                    .iter()
                    .rposition(|step| step.verified_slot <= slot)
                    .context("slot precedes the replay range")?
            }
            _ => bail!("invalid replay step or slot"),
        };
        let steps = self
            .steps
            .iter()
            .enumerate()
            .map(|(replay_step, step)| ReplayStep {
                replay_step,
                label: step.label.clone(),
                observed_at: step.observed_at,
                slot: step.verified_slot.to_string(),
            })
            .collect::<Vec<_>>();
        let mut events = BTreeMap::<String, LedgerEvent>::new();
        let mut transaction_states = BTreeMap::<&str, (Finality, Value, Vec<String>)>::new();
        let mut raw = BTreeMap::new();
        let mut invoices = self.invoices.clone();
        let mut recorded = BTreeMap::<String, Alert>::new();
        let mut output = None;
        for (current, frame) in self.steps[..=index].iter().enumerate() {
            invoices.extend(frame.invoices.iter().cloned());
            for observation in &frame.observations {
                let transaction = observation.parse()?;
                if slot.is_some_and(|slot| {
                    observation.finality != Finality::Finalized
                        || transaction
                            .get("slot")
                            .and_then(Value::as_u64)
                            .is_some_and(|current_slot| current_slot > slot)
                }) {
                    continue;
                }

                if let Some((finality, previous, previous_events)) =
                    transaction_states.get(observation.signature.as_str())
                {
                    if *finality > observation.finality
                        || (*finality == observation.finality && *previous == transaction)
                    {
                        continue;
                    }
                    if *finality == Finality::Finalized
                        && (previous.get("slot") != transaction.get("slot")
                            || previous.pointer("/meta/err") != transaction.pointer("/meta/err"))
                    {
                        bail!(
                            "conflicting finalized replay outcome for {}",
                            observation.signature
                        );
                    }
                    for id in previous_events {
                        events.remove(id);
                        raw.remove(id);
                    }
                }

                let envelope: Value = serde_json::from_str(&observation.response_body)?;
                let mut ids = Vec::new();
                for event in decode(&self.project, observation, self.provenance)? {
                    let id = event.id(&self.project.cluster);
                    raw.insert(id.clone(), envelope.clone());
                    ids.push(id.clone());
                    events.insert(id, event);
                }
                transaction_states.insert(
                    &observation.signature,
                    (observation.finality, transaction, ids),
                );
            }
            let is_output = current == index;
            let all_events: Vec<_> = events.values().cloned().collect();
            let existing: Vec<_> = recorded.values().cloned().collect();
            let snapshot = build_view(ViewInput {
                project: &self.project,
                events: &all_events,
                invoices: &invoices,
                attempts: &[],
                recorded_alerts: &existing,
                reviews: &BTreeMap::new(),
                revision: current.to_string(),
                coverage: Coverage {
                    status: CoverageStatus::Replay,
                    complete: frame.complete,
                    last_rpc_success_at: None,
                    last_verified_slot: Some(frame.verified_slot.to_string()),
                },
                mode: Mode::Replay,
                scenario_id: Some(self.scenario_id.clone()),
                replay_step: Some(current),
                replay_steps: steps.clone(),
                provenance: Some(self.provenance),
                window: if is_output {
                    Window {
                        from: window.from,
                        to: window.to,
                    }
                } else {
                    Window::default()
                },
                now: frame.observed_at,
            });
            recorded.extend(
                snapshot
                    .alerts
                    .iter()
                    .map(|alert| (alert.alert_id.clone(), alert.clone())),
            );
            if is_output {
                output = Some(snapshot);
            }
        }
        Ok(ReplayView {
            snapshot: output.context("no replay state")?,
            raw,
            invoices,
        })
    }
}
