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
    ids: BTreeMap<K, u64>,
    // Keep a separate inode locked for the lifetime of the polling worker.
    _lock: File,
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
        self.ids
            .get(id)
            .is_some_and(|seen| now.saturating_sub(*seen) < RETENTION_SECS)
    }

    pub fn claim(&mut self, id: K, now: u64) -> Result<bool> {
        ensure!(id.valid(), "invalid event identifier");
        self.ids
            .retain(|_, seen| now.saturating_sub(*seen) < RETENTION_SECS);
        if self.ids.contains_key(&id) {
            return Ok(false);
        }
        ensure!(self.ids.len() < MAX_RECEIPTS, "channel receipt state full");
        self.ids.insert(id.clone(), now);
        if let Err(error) = self.save() {
            self.ids.remove(&id);
            return Err(error);
        }
        Ok(true)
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

pub fn inspect<K: ReceiptKey>(path: &Path) -> Result<()> {
    read_ids::<K>(path).map(|_| ())
}

fn read_ids<K: ReceiptKey>(path: &Path) -> Result<BTreeMap<K, u64>> {
    let ids: BTreeMap<K, u64> = if check_regular(path)? {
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
            receipts.ids.insert(id, 1_000);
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
