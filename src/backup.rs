use anyhow::{Context, Result, ensure};
use lauren::config::Config;
use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 16_384;
const MAX_DEPTH: usize = 32;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const INPUT: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u8,
    settings: PathBuf,
    files: BTreeMap<PathBuf, String>,
}

pub(crate) fn guard(directory: &Path) -> Result<File> {
    let directory = open(directory, DIRECTORY, Mode::empty())?;
    let lock = File::from(
        openat(
            &directory,
            ".lauren-installation.lock",
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .context("cannot open installation lock")?,
    );
    let metadata = lock.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.uid() == rustix::process::geteuid().as_raw()
            && metadata.mode() & 0o077 == 0,
        "installation lock must be a private regular file"
    );
    lock.try_lock()
        .context("installation in use; stop Lauren before continuing")?;
    Ok(lock)
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn external_secret(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str().to_str().is_some_and(|name| {
            name == ".env" || name.starts_with(".env.") || name.starts_with(".lauren-webhook-keys-")
        })
    })
}

fn private_dirs(path: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}

fn trusted_owner(uid: u32) -> bool {
    uid == 0 || uid == rustix::process::geteuid().as_raw()
}

fn trusted_directory(fd: &impl AsFd) -> Result<()> {
    let metadata = File::from(fd.as_fd().try_clone_to_owned()?).metadata()?;
    ensure!(
        metadata.is_dir() && trusted_owner(metadata.uid()) && metadata.mode() & 0o022 == 0,
        "snapshot directory must be owner-trusted and not writable by group or others"
    );
    Ok(())
}

fn secure_parent<'a>(root: &impl AsFd, path: &'a Path) -> Result<(OwnedFd, &'a OsStr)> {
    ensure!(relative(path), "invalid snapshot path");
    let mut parent = root.as_fd().try_clone_to_owned()?;
    trusted_directory(&parent)?;
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(part)) = parts.next() {
        if parts.peek().is_none() {
            return Ok((parent, part));
        }
        parent = openat(&parent, part, DIRECTORY, Mode::empty())
            .context("snapshot path crosses a non-directory")?;
        trusted_directory(&parent)?;
    }
    anyhow::bail!("invalid snapshot path")
}

fn secure_open(root: &impl AsFd, path: &Path) -> Result<File> {
    let (parent, entry) = secure_parent(root, path)?;
    let file = File::from(openat(&parent, entry, INPUT, Mode::empty())?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && trusted_owner(meta.uid())
            && meta.mode() & 0o022 == 0,
        "snapshot file must be a trusted regular file without hard links or group/other write access"
    );
    Ok(file)
}

fn copy(root: &impl AsFd, target: &Path, path: &Path) -> Result<String> {
    copy_open(secure_open(root, path)?, target, path)
}

fn copy_open(mut input: File, target: &Path, path: &Path) -> Result<String> {
    let output = target.join(path);
    private_dirs(output.parent().context("snapshot has no directory")?)?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(output)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut bytes = [0; 32 * 1024];
    loop {
        let count = input.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
        output.write_all(&bytes[..count])?;
    }
    output.sync_all()?;
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[derive(Clone, Copy)]
enum Include {
    State,
    Markdown,
    SingleFile,
}

struct Collection<'a> {
    root_path: &'a Path,
    unlock: Option<&'a Path>,
    target: &'a Path,
    files: BTreeMap<PathBuf, bool>,
    remaining: usize,
}

