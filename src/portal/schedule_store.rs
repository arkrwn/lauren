use anyhow::{Context, Result, ensure};
use lauren::vault::{self, Vault};
use ring::rand::SystemRandom;
use rustix::fs::{Mode, OFlags, open};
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

fn record_ids(vault: &Vault) -> Result<Vec<String>> {
    let ids: Vec<String> = match vault.get(NAMESPACE, INDEX) {
        Some(value) => serde_json::from_str(value).context("invalid schedule index")?,
        None => Vec::new(),
    };
    ensure!(
        ids.len() <= LIMIT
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
        record_ids(&vault)?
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
            let mut ids = record_ids(vault)?;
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

    /// A pending record is consumed before any provider request. If the
    /// process dies after this transaction, restarting cannot replay it.
    pub(super) fn take(&self, id: &str) -> Result<()> {
        self.take_batch(&[id.to_owned()])
    }

    pub(super) fn take_batch(&self, selected: &[String]) -> Result<()> {
        ensure!(
            private_file(&self.path)?,
            "encrypted schedule storage missing"
        );
        Vault::update(&self.path, self.password.as_bytes(), |vault| {
            let mut ids = record_ids(vault)?;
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
