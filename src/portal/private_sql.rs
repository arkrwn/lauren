//! Separate owner-only databases, never shared with terminal or remote actors.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};

pub(crate) fn open(
    config: &Path,
    profile: &str,
    namespace: &str,
    create: bool,
) -> Result<Option<Connection>> {
    ensure!(
        crate::settings_store::name_valid(profile),
        "Unknown profile."
    );
    let name = config
        .file_name()
        .context("Missing configuration filename.")?;
    let key = ring::digest::digest(&ring::digest::SHA256, name.as_encoded_bytes());
    let key: String = key
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let directory = config.with_file_name(format!(".lauren-portal-{namespace}-{key}"));
    let missing = |e: &std::io::Error| e.kind() == ErrorKind::NotFound;
    if create
        && let Err(e) = DirBuilder::new().mode(0o700).create(&directory)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let directory_meta = match fs::symlink_metadata(&directory) {
        Ok(m) => m,
        Err(e) if !create && missing(&e) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let uid = rustix::process::geteuid().as_raw();
    ensure!(
        directory_meta.is_dir()
            && directory_meta.uid() == uid
            && directory_meta.mode() & 0o077 == 0,
        "Portal state directory must be private."
    );
    let file = directory.join(format!("{profile}.sqlite3"));
    if create
        && let Err(e) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let meta = match fs::symlink_metadata(&file) {
        Ok(m) => m,
        Err(e) if !create && missing(&e) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.uid() == uid && meta.nlink() == 1 && meta.mode() & 0o077 == 0,
        "Portal database must be a private regular file."
    );
    let db = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_millis(125))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;")?;
    Ok(Some(db))
}
