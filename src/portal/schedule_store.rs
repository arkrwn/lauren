use anyhow::{Context, Result, ensure};
use lauren::vault::{self, Vault};
use ring::rand::SystemRandom;
use rustix::fs::{Mode, OFlags, open};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

use super::jobs::{Review, Schedule};

const NAMESPACE: &str = "portal-schedules-v1";
const INDEX: &str = "index";
const LIMIT: usize = 8;
const HISTORY_LIMIT: usize = 16;
const HISTORY: &str = "portal-schedules-history-v1";
const OUTCOMES: &str = "portal-schedules-outcomes-v1";
const REPLIES: &str = "portal-schedules-replies-v1";
const CHECKPOINTS: &str = "portal-schedules-checkpoints-v1";
const REVIEWS: &str = "portal-schedules-reviews-v1";

/// This supplementary namespace leaves the original encrypted outcome schema
/// readable by an older binary. A missing checkpoint is a legacy record.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Checkpoint {
    Pending,
    Claimed,
    Completed,
    Failed,
    Stopped,
    Interrupted,
    Missed,
    ConfigurationChanged,
    Capacity,
    Uncertain,
}

impl Checkpoint {
    pub(super) fn message(self) -> Option<&'static str> {
        match self {
            Self::Pending | Self::Completed => None,
            Self::Claimed => {
                Some("Dispatch claimed. The model request may already have been sent.")
            }
            Self::Failed => Some(
                "No completed reply was saved. Check the provider’s usage before deciding whether a new task is needed.",
            ),
            Self::Stopped => {
                Some("Stopped locally. Check the provider’s usage if this run had already started.")
            }
            Self::Interrupted => Some(
                "Not rerun automatically. The portal stopped after claiming the run; the provider may already have received it. Check usage before creating a new task.",
            ),
            Self::Missed => Some(
                "Not rerun automatically. The scheduled time elapsed before this portal could claim the run. Review the task and choose a new time if it’s still needed.",
            ),
            Self::ConfigurationChanged => Some(
                "Not rerun automatically. The confirmed configuration is unavailable or changed. Verify the selected profile and model before creating a new schedule.",
            ),
            Self::Capacity => Some(
                "Not rerun automatically. Two tasks were already running at the scheduled time. Choose a new time if the task is still needed.",
            ),
            Self::Uncertain => Some(
                "Not rerun automatically. The outcome could not be verified. Check provider usage before creating a new task.",
            ),
        }
    }
}

pub(super) struct Archived {
    pub(super) id: String,
    pub(super) entry: Schedule,
    pub(super) outcome: Outcome,
    pub(super) phase: Checkpoint,
    pub(super) reply: Option<String>,
    pub(super) review: Review,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Claimed,
    Complete,
    Failed,
    Cancelled,
    NeedsReview,
}

impl Outcome {
    pub(super) fn reported(self) -> &'static str {
        match self {
            Self::Claimed | Self::NeedsReview => "needs_review",
            Self::Complete => "complete",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn fallback_checkpoint(self) -> Checkpoint {
        match self {
            Self::Claimed => Checkpoint::Interrupted,
            Self::NeedsReview => Checkpoint::Uncertain,
            Self::Complete => Checkpoint::Completed,
            Self::Failed => Checkpoint::Failed,
            Self::Cancelled => Checkpoint::Stopped,
        }
    }
}

pub(super) struct ScheduleStore {
    path: PathBuf,
    password: Zeroizing<String>,
    _lease: File,
}

fn private_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.mode() & 0o077 == 0 && meta.nlink() == 1,
                "scheduled task storage must be a private regular file"
            );
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn record_ids(vault: &Vault, namespace: &str, limit: usize) -> Result<Vec<String>> {
    let ids: Vec<String> = match vault.get(namespace, INDEX) {
        Some(value) => serde_json::from_str(value).context("invalid schedule index")?,
        None => Vec::new(),
    };
    ensure!(
        ids.len() <= limit
            && ids.iter().collect::<std::collections::BTreeSet<_>>().len() == ids.len()
            && ids
                .iter()
                .all(|id| { id.len() == 64 && id.bytes().all(|value| value.is_ascii_hexdigit()) }),
        "invalid schedule index"
    );
    Ok(ids)
}