impl Collection<'_> {
    fn visit(
        &mut self,
        parent: &impl AsFd,
        name: &OsStr,
        path: &Path,
        policy: Include,
        depth: usize,
    ) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .context("snapshot entry limit reached")?;
        let optional = !matches!(policy, Include::State);
        if optional && depth > MAX_DEPTH {
            return Ok(());
        }
        ensure!(depth <= MAX_DEPTH, "snapshot directory depth limit reached");
        let absolute = self.root_path.join(path);
        if self.target == absolute
            || self.unlock.is_some_and(|unlock| unlock == absolute)
            || external_secret(path)
            || name.to_str().is_some_and(|name| {
                name.ends_with(".lock")
                    || name.ends_with("-shm")
                    || (matches!(policy, Include::Markdown) && name.starts_with('.'))
            })
        {
            return Ok(());
        }
        let metadata = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(Errno::NOENT) => return Ok(()),
            Err(_) if optional => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if !trusted_owner(metadata.st_uid) || metadata.st_mode & 0o022 != 0 {
            ensure!(optional, "installation state is not owner-trusted");
            return Ok(());
        }
        match FileType::from_raw_mode(metadata.st_mode) {
            FileType::Directory if !matches!(policy, Include::SingleFile) => {
                let directory = openat(parent, name, DIRECTORY, Mode::empty())
                    .map_err(anyhow::Error::from)
                    .and_then(|fd| {
                        trusted_directory(&fd)?;
                        Ok(fd)
                    });
                let directory = match directory {
                    Ok(fd) => fd,
                    Err(_) if optional => return Ok(()),
                    Err(e) => return Err(e),
                };
                for entry in Dir::read_from(&directory)? {
                    let entry = entry?;
                    let name = OsStr::from_bytes(entry.file_name().to_bytes());
                    if name != "." && name != ".." {
                        self.visit(&directory, name, &path.join(name), policy, depth + 1)?;
                    }
                }
            }
            FileType::RegularFile => {
                if optional && metadata.st_nlink != 1 {
                    return Ok(());
                }
                if !matches!(policy, Include::Markdown)
                    || matches!(
                        path.extension().and_then(OsStr::to_str),
                        Some("md" | "markdown")
                    )
                {
                    self.files
                        .entry(path.into())
                        .and_modify(|old| *old &= optional)
                        .or_insert(optional);
                }
            }
            FileType::Socket if matches!(policy, Include::State) => (),
            _ if optional => (),
            _ => anyhow::bail!("installation state contains a non-regular file"),
        }
        Ok(())
    }

    fn optional(&mut self, root: &impl AsFd, path: &Path, policy: Include) -> Result<()> {
        let (parent, name) = match secure_parent(root, path) {
            Ok(v) => v,
            Err(_) if !matches!(policy, Include::State) => return Ok(()),
            Err(e) if e.downcast_ref::<Errno>() == Some(&Errno::NOENT) => return Ok(()),
            Err(e) => return Err(e),
        };
        self.visit(&parent, name, path, policy, 0)
    }
}

fn usual_profile_dirs(settings: &Path, cfg: &Config) -> impl Iterator<Item = PathBuf> {
    let standard = settings == Path::new("lauren.toml");
    cfg.profiles
        .keys()
        .filter(move |name| standard && crate::settings_store::name_valid(name))
        .map(|name| Path::new("profiles").join(name))
}

