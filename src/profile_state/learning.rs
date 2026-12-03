use super::{Scope, field};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pair {
    pub question: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub answer: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Example {
    role: Role,
    retired: bool,
    scope: Scope,
    source: String,
    approved: u64,
    pair: Pair,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Role {
    Example,
    Fixture,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    example: u64,
    evaluated: Option<Evaluation>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Evaluation {
    generation: u64,
    cases: usize,
    before_passed: usize,
    after_passed: usize,
    regressions: usize,
    target_conflicts: usize,
}

impl Evaluation {
    fn passes(&self) -> bool {
        self.regressions == 0
            && self.target_conflicts == 0
            && self.after_passed > self.before_passed
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Learning {
    generation: u64,
    examples: BTreeMap<u64, Example>,
    proposals: BTreeMap<u64, Proposal>,
    // Promotions overlay earlier exact answers. Rollback pops the last overlay.
    active: Vec<u64>,
}

fn key(question: &str) -> String {
    question
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Learning {
    pub(super) fn len(&self) -> usize {
        self.examples.len() + self.proposals.len()
    }

    pub(super) fn validate(&self, ids: &mut BTreeSet<u64>) -> Result<()> {
        for (&id, example) in &self.examples {
            ensure!(id > 0 && ids.insert(id), "invalid example ID");
            example.scope.validate()?;
            field(&example.source, 192)?;
            field(&example.pair.question, 512)?;
            if let Some(a) = &example.pair.answer {
                field(a, 1600)?;
            }
            ensure!(
                example.role == Role::Fixture || example.pair.answer.is_some(),
                "approved examples require an answer"
            );
        }
        for (&id, proposal) in &self.proposals {
            ensure!(
                id > 0
                    && ids.insert(id)
                    && self
                        .examples
                        .get(&proposal.example)
                        .is_some_and(|e| e.role == Role::Example),
                "invalid proposal"
            );
            if let Some(e) = &proposal.evaluated {
                ensure!(
                    e.generation <= self.generation
                        && e.cases <= self.examples.len()
                        && e.before_passed <= e.cases
                        && e.after_passed <= e.cases
                        && e.regressions <= e.before_passed
                        && e.target_conflicts <= e.cases,
                    "invalid evaluation"
                );
            }
        }
        let mut active_ids = BTreeSet::new();
        for id in &self.active {
            ensure!(
                active_ids.insert(id)
                    && self
                        .proposals
                        .get(id)
                        .and_then(|p| p.evaluated.as_ref())
                        .is_some_and(Evaluation::passes),
                "invalid active promotion"
            );
        }
        Ok(())
    }

    fn changed(&mut self) -> Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .context("learning generation exhausted")?;
        Ok(())
    }
    pub(super) fn record(
        &mut self,
        id: u64,
        scope: Scope,
        source: String,
        pair: Pair,
        role: Role,
        now: u64,
    ) -> Result<()> {
        field(&source, 192)?;
        field(&pair.question, 512)?;
        if let Some(a) = &pair.answer {
            field(a, 1600)?;
        }
        ensure!(
            role == Role::Fixture || pair.answer.is_some(),
            "approved examples require an answer"
        );
        self.changed()?;
        self.examples.insert(
            id,
            Example {
                role,
                retired: false,
                scope,
                source,
                approved: now,
                pair,
            },
        );
        Ok(())
    }
    pub(super) fn retire(&mut self, id: u64) -> Result<()> {
        let e = self
            .examples
            .get_mut(&id)
            .context("unknown example or test case")?;
        ensure!(!e.retired, "record already retired");
        e.retired = true;
        self.changed()
    }
    pub(super) fn propose(&mut self, id: u64, example: u64) -> Result<()> {
        ensure!(
            self.examples
                .get(&example)
                .is_some_and(|e| e.role == Role::Example && !e.retired),
            "unknown approved example"
        );
        self.proposals.insert(
            id,
            Proposal {
                example,
                evaluated: None,
            },
        );
        Ok(())
    }

    pub(super) fn inspect(&self, id: u64) -> Option<serde_json::Value> {
        if let Some(e) = self.examples.get(&id) {
            return Some(serde_json::json!({"id":id,"record":e}));
        }
        self.proposals.get(&id).map(|p| serde_json::json!({
            "id":id,"proposal":p,"active":self.active.contains(&id),"can_rollback":self.active.last() == Some(&id)
        }))
    }
    pub(super) fn answer(&self, scope: &Scope, question: &str) -> Option<&str> {
        let normalized = key(question);
        self.active
            .iter()
            .rev()
            .map(|p| &self.examples[&self.proposals[p].example])
            .find(|e| !e.retired && &e.scope == scope && key(&e.pair.question) == normalized)
            .and_then(|e| e.pair.answer.as_deref())
    }

    fn trial(&self, id: u64) -> Result<Evaluation> {
        ensure!(!self.active.contains(&id), "proposal already active");
        let candidate =
            &self.examples[&self.proposals.get(&id).context("unknown proposal")?.example];
        ensure!(!candidate.retired, "example has been retired");
        let normalized = key(&candidate.pair.question);
        // Build the baseline once; running the candidate never mutates the active table.
        let mut baseline = BTreeMap::new();
        for active in &self.active {
            let e = &self.examples[&self.proposals[active].example];
            if !e.retired && e.scope == candidate.scope {
                baseline.insert(key(&e.pair.question), e.pair.answer.as_deref());
            }
        }
        let mut trial = Evaluation {
            generation: self.generation,
            cases: 0,
            before_passed: 0,
            after_passed: 0,
            regressions: 0,
            target_conflicts: 0,
        };
        for e in self
            .examples
            .values()
            .filter(|e| e.scope == candidate.scope && e.role == Role::Fixture && !e.retired)
        {
            let q = key(&e.pair.question);
            let before = baseline.get(&q).copied().flatten() == e.pair.answer.as_deref();
            let after = if q == normalized {
                candidate.pair.answer == e.pair.answer
            } else {
                before
            };
            trial.cases += 1;
            trial.before_passed += usize::from(before);
            trial.after_passed += usize::from(after);
            trial.regressions += usize::from(before && !after);
            trial.target_conflicts += usize::from(q == normalized && !after);
        }
        Ok(trial)
    }
    pub(super) fn evaluate(&mut self, id: u64) -> Result<&Evaluation> {
        let trial = self.trial(id)?;
        Ok(self
            .proposals
            .get_mut(&id)
            .expect("trial checked proposal ID")
            .evaluated
            .insert(trial))
    }
    pub(super) fn promote(&mut self, id: u64) -> Result<()> {
        let trial = self.trial(id)?;
        ensure!(
            self.proposals[&id].evaluated.as_ref() == Some(&trial),
            "evaluate the proposal against the current examples and promotions first"
        );
        ensure!(trial.passes(), "proposal failed evaluation");
        self.changed()?;
        self.active.push(id);
        Ok(())
    }
    pub(super) fn rollback(&mut self, id: u64) -> Result<()> {
        ensure!(
            self.active.last() == Some(&id),
            "rollback requires the latest active proposal ID"
        );
        self.changed()?;
        self.active.pop();
        Ok(())
    }
}
