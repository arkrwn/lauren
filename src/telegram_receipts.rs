use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const RETENTION_SECS: u64 = 48 * 60 * 60;
const MAX_RECEIPTS: usize = 8192;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

pub struct Receipts<K = i64> {
    path: PathBuf,
    ids: BTreeMap<K, Receipt>,
    // Keep a separate inode locked for the lifetime of the polling worker.
    _lock: ReceiptLock,
}

struct ReceiptLock(File);

impl Drop for ReceiptLock {
    fn drop(&mut self) {
        // On Unix an inherited file description can outlive the worker briefly
        // while a concurrent child process starts. End ownership explicitly.
        let _ = self.0.unlock();
    }
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Claimed,
    Settled,
    Unconfirmed,
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
enum Receipt {
    Legacy(u64),
    Current { at: u64, outcome: Outcome },
}

impl Receipt {
    fn recent(self, now: u64) -> bool {
        let at = match self {
            Self::Legacy(at) | Self::Current { at, .. } => at,
        };
        now.saturating_sub(at) < RETENTION_SECS
    }
}

fn unresolved<K>(ids: &BTreeMap<K, Receipt>, now: u64) -> (usize, usize) {
    ids.values()
        .filter(|receipt| receipt.recent(now))
        .fold((0, 0), |(a, b), receipt| match receipt {
            Receipt::Current {
                outcome: Outcome::Claimed,
                ..
            } => (a + 1, b),
            Receipt::Current {
                outcome: Outcome::Unconfirmed,
                ..
            } => (a, b + 1),
            _ => (a, b),
        })
}

pub fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

pub(crate) trait ReceiptKey:
    Ord + Clone + serde::Serialize + serde::de::DeserializeOwned
{
    fn valid(&self) -> bool;
}
impl ReceiptKey for i64 {
    fn valid(&self) -> bool {
        (1..i64::MAX).contains(self)
    }
}
impl ReceiptKey for String {
    fn valid(&self) -> bool {
        !self.is_empty()
            && self.len() <= 96
            && self
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }
}
impl Receipts {
    pub fn open(directory: &Path, bot: u64) -> Result<Self> {
        Self::from_path(directory.join(format!(".lauren-telegram-{bot}.json")))
    }
}
impl Receipts<String> {
    pub fn for_slack(directory: &Path, profile: &str) -> Result<Self> {
        Self::from_path(directory.join(format!(".lauren-slack-{profile}.json")))
    }
}
impl<K: ReceiptKey> Receipts<K> {
    fn from_path(path: PathBuf) -> Result<Self> {
        let lock_path = path.with_extension("lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        check_regular(&lock_path)?;
        let lock = options.open(&lock_path)?;
        lock.try_lock()
            .context("channel receipt state is already locked or unavailable")?;
        let lock = ReceiptLock(lock);
        let ids = read_ids(&path)?;
        Ok(Self {
            path,
            ids,
            _lock: lock,
        })
    }

    /// Record a decision not to dispatch this update twice. Returning true
    /// requires the receipt to be durable before any external request.
    pub fn contains_recent(&self, id: &K, now: u64) -> bool {
        self.ids.get(id).is_some_and(|seen| seen.recent(now))
    }

    pub fn claim(&mut self, id: K, now: u64) -> Result<bool> {
        ensure!(id.valid(), "invalid event identifier");
        self.ids.retain(|_, seen| seen.recent(now));
        if self.ids.contains_key(&id) {
            return Ok(false);
        }
        ensure!(self.ids.len() < MAX_RECEIPTS, "channel receipt state full");
        self.ids.insert(
            id.clone(),
            Receipt::Current {
                at: now,
                outcome: Outcome::Claimed,
            },
        );
        if let Err(error) = self.save() {
            self.ids.remove(&id);
            return Err(error);
        }
        Ok(true)
    }

    pub fn unresolved(&self, now: u64) -> (usize, usize) {
        unresolved(&self.ids, now)
    }

    pub fn finish(&mut self, id: &K, outcome: Outcome) -> Result<()> {
        let Some(Receipt::Current {
            at,
            outcome: Outcome::Claimed,
        }) = self.ids.get(id).copied()
        else {
            return Ok(());
        };
        self.ids
            .insert(id.clone(), Receipt::Current { at, outcome });
        if let Err(error) = self.save() {
            self.ids.insert(
                id.clone(),
                Receipt::Current {
                    at,
                    outcome: Outcome::Claimed,
                },
            );
            return Err(error);
        }
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let directory = self
            .path
            .parent()
            .context("missing channel state directory")?;
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(temp.as_file_mut(), &self.ids)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path).map_err(|error| error.error)?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }
}

pub fn inspect<K: ReceiptKey>(path: &Path) -> Result<(usize, usize)> {
    Ok(unresolved(&read_ids::<K>(path)?, now()?))
}

fn read_ids<K: ReceiptKey>(path: &Path) -> Result<BTreeMap<K, Receipt>> {
    let ids: BTreeMap<K, Receipt> = if check_regular(path)? {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "channel receipt state too large"
        );
        serde_json::from_slice(&bytes).context("invalid channel receipt state")?
    } else {
        BTreeMap::new()
    };
    ensure!(
        ids.len() <= MAX_RECEIPTS && ids.keys().all(ReceiptKey::valid),
        "invalid channel receipt state"
    );
    Ok(ids)
}

