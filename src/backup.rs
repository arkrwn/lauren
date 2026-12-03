use anyhow::{Context, Result, ensure};
use lauren::config::Config;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

const MAX_MANIFEST: u64 = 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u8,
    settings: PathBuf,
    files: BTreeMap<PathBuf, String>,
}

pub(crate) fn guard(directory: &Path) -> Result<File> {
    let path = directory.join(".lauren-installation.lock");
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        ensure!(
            metadata.is_file(),
            "installation lock must be a regular file"
        );
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .context("cannot open installation lock")?;
    let metadata = lock.metadata()?;
    ensure!(
        metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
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

fn private_dirs(path: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}

fn secure_open(root: &Path, relative_path: &Path) -> Result<File> {
    ensure!(relative(relative_path), "invalid snapshot path");
    let mut path = root.to_path_buf();
    let mut parts = relative_path.components().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path)?;
        if parts.peek().is_some() {
            ensure!(metadata.is_dir(), "snapshot path crosses a non-directory");
        } else {
            ensure!(metadata.is_file(), "snapshot contains a non-regular file");
        }
    }
    Ok(File::open(path)?)
}

fn copy(root: &Path, target: &Path, path: &Path) -> Result<String> {
    let mut input = secure_open(root, path)?;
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

fn collect(
    root: &Path,
    path: &Path,
    unlock: Option<&Path>,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    let full = root.join(path);
    if unlock.is_some_and(|unlock| unlock == full)
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name == ".env"
                    || name.starts_with(".env.")
                    || name.ends_with(".lock")
                    || name.ends_with("-shm")
            })
    {
        return Ok(());
    }
    let metadata = fs::symlink_metadata(&full)?;
    if metadata.is_dir() {
        for entry in full.read_dir()? {
            collect(root, &path.join(entry?.file_name()), unlock, files)?;
        }
    } else {
        ensure!(
            metadata.is_file(),
            "installation state contains a non-regular file"
        );
        files.push(path.into());
    }
    Ok(())
}

pub(crate) fn backup(settings: &Path, destination: &Path) -> Result<PathBuf> {
    let settings = settings.canonicalize()?;
    let root = settings.parent().context("missing settings directory")?;
    let _guard = guard(root)?;
    let config = Config::load(&settings)?;
    let name = PathBuf::from(settings.file_name().context("missing settings filename")?);
    let unlock = std::env::var_os("LAUREN_VAULT_PASSWORD_FILE")
        .and_then(|path| PathBuf::from(path).canonicalize().ok());
    ensure!(
        unlock.as_ref() != Some(&settings),
        "settings path is the vault unlock file"
    );

    let mut files = vec![name.clone()];
    for skill in config
        .profiles
        .values()
        .flat_map(|profile| profile.skill_files.values())
    {
        let selected = root.join(skill).canonicalize()?;
        ensure!(
            unlock.as_ref() != Some(&selected),
            "skill path is the vault unlock file"
        );
        files.push(skill.clone());
    }
    if let Some(vault) = config.vault {
        ensure!(
            relative(&vault.path),
            "portable backups require a relative vault path inside the settings directory"
        );
        ensure!(
            unlock.as_ref() != Some(&root.join(&vault.path)),
            "vault path is the unlock file"
        );
        files.push(vault.path);
    }
    for entry in root.read_dir()? {
        let entry = entry?;
        let file_name = entry.file_name();
        if file_name.to_str().is_some_and(|name| {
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
            collect(root, Path::new(&file_name), unlock.as_deref(), &mut files)?;
        }
    }
    files.sort();
    files.dedup();
    let target = tempfile::Builder::new()
        .prefix("lauren-backup-")
        .tempdir_in(destination)?;
    let payload = target.path().join("files");
    let files = files
        .into_iter()
        .map(|path| Ok((path.clone(), copy(root, &payload, &path)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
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
    secure_open(snapshot, Path::new("manifest.json"))?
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
    let payload = snapshot.join("files");
    ensure!(
        fs::symlink_metadata(&payload)?.is_dir(),
        "invalid snapshot payload"
    );
    for (path, expected) in &manifest.files {
        ensure!(
            copy(&payload, target.path(), path)? == *expected,
            "snapshot checksum mismatch"
        );
    }
    let config = Config::load(&target.path().join(&manifest.settings))?;
    if let Some(vault) = config.vault {
        ensure!(
            relative(&vault.path) && manifest.files.contains_key(&vault.path),
            "snapshot is missing its configured vault"
        );
    }
    File::open(target.path())?.sync_all()?;
    Ok(target.keep())
}
