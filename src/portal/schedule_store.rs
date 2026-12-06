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

use super::jobs::Schedule;

const NAMESPACE: &str = "portal-schedules-v1";
const INDEX: &str = "index";
const LIMIT: usize = 8;
const HISTORY_LIMIT: usize = 16;
const HISTORY: &str = "portal-schedules-history-v1";
const OUTCOMES: &str = "portal-schedules-outcomes-v1";
const REPLIES: &str = "portal-schedules-replies-v1";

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
    pub(super) fn reported(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Claimed | Self::NeedsReview => (
                "needs_review",
                Some("Not rerun automatically. Check the task before starting it again."),
            ),
            Self::Complete => ("complete", None),
            Self::Failed => ("failed", Some("The previous run did not complete.")),
            Self::Cancelled => (
                "cancelled",
                Some("Stopped locally; a request may already have been sent."),
            ),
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

    pub(super) fn history(&self) -> Result<Vec<(Schedule, Outcome, Option<String>)>> {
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
            records.push((
                schedule,
                outcome,
                vault.get(REPLIES, &id).map(str::to_owned),
            ));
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
                }
                Ok(())
            })?;
        }
        Ok(records)
    }

    /// Move a pending row to a bounded archive before any provider work.
    /// This transaction is the only path that can authorize a new dispatch.
    pub(super) fn archive(&self, id: &str, outcome: Outcome) -> Result<()> {
        ensure!(
            matches!(outcome, Outcome::Claimed | Outcome::NeedsReview),
            "invalid claim outcome"
        );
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
            }
            vault.set(HISTORY, id, &raw)?;
            vault.set(OUTCOMES, id, &serde_json::to_string(&outcome)?)?;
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
            vault.set(OUTCOMES, id, &serde_json::to_string(&outcome)?)
        })
        .context("could not store encrypted schedule result")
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
