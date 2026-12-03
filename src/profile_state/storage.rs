use super::Data;
use anyhow::{Context, Result, ensure};
use ring::digest::{SHA256, digest};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 3 * 1024 * 1024;

pub(super) fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn digest_name(value: &[u8]) -> String {
    digest(&SHA256, value)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn private(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                },
                "unexpected file type in profile state"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(
                    meta.mode() & 0o077 == 0,
                    "profile state must be owner-private"
                );
                ensure!(
                    directory || meta.nlink() == 1,
                    "profile state has multiple links"
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn parent(path: &Path) -> Result<&Path> {
    let p = path.parent().context("missing parent directory")?;
    Ok(if p.as_os_str().is_empty() {
        Path::new(".")
    } else {
        p
    })
}

fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(parent(path)?)?.sync_all()?;
    Ok(())
}

fn private_directory(path: &Path) -> Result<()> {
    let mut opts = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        opts.mode(0o700);
    }
    match opts.create(path) {
        Ok(()) => sync_parent(path)?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    ensure!(private(path, true)?, "profile state directory missing");
    Ok(())
}

fn read(path: &Path, profile: &str) -> Result<Data> {
    ensure!(private(path, false)?, "profile snapshot missing");
    let mut bytes = Vec::new();
    File::open(path)?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "profile state too large");
    let data: Data =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid profile snapshot"))?;
    data.validate(profile)?;
    Ok(data)
}

fn write(path: &Path, data: &Data, replace: bool) -> Result<()> {
    let bytes = serde_json::to_vec(data)?;
    ensure!(bytes.len() <= LIMIT, "profile state too large");
    let mut temp = tempfile::NamedTempFile::new_in(parent(path)?)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map_err(|e| e.error)?;
    sync_parent(path)
}

pub(super) struct Store {
    profile: String,
    path: PathBuf,
    _lock: File,
}

impl Store {
    fn path(config: &Path, profile: &str) -> Result<PathBuf> {
        let config = config
            .canonicalize()
            .context("cannot locate profile settings")?;
        let namespace = digest_name(
            config
                .file_name()
                .context("missing settings filename")?
                .as_encoded_bytes(),
        );
        let directory = parent(&config)?.join(format!(".lauren-memory-{namespace}"));
        Ok(directory
            .join(digest_name(profile.as_bytes()))
            .with_extension("json"))
    }

    pub(super) fn existing(config: &Path, profile: &str) -> Result<Option<Self>> {
        let path = Self::path(config, profile)?;
        if !private(parent(&path)?, true)? || !private(&path, false)? {
            return Ok(None);
        }
        Self::open(config, profile).map(Some)
    }

    pub(super) fn open(config: &Path, profile: &str) -> Result<Self> {
        let path = Self::path(config, profile)?;
        private_directory(parent(&path)?)?;
        let lock_path = path.with_extension("lock");
        private(&lock_path, false)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lock = opts.open(&lock_path)?;
        lock.try_lock()
            .context("profile state is busy or unavailable")?;
        private(&lock_path, false)?;
        Ok(Self {
            profile: profile.into(),
            path,
            _lock: lock,
        })
    }
    pub(super) fn load(&self, now: u64) -> Result<Data> {
        let mut data = if private(&self.path, false)? {
            read(&self.path, &self.profile)?
        } else {
            Data::new(&self.profile)
        };
        if data.prune(now) {
            self.save(&data)?;
        }
        Ok(data)
    }
    pub(super) fn save(&self, data: &Data) -> Result<()> {
        data.validate(&self.profile)?;
        private(&self.path, false)?;
        write(&self.path, data, true)
    }
    pub(super) fn backup(&self, dest: &Path, now: u64) -> Result<()> {
        write(dest, &self.load(now)?, false)
    }
    pub(super) fn restore(&self, src: &Path, now: u64) -> Result<()> {
        let mut data = read(src, &self.profile)?;
        data.prune(now);
        self.save(&data)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DAY, Kind, Scope, Target};
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn expiry_survives_restart_and_restore_at_retention_boundary() {
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("settings.toml");
        fs::write(&cfg, "").unwrap();
        let backup = dir.path().join("backup");
        let store = Store::open(&cfg, "a").unwrap();
        let mut data = store.load(10).unwrap();
        for kind in [Kind::Work, Kind::Daily, Kind::Curated] {
            data.put(
                Scope::new("telegram:17", "telegram:17").unwrap(),
                Target::Memory(kind),
                "fixture".into(),
                "text".into(),
                10,
            )
            .unwrap();
        }
        store.save(&data).unwrap();
        store.backup(&backup, 10).unwrap();
        assert_eq!(store.load(0).unwrap().memories.len(), 3);
        assert_eq!(store.load(3609).unwrap().memories.len(), 3);
        assert_eq!(store.load(3610).unwrap().memories.len(), 2);
        drop(store);
        let store = Store::open(&cfg, "a").unwrap();
        assert_eq!(store.load(10 + DAY - 1).unwrap().memories.len(), 2);
        store.restore(&backup, 10 + DAY).unwrap();
        let data = store.load(10 + DAY).unwrap();
        assert_eq!(data.memories.len(), 1);
        assert!(matches!(data.memories[0].kind, Kind::Curated));
    }

    #[cfg(unix)]
    #[test]
    fn exclusive_private_state_and_recovery_from_corrupt_snapshot() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempdir().unwrap();
        let cfg = dir.path().join("settings.toml");
        fs::write(&cfg, "").unwrap();
        let store = Store::open(&cfg, "a").unwrap();
        assert!(Store::open(&cfg, "a").is_err());
        assert!(Store::open(&cfg, "b").is_ok());
        store.save(&Data::new("a")).unwrap();
        let backup = dir.path().join("backup");
        store.backup(&backup, 100).unwrap();
        for p in [&backup, &store.path, &store.path.with_extension("lock")] {
            assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o077, 0);
        }
        fs::write(
            store.path.parent().unwrap().join(".interrupted-write"),
            b"broken",
        )
        .unwrap();
        assert!(store.load(100).is_ok());
        fs::write(&store.path, b"broken").unwrap();
        assert!(store.load(100).is_err());
        store.restore(&backup, 100).unwrap();
        assert!(store.load(100).is_ok());
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.restore(&backup, 100).is_err());
        fs::remove_file(&store.path).unwrap();
        symlink(&backup, &store.path).unwrap();
        assert!(store.load(100).is_err());
        assert!(store.save(&Data::new("a")).is_err());
        assert!(!store.path.read_link().unwrap().as_os_str().is_empty());
    }
}
