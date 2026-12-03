use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const MAX_PENDING: usize = 64;
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_PAYLOAD: usize = 2048;
const TTL_SECS: u64 = 3600;

#[derive(PartialEq, Eq)]
pub(crate) enum Access {
    Denied,
    Member,
    Manager,
}

/// Canonical, transport-prefixed actor IDs supplied by the authorized adapter.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Endpoint {
    pub profile: String,
    pub actor: String,
}

pub(crate) trait Policy {
    fn peer_allowed(&self, profile: &str, peer: &str) -> bool;
    fn access(&self, endpoint: &Endpoint) -> Access;
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Handoff {
    pub id: u64,
    pub from: Endpoint,
    pub to: Endpoint,
    pub payload: String,
    created_at: u64,
    source_manager: Option<Endpoint>,
    destination_manager: Option<Endpoint>,
}

impl Handoff {
    fn live(&self, now: u64) -> bool {
        now.checked_sub(self.created_at)
            .is_some_and(|age| age < TTL_SECS)
    }

    fn currently_allowed(&self, policy: &impl Policy, now: u64) -> bool {
        self.live(now)
            && allowed_pair(policy, &self.from, &self.to)
            && policy.access(&self.from) != Access::Denied
            && policy.access(&self.to) != Access::Denied
    }

    fn source_approved(&self, policy: &impl Policy) -> bool {
        self.source_manager.as_ref().is_some_and(|m| {
            m.profile == self.from.profile && m != &self.from && policy.access(m) == Access::Manager
        })
    }

    fn approved(&self, policy: &impl Policy, now: u64) -> bool {
        self.currently_allowed(policy, now)
            && self.source_approved(policy)
            && self.destination_manager.as_ref().is_some_and(|m| {
                m.profile == self.to.profile && policy.access(m) == Access::Manager
            })
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    last_id: u64,
    records: BTreeMap<u64, Handoff>,
}

/// Open for one trusted command. The lock prevents separate daemon processes
/// in the same settings directory from approving or delivering the same item.
pub(crate) struct Store {
    path: PathBuf,
    state: State,
    _lock: File,
}

impl Store {
    pub(crate) fn open(settings_dir: &Path) -> Result<Self> {
        let directory = settings_dir.join(".lauren-handoffs");
        match DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => File::open(settings_dir)?.sync_all()?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let meta = fs::symlink_metadata(&directory)?;
        ensure!(
            meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
            "handoff directory must be private"
        );

        let lock_path = directory.join("inbox.lock");
        private_regular(&lock_path)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)?;
        lock.try_lock().context("handoff store is busy")?;
        let path = directory.join("inbox.json");
        let state: State = if private_regular(&path)? {
            let mut bytes = Vec::new();
            File::open(&path)?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_BYTES,
                "handoff state exceeds limit"
            );
            serde_json::from_slice(&bytes).context("invalid handoff state")?
        } else {
            State::default()
        };
        ensure!(
            state.records.len() <= MAX_PENDING
                && state.records.iter().all(|(id, handoff)| {
                    *id > 0
                        && *id == handoff.id
                        && *id <= state.last_id
                        && valid_endpoint(&handoff.from)
                        && valid_endpoint(&handoff.to)
                        && valid_payload(&handoff.payload)
                }),
            "invalid handoff state"
        );
        Ok(Self {
            path,
            state,
            _lock: lock,
        })
    }

    pub(crate) fn request(
        &mut self,
        policy: &impl Policy,
        from: &Endpoint,
        to: &Endpoint,
        payload: &str,
        now: u64,
    ) -> Result<u64> {
        let payload = payload.trim();
        ensure!(
            valid_endpoint(from) && valid_endpoint(to) && valid_payload(payload),
            "invalid handoff request"
        );
        ensure!(
            allowed_pair(policy, from, to)
                && policy.access(from) != Access::Denied
                && policy.access(to) != Access::Denied,
            "handoff not authorized"
        );
        self.edit(|state| {
            state.records.retain(|_, item| item.live(now));
            ensure!(state.records.len() < MAX_PENDING, "handoff inbox full");
            let id = state
                .last_id
                .checked_add(1)
                .context("handoff ID limit reached")?;
            state.last_id = id;
            state.records.insert(
                id,
                Handoff {
                    id,
                    from: from.clone(),
                    to: to.clone(),
                    payload: payload.into(),
                    created_at: now,
                    source_manager: None,
                    destination_manager: None,
                },
            );
            Ok(id)
        })
    }