impl ScheduleStore {
    pub(super) fn open(config: &Path) -> Result<Option<Self>> {
        if std::env::var("LAUREN_DURABLE_SCHEDULES").as_deref() != Ok("1") {
            return Ok(None);
        }
        let path = config.with_extension("scheduled-jobs.vault");
        let lease_path = config.with_extension("scheduled-jobs.owner");
        let lease = File::from(open(
            &lease_path,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::RUSR | Mode::WUSR,
        )?);
        ensure!(
            private_file(&lease_path)?,
            "scheduled task lease is unavailable"
        );
        lease
            .try_lock()
            .context("another portal is handling durable schedules for this configuration")?;
        private_file(&path)?;
        let password = vault::passphrase(false)
            .context("set a private vault unlock file for durable schedules")?;
        ensure!(password.len() >= 12, "invalid durable schedule unlock file");
        Ok(Some(Self {
            path,
            password,
            _lease: lease,
        }))
    }

    pub(super) fn entries(&self) -> Result<Vec<(String, Schedule)>> {
        if !private_file(&self.path)? {
            return Ok(Vec::new());
        }
        let vault = Vault::read(&self.path, self.password.as_bytes())
            .context("could not open encrypted schedules")?;
        record_ids(&vault, NAMESPACE, LIMIT)?
            .into_iter()
            .map(|id| {
                let raw = vault
                    .get(NAMESPACE, &id)
                    .context("schedule entry missing")?;
                let value = serde_json::from_str(raw).context("invalid schedule entry")?;
                Ok((id, value))
            })
            .collect()
    }

    pub(super) fn put(&self, value: &Schedule) -> Result<String> {
        self.put_batch(std::slice::from_ref(value))?
            .pop()
            .context("schedule was not stored")
    }