pub(crate) fn backup(settings: &Path, destination: &Path) -> Result<PathBuf> {
    let settings = settings.canonicalize()?;
    let root = settings.parent().context("missing settings directory")?;
    let root_fd = open(root, DIRECTORY, Mode::empty())?;
    trusted_directory(&root_fd)?;
    let _guard = guard(root)?;
    let name = PathBuf::from(settings.file_name().context("missing settings filename")?);
    let unlock = std::env::var_os("LAUREN_VAULT_PASSWORD_FILE")
        .and_then(|path| PathBuf::from(path).canonicalize().ok());
    ensure!(
        !external_secret(&name) && unlock.as_ref() != Some(&settings),
        "settings path names an external secret or the vault unlock file"
    );

    let mut raw = String::new();
    secure_open(&root_fd, &name)?
        .take(MAX_MANIFEST + 1)
        .read_to_string(&mut raw)?;
    ensure!(raw.len() as u64 <= MAX_MANIFEST, "settings file too large");
    let config: Config = toml::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("invalid settings TOML at byte range {:?}", e.span()))?;
    config.validate()?;

    let mut required = BTreeMap::new();
    for asset in config.profiles.values().flat_map(|profile| {
        profile
            .soul_file
            .iter()
            .chain(&profile.rules_file)
            .chain(profile.skill_files.values())
    }) {
        ensure!(
            relative(asset)
                && !external_secret(asset)
                && unlock.as_ref() != Some(&root.join(asset)),
            "profile asset must be a relative path that does not contain external secrets"
        );
        secure_open(&root_fd, asset)?;
        required.insert(asset.clone(), false);
    }
    if let Some(vault) = &config.vault {
        ensure!(
            relative(&vault.path),
            "portable backups require a relative vault path inside the settings directory"
        );
        ensure!(
            !external_secret(&vault.path) && unlock.as_ref() != Some(&root.join(&vault.path)),
            "vault path names an external secret or the unlock file"
        );
        secure_open(&root_fd, &vault.path)?;
        required.insert(vault.path.clone(), false);
    }
    Config::load(&settings).context("installation contains invalid profile settings or assets")?;

    let target = tempfile::Builder::new()
        .prefix("lauren-backup-")
        .tempdir_in(destination)?;
    let payload = target.path().join("files");
    let settings_hash = copy(&root_fd, &payload, &name)?;
    let original_hash: String = ring::digest::digest(&ring::digest::SHA256, raw.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(
        settings_hash == original_hash,
        "settings changed while backing up; retry"
    );

    let target_dir = target.path().canonicalize()?;
    let mut collection = Collection {
        root_path: root,
        unlock: unlock.as_deref(),
        target: &target_dir,
        files: required,
        remaining: MAX_ENTRIES,
    };
    for profile in usual_profile_dirs(&name, &config) {
        for basename in ["README.md", "mcp.example.toml"] {
            collection.optional(&root_fd, &profile.join(basename), Include::SingleFile)?;
        }
        for folder in ["memory", "knowledge"] {
            collection.optional(&root_fd, &profile.join(folder), Include::Markdown)?;
        }
    }
    // The portal's Notes keys. Without vault.key the encrypted notes in each
    // workspace's Private folder cannot be opened after a restore.
    for key in ["vault.key", "notes.key"] {
        collection.optional(
            &root_fd,
            &Path::new("private-notes").join(key),
            Include::SingleFile,
        )?;
    }
    for entry in Dir::read_from(&root_fd)? {
        let entry = entry?;
        if entry.file_name().to_str().is_ok_and(|name| {
            [
                ".lauren-actions-",
                ".lauren-memory-",
                ".lauren-history-",
                ".lauren-telegram-",
                ".lauren-slack-",
                ".lauren-whatsapp-",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        }) {
            let file_name = OsStr::from_bytes(entry.file_name().to_bytes());
            collection.visit(&root_fd, file_name, Path::new(file_name), Include::State, 0)?;
        }
    }
    ensure!(
        collection.files.len() <= MAX_ENTRIES,
        "snapshot entry limit reached"
    );
    let mut files = BTreeMap::from([(name.clone(), settings_hash)]);
    for (path, optional) in collection.files {
        if path == name {
            continue;
        }
        let input = match secure_open(&root_fd, &path) {
            Ok(input) => input,
            Err(_) if optional => continue,
            Err(e) => return Err(e),
        };
        files.insert(path.clone(), copy_open(input, &payload, &path)?);
    }
    Config::load(&payload.join(&name)).context("snapshot is missing valid profile assets")?;
    let manifest = Manifest {
        format: 1,
        settings: name,
        files,
    };
    let manifest = serde_json::to_vec_pretty(&manifest)?;
    ensure!(
        manifest.len() as u64 <= MAX_MANIFEST,
        "snapshot manifest too large"
    );
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(target.path().join("manifest.json"))?;
    file.write_all(&manifest)?;
    file.sync_all()?;
    File::open(target.path())?.sync_all()?;
    Ok(target.keep())
}

pub(crate) fn restore(snapshot: &Path, destination: &Path) -> Result<PathBuf> {
    let mut input = Vec::new();
    let snapshot = open(snapshot, DIRECTORY, Mode::empty())?;
    secure_open(&snapshot, Path::new("manifest.json"))?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut input)?;
    ensure!(
        input.len() as u64 <= MAX_MANIFEST,
        "snapshot manifest too large"
    );
    let manifest: Manifest = serde_json::from_slice(&input).context("invalid snapshot manifest")?;
    ensure!(
        manifest.format == 1
            && manifest.settings.components().count() == 1
            && relative(&manifest.settings)
            && manifest.files.contains_key(&manifest.settings),
        "invalid snapshot settings entry"
    );
    let target = tempfile::Builder::new()
        .prefix("lauren-restored-")
        .tempdir_in(destination)?;
    let payload =
        openat(&snapshot, "files", DIRECTORY, Mode::empty()).context("invalid snapshot payload")?;
    ensure!(
        manifest.files.len() <= MAX_ENTRIES + 1,
        "snapshot entry limit reached"
    );
    for (path, expected) in &manifest.files {
        ensure!(
            !external_secret(path),
            "snapshot contains a non-portable secret path"
        );
        ensure!(
            copy(&payload, target.path(), path)? == *expected,
            "snapshot checksum mismatch"
        );
    }
    let config = Config::load(&target.path().join(&manifest.settings))?;
    for profile in usual_profile_dirs(&manifest.settings, &config) {
        for folder in ["memory", "knowledge", "skills"] {
            private_dirs(&target.path().join(&profile).join(folder))?;
        }
    }
    if let Some(vault) = config.vault {
        ensure!(
            relative(&vault.path) && manifest.files.contains_key(&vault.path),
            "snapshot is missing its configured vault"
        );
    }
    File::open(target.path())?.sync_all()?;
    Ok(target.keep())
}