    /// Metadata for the authenticated local operator. Never includes remote actors or payloads.
    pub(crate) fn statuses(
        &self,
        policy: &impl Policy,
        profile: &str,
        now: u64,
    ) -> Vec<serde_json::Value> {
        self.state.records.values().rev().filter(|item| item.live(now) && (item.from.profile == profile || item.to.profile == profile)).map(|item| {
            let state = if !item.currently_allowed(policy, now) {
                "blocked"
            } else if item.approved(policy, now) {
                "ready for recipient"
            } else if item.source_approved(policy) {
                "awaiting destination manager"
            } else {
                "awaiting source manager"
            };
            serde_json::json!({"id":item.id,"source":item.from.profile,"target":item.to.profile,"state":state})
        }).collect()
    }

    pub(crate) fn pending(
        &self,
        policy: &impl Policy,
        manager: &Endpoint,
        now: u64,
    ) -> Vec<Handoff> {
        if policy.access(manager) != Access::Manager {
            return Vec::new();
        }
        self.state
            .records
            .values()
            .filter(|item| {
                let (applicable, prior) = if manager.profile == item.from.profile {
                    (manager != &item.from, &item.source_manager)
                } else {
                    (
                        manager.profile == item.to.profile && item.source_approved(policy),
                        &item.destination_manager,
                    )
                };
                applicable
                    && prior
                        .as_ref()
                        .is_none_or(|old| policy.access(old) != Access::Manager)
                    && item.currently_allowed(policy, now)
            })
            .cloned()
            .collect()
    }

    pub(crate) fn mailbox(&self, policy: &impl Policy, recipient: &Endpoint, now: u64) -> Vec<u64> {
        self.state
            .records
            .values()
            .filter(|item| &item.to == recipient && item.approved(policy, now))
            .map(|item| item.id)
            .collect()
    }

    pub(crate) fn review(
        &mut self,
        policy: &impl Policy,
        manager: &Endpoint,
        id: u64,
        approve: bool,
        now: u64,
    ) -> Result<()> {
        ensure!(
            policy.access(manager) == Access::Manager,
            "handoff not authorized"
        );
        self.edit(|state| {
            let item = state.records.get_mut(&id).context("handoff unavailable")?;
            ensure!(item.currently_allowed(policy, now), "handoff unavailable");
            let slot = if manager.profile == item.from.profile && manager != &item.from {
                &mut item.source_manager
            } else if manager.profile == item.to.profile && item.source_approved(policy) {
                &mut item.destination_manager
            } else {
                anyhow::bail!("handoff unavailable");
            };
            if approve {
                ensure!(
                    slot.as_ref()
                        .is_none_or(|old| policy.access(old) != Access::Manager),
                    "handoff already reviewed by this profile"
                );
                *slot = Some(manager.clone());
            } else {
                state.records.remove(&id);
            }
            Ok(())
        })
    }

    pub(crate) fn take(
        &mut self,
        policy: &impl Policy,
        recipient: &Endpoint,
        id: u64,
        now: u64,
    ) -> Result<Handoff> {
        self.edit(|state| {
            let item = state.records.get(&id).context("handoff unavailable")?;
            ensure!(
                &item.to == recipient && item.approved(policy, now),
                "handoff unavailable"
            );
            state.records.remove(&id).context("handoff unavailable")
        })
    }

    fn edit<T>(&mut self, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut next = self.state.clone();
        let result = change(&mut next)?;
        let directory = self.path.parent().context("handoff directory missing")?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file_mut(), &next)?;
        ensure!(
            file.as_file().metadata()?.len() <= MAX_BYTES,
            "handoff state exceeds limit"
        );
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|error| error.error)?;
        // Keep the in-memory view consistent if directory sync reports a
        // write whose durability is ambiguous. Never retry a delivery here.
        self.state = next;
        File::open(directory)?.sync_all()?;
        Ok(result)
    }
}

fn allowed_pair(policy: &impl Policy, from: &Endpoint, to: &Endpoint) -> bool {
    from.profile != to.profile
        && policy.peer_allowed(&from.profile, &to.profile)
        && policy.peer_allowed(&to.profile, &from.profile)
}

fn valid_endpoint(endpoint: &Endpoint) -> bool {
    let profile = &endpoint.profile;
    let actor = &endpoint.actor;
    !profile.is_empty()
        && profile.len() <= 64
        && profile
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        && !actor.is_empty()
        && actor.len() <= 128
        && actor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":@._-".contains(&byte))
}

fn valid_payload(payload: &str) -> bool {
    !payload.is_empty()
        && payload.len() <= MAX_PAYLOAD
        && !payload.chars().any(|ch| ch.is_control())
}

fn private_regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.permissions().mode() & 0o077 == 0,
                "handoff state must be a private regular file"
            );
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