fn check_regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "channel state path is not a regular file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    meta.permissions().mode() & 0o077 == 0,
                    "channel state is not private"
                );
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn reports_interruptions_and_ambiguity_without_replaying_after_restart() {
        use std::io::Write;

        let dir = tempdir().unwrap();
        let path = dir.path().join(".lauren-telegram-123.json");
        let mut fixture = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        fixture.write_all(br#"{"1":1000}"#).unwrap();
        fixture.persist(&path).unwrap();
        let mut receipts = Receipts::open(dir.path(), 123).unwrap();
        for id in [2, 3, 4] {
            assert!(receipts.claim(id, 1000).unwrap());
        }
        receipts.finish(&3, Outcome::Settled).unwrap();
        receipts.finish(&4, Outcome::Unconfirmed).unwrap();
        drop(receipts);
        let mut reopened = Receipts::open(dir.path(), 123).unwrap();
        assert_eq!(reopened.unresolved(1001), (1, 1));
        for id in 1..=4 {
            assert!(!reopened.claim(id, 1001).unwrap());
        }
        assert_eq!(reopened.unresolved(1000 + RETENTION_SECS), (0, 0));
    }

    #[test]
    fn claims_survive_restart_without_blocking_other_bots() {
        let d = tempdir().unwrap();
        let mut receipts = Receipts::open(d.path(), 123).unwrap();
        assert!(receipts.claim(10, 1_000).unwrap());
        drop(receipts);
        let mut restarted = Receipts::open(d.path(), 123).unwrap();
        assert!(!restarted.claim(10, 1_001).unwrap());
        assert!(restarted.claim(11, 1_001).unwrap());
        let mut other = Receipts::open(d.path(), 456).unwrap();
        assert!(other.claim(10, 1_001).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn worker_shutdown_releases_lock_even_if_a_duplicate_descriptor_outlives_it() {
        let d = tempdir().unwrap();
        let mut first = Receipts::open(d.path(), 123).unwrap();
        let duplicate = first._lock.0.try_clone().unwrap();
        assert!(first.claim(10, 1_000).unwrap());
        assert!(Receipts::open(d.path(), 123).is_err());
        drop(first);
        let mut second = Receipts::open(d.path(), 123).unwrap();
        assert!(!second.claim(10, 1_001).unwrap());
        drop(duplicate);
        assert!(Receipts::open(d.path(), 123).is_err());
    }

    #[test]
    fn an_old_id_can_be_reused_after_retention() {
        let d = tempdir().unwrap();
        let mut receipts = Receipts::open(d.path(), 123).unwrap();
        assert!(receipts.claim(30, 1_000).unwrap());
        assert!(
            !receipts.claim(30, 900).unwrap(),
            "wall time went backwards"
        );
        assert!(!receipts.claim(30, 1_000 + RETENTION_SECS - 1).unwrap());
        assert!(receipts.claim(30, 1_000 + RETENTION_SECS).unwrap());
    }

    #[test]
    fn write_failure_does_not_allow_dispatch_or_consume_the_receipt() {
        let d = tempdir().unwrap();
        let mut receipts = Receipts::open(d.path(), 123).unwrap();
        let path = d.path().join(".lauren-telegram-123.json");
        std::fs::create_dir(&path).unwrap();
        assert!(receipts.claim(8, 1_000).is_err());
        std::fs::remove_dir(path).unwrap();
        assert!(receipts.claim(8, 1_001).unwrap());
    }

    #[test]
    fn full_state_refuses_new_claims_but_accepts_duplicate_checks() {
        let d = tempdir().unwrap();
        let mut receipts = Receipts::open(d.path(), 123).unwrap();
        for id in 1..=MAX_RECEIPTS as i64 {
            receipts.ids.insert(id, Receipt::Legacy(1_000));
        }
        assert!(receipts.claim(10_000, 1_001).is_err());
        assert!(!receipts.claim(8, 1_001).unwrap());
        assert!(receipts.claim(10_000, 1_000 + RETENTION_SECS).unwrap());
    }

    #[test]
    fn requires_exclusive_lock_for_a_bot_and_rejects_corruption() {
        let d = tempdir().unwrap();
        let locked = Receipts::open(d.path(), 123).unwrap();
        assert!(Receipts::open(d.path(), 123).is_err());
        drop(locked);
        let mut receipts = Receipts::open(d.path(), 123).unwrap();
        receipts.claim(1, 1_000).unwrap();
        drop(receipts);
        std::fs::write(d.path().join(".lauren-telegram-123.json"), b"broken").unwrap();
        assert!(Receipts::open(d.path(), 123).is_err());
    }
}