    pub(super) fn put_batch(&self, entries: &[Schedule]) -> Result<Vec<String>> {
        private_file(&self.path)?;
        let random = SystemRandom::new();
        let pending = entries
            .iter()
            .map(|value| {
                Ok((
                    super::token(&random)?,
                    Zeroizing::new(serde_json::to_string(value)?),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Vault::update(&self.path, self.password.as_bytes(), |vault| {
            let mut ids = record_ids(vault, NAMESPACE, LIMIT)?;
            ensure!(
                ids.len() + pending.len() <= LIMIT,
                "encrypted schedule storage is full"
            );
            for (id, raw) in &pending {
                vault.set(NAMESPACE, id, raw)?;
                ids.push(id.clone());
            }
            vault.set(NAMESPACE, INDEX, &serde_json::to_string(&ids)?)
        })
        .context("could not save the encrypted schedule")?;
        Ok(pending.into_iter().map(|(id, _)| id).collect())
    }

    pub(super) fn history(&self) -> Result<Vec<Archived>> {
        if !private_file(&self.path)? {
            return Ok(Vec::new());
        }
        let vault = Vault::read(&self.path, self.password.as_bytes())
            .context("could not open encrypted schedule history")?;
        let ids = record_ids(&vault, HISTORY, HISTORY_LIMIT)?;
        let mut interrupted = Vec::new();
        let mut records = Vec::with_capacity(ids.len());
        for id in ids {
            let schedule = serde_json::from_str(
                vault
                    .get(HISTORY, &id)
                    .context("missing archived schedule")?,
            )?;
            let outcome: Outcome = serde_json::from_str(
                vault
                    .get(OUTCOMES, &id)
                    .context("missing archived schedule outcome")?,
            )?;
            if outcome == Outcome::Claimed {
                interrupted.push(id.clone());
            }
            let phase = if outcome == Outcome::Claimed {
                Checkpoint::Interrupted
            } else {
                vault
                    .get(CHECKPOINTS, &id)
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_else(|| outcome.fallback_checkpoint())
            };
            records.push(Archived {
                entry: schedule,
                outcome,
                phase,
                reply: vault.get(REPLIES, &id).map(str::to_owned),
                review: vault
                    .get(REVIEWS, &id)
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default(),
                id,
            });
        }
        if !interrupted.is_empty() {
            // The process holds the exclusive schedule lease. All existing
            // claims belonged to a stopped process; none can be retried here.
            Vault::update(&self.path, self.password.as_bytes(), |vault| {
                for id in interrupted {
                    vault.set(
                        OUTCOMES,
                        &id,
                        &serde_json::to_string(&Outcome::NeedsReview)?,
                    )?;
                    vault.set(
                        CHECKPOINTS,
                        &id,
                        &serde_json::to_string(&Checkpoint::Interrupted)?,
                    )?;
                }
                Ok(())
            })?;
        }
        Ok(records)
    }

    /// Move a pending row to a bounded archive before any provider work.
    /// This transaction is the only path that can authorize a new dispatch.
    pub(super) fn archive(&self, id: &str, phase: Checkpoint) -> Result<()> {
        let outcome = match phase {
            Checkpoint::Claimed => Outcome::Claimed,
            Checkpoint::Missed
            | Checkpoint::ConfigurationChanged
            | Checkpoint::Capacity
            | Checkpoint::Uncertain => Outcome::NeedsReview,
            _ => anyhow::bail!("invalid claim checkpoint"),
        };
        ensure!(
            private_file(&self.path)?,
            "encrypted schedule storage missing"
        );
        Vault::update(&self.path, self.password.as_bytes(), |vault| {
            let mut pending = record_ids(vault, NAMESPACE, LIMIT)?;
            let position = pending
                .iter()
                .position(|key| key == id)
                .context("schedule is not pending")?;
            let raw = Zeroizing::new(
                vault
                    .get(NAMESPACE, id)
                    .context("schedule entry missing")?
                    .to_owned(),
            );
            let mut history = record_ids(vault, HISTORY, HISTORY_LIMIT)?;
            ensure!(
                !history.iter().any(|key| key == id),
                "schedule was already claimed"
            );
            if history.len() == HISTORY_LIMIT {
                let removable = history
                    .iter()
                    .position(|key| {
                        vault
                            .get(OUTCOMES, key)
                            .and_then(|raw| serde_json::from_str::<Outcome>(raw).ok())
                            .is_some_and(|outcome| outcome != Outcome::Claimed)
                    })
                    .context("schedule history is full of active claims")?;
                let removed = history.remove(removable);
                vault.remove(HISTORY, &removed);
                vault.remove(OUTCOMES, &removed);
                vault.remove(REPLIES, &removed);
                vault.remove(CHECKPOINTS, &removed);
                vault.remove(REVIEWS, &removed);
            }
            vault.set(HISTORY, id, &raw)?;
            vault.set(OUTCOMES, id, &serde_json::to_string(&outcome)?)?;
            vault.set(CHECKPOINTS, id, &serde_json::to_string(&phase)?)?;
            history.push(id.to_owned());
            pending.remove(position);
            vault.remove(NAMESPACE, id);
            vault.set(HISTORY, INDEX, &serde_json::to_string(&history)?)?;
            vault.set(NAMESPACE, INDEX, &serde_json::to_string(&pending)?)
        })
        .context("could not archive encrypted schedule")
    }

    pub(super) fn finish(&self, id: &str, outcome: Outcome, reply: Option<&str>) -> Result<()> {
        ensure!(
            matches!(
                outcome,
                Outcome::Complete | Outcome::Failed | Outcome::Cancelled
            ),
            "invalid completed outcome"
        );
        ensure!(
            private_file(&self.path)?,
            "encrypted schedule storage missing"
        );
        Vault::update(&self.path, self.password.as_bytes(), |vault| {
            let from = vault
                .get(OUTCOMES, id)
                .and_then(|raw| serde_json::from_str::<Outcome>(raw).ok());
            ensure!(from == Some(Outcome::Claimed), "schedule is not claimed");
            if let Some(reply) = reply.filter(|reply| !reply.trim().is_empty()) {
                vault.set(REPLIES, id, &reply[..reply.floor_char_boundary(8192)])?;
            }
            vault.set(OUTCOMES, id, &serde_json::to_string(&outcome)?)?;
            vault.set(
                CHECKPOINTS,
                id,
                &serde_json::to_string(&outcome.fallback_checkpoint())?,
            )
        })
        .context("could not store encrypted schedule result")
    }

    pub(super) fn review(&self, record: &str, review: Review) -> Result<()> {
        ensure!(
            private_file(&self.path)?,
            "encrypted schedule storage missing"
        );
        Vault::update(&self.path, self.password.as_bytes(), |vault| {
            let outcome = vault
                .get(OUTCOMES, record)
                .and_then(|raw| serde_json::from_str::<Outcome>(raw).ok());
            ensure!(
                outcome == Some(Outcome::Complete) && vault.get(REPLIES, record).is_some(),
                "completed result is no longer available"
            );
            vault.set(REVIEWS, record, &serde_json::to_string(&review)?)
        })
        .context("could not update encrypted task review")
    }

    /// Discard pending records explicitly cancelled before dispatch.
    pub(super) fn take(&self, id: &str) -> Result<()> {
        self.take_batch(&[id.to_owned()])
    }

    pub(super) fn take_batch(&self, selected: &[String]) -> Result<()> {
        ensure!(
            private_file(&self.path)?,
            "encrypted schedule storage missing"
        );
        Vault::update(&self.path, self.password.as_bytes(), |vault| {
            let mut ids = record_ids(vault, NAMESPACE, LIMIT)?;
            for id in selected {
                let index = ids
                    .iter()
                    .position(|item| item == id)
                    .context("schedule is not pending")?;
                ensure!(vault.remove(NAMESPACE, id), "schedule entry missing");
                ids.remove(index);
            }
            vault.set(NAMESPACE, INDEX, &serde_json::to_string(&ids)?)
        })
        .context("could not claim or cancel the encrypted schedule")
    }
}
