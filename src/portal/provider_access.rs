use anyhow::{Context, Result, ensure};
use lauren::vault;
use std::{
    env,
    fs::{self, File, Permissions},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const SAVE_DIR: &str = "LAUREN_PORTAL_UNLOCK_DIR";
const HOST_FILE: &str = "LAUREN_VAULT_PASSWORD_FILE";
const NAME: &str = "chat-vault.unlock";
struct TemporaryAccess {
    config: PathBuf,
    pass: Zeroizing<String>,
    expires: Instant,
}
static TEMPORARY: Mutex<Option<TemporaryAccess>> = Mutex::new(None);

pub(super) fn authorize_session(config: &Path, pass: &str) -> Result<()> {
    let mut slot = TEMPORARY
        .lock()
        .map_err(|_| anyhow::anyhow!("Provider access unavailable."))?;
    *slot = Some(TemporaryAccess {
        config: config.to_owned(),
        pass: Zeroizing::new(pass.to_owned()),
        expires: Instant::now() + Duration::from_secs(8 * 3600),
    });
    Ok(())
}

pub(super) fn end_session(config: &Path) {
    if let Ok(mut slot) = TEMPORARY.lock()
        && slot.as_ref().is_some_and(|entry| entry.config == config)
    {
        *slot = None;
    }
}

fn temporary_passphrase(config: &Path) -> Option<Zeroizing<String>> {
    let mut slot = TEMPORARY.lock().ok()?;
    if slot
        .as_ref()
        .is_some_and(|entry| entry.expires <= Instant::now())
    {
        *slot = None;
    }
    let entry = slot.as_ref().filter(|entry| entry.config == config)?;
    Some(Zeroizing::new(entry.pass.to_string()))
}

pub(super) fn session_active(config: &Path) -> bool {
    temporary_passphrase(config).is_some()
}

pub(super) fn automatic(path: &Path) -> bool {
    env::var_os(HOST_FILE).is_some() || remembered(path) || session_active(path)
}

pub(super) fn remembered(config: &Path) -> bool {
    configured_path(config)
        .ok()
        .flatten()
        .is_some_and(|path| path.exists())
}

pub(super) fn can_remember(config: &Path) -> bool {
    env::var_os(HOST_FILE).is_none() && configured_path(config).ok().flatten().is_some()
}

fn configured_path(config: &Path) -> Result<Option<PathBuf>> {
    let Some(dir) = env::var_os(SAVE_DIR) else {
        return Ok(None);
    };
    unlock_path(config, Path::new(&dir)).map(Some)
}

/// The operator configures a private directory outside the profile tree.
/// Walking to root also rejects group-writable ancestors. Sticky temp roots
/// are safe ancestors of the real private directory, not destinations.
fn unlock_path(config: &Path, dir: &Path) -> Result<PathBuf> {
    let dir_canonical = dir
        .canonicalize()
        .context("Private server unlock directory is not available.")?;
    let state = config.parent().unwrap_or(Path::new(".")).canonicalize()?;
    ensure!(
        dir.is_absolute() && dir == dir_canonical && !dir.starts_with(state),
        "Server unlock must use a canonical directory outside settings."
    );
    let uid = rustix::process::geteuid().as_raw();
    for (index, ancestor) in dir.ancestors().enumerate() {
        let m = fs::symlink_metadata(ancestor)?;
        let mode = m.mode();
        ensure!(
            m.is_dir()
                && if index == 0 {
                    m.uid() == uid && mode & 0o077 == 0
                } else {
                    (m.uid() == 0 || m.uid() == uid)
                        && (mode & 0o022 == 0 || (m.uid() == 0 && mode & 0o1000 != 0))
                },
            "Server unlock directory and its parents must be trusted."
        );
    }
    Ok(dir.join(NAME))
}

pub(crate) fn passphrase(config: &Path) -> Result<Zeroizing<String>> {
    if let Some(pass) = temporary_passphrase(config) {
        return Ok(pass);
    }
    if env::var_os(HOST_FILE).is_some() {
        vault::passphrase(false)
    } else {
        vault::passphrase_file(&configured_path(config)?.context("No automatic provider unlock.")?)
    }
}

fn task_path(config: &Path) -> Result<Option<PathBuf>> {
    Ok(configured_path(config)?.map(|path| path.with_file_name("task-vault.unlock")))
}

pub(super) fn tasks_remembered(config: &Path) -> bool {
    task_path(config)
        .ok()
        .flatten()
        .is_some_and(|path| path.is_file())
}

pub(super) fn tasks_automatic(config: &Path) -> bool {
    env::var_os(HOST_FILE).is_some() || tasks_remembered(config)
}

pub(super) fn task_passphrase(config: &Path) -> Result<Zeroizing<String>> {
    if env::var_os(HOST_FILE).is_some() {
        vault::passphrase(false)
    } else {
        vault::passphrase_file(&task_path(config)?.context("No automatic Vault access for tasks.")?)
    }
}

pub(super) fn remember_tasks(config: &Path, passphrase: &str, save: bool) -> Result<()> {
    ensure!(
        env::var_os(HOST_FILE).is_none(),
        "Server credentials are managed by the operator."
    );
    let target = task_path(config)?.context("Server unlock is disabled.")?;
    update(&target, passphrase, save)
}

fn check_target(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) => ensure!(
            info.is_file()
                && info.uid() == rustix::process::geteuid().as_raw()
                && info.nlink() == 1
                && info.mode() & 0o077 == 0,
            "Existing server unlock file is not private."
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

/// Called only after the same request proves the current Vault passphrase.
pub(super) fn remember(config: &Path, passphrase: &str, save: bool) -> Result<()> {
    ensure!(
        env::var_os(HOST_FILE).is_none(),
        "Server credentials are managed by the operator."
    );
    let target = configured_path(config)?.context("Server unlock is disabled.")?;
    update(&target, passphrase, save)
}

fn update(target: &Path, passphrase: &str, save: bool) -> Result<()> {
    check_target(target)?;
    let dir = target
        .parent()
        .context("Invalid server unlock directory.")?;
    if save {
        ensure!(
            (12..=4096).contains(&passphrase.len()) && !passphrase.ends_with(['\r', '\n']),
            "A server unlock passphrase must be 12 to 4096 bytes without a trailing line break."
        );
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.as_file()
            .set_permissions(Permissions::from_mode(0o600))?;
        temp.write_all(passphrase.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(target).map_err(|err| err.error)?;
    } else {
        match fs::remove_file(target) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn accepts_only_private_dedicated_storage_and_can_revoke_it() -> Result<()> {
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        // tempfile creates the directory under the process umask; pin a
        // trusted mode so a group-writable umask does not fail the parent check.
        fs::set_permissions(&root, Permissions::from_mode(0o700))?;
        let state = root.join("settings");
        let outside = root.join("server");
        fs::create_dir_all(&state)?;
        fs::create_dir_all(&outside)?;
        fs::set_permissions(&outside, Permissions::from_mode(0o700))?;
        let config = state.join("lauren.toml");
        assert!(unlock_path(&config, &state).is_err());
        let target = unlock_path(&config, &outside)?;
        let fixture = "only a synthetic portal passphrase";
        update(&target, fixture, true)?;
        assert_eq!(fs::metadata(&target)?.mode() & 0o777, 0o600);
        assert_eq!(vault::passphrase_file(&target)?.as_str(), fixture);
        update(&target, fixture, false)?;
        assert!(!target.exists());
        let marker = outside.join("marker");
        fs::write(&marker, b"keep")?;
        symlink(&marker, &target)?;
        assert!(update(&target, fixture, true).is_err());
        assert!(update(&target, fixture, false).is_err());
        assert_eq!(fs::read(&marker)?, b"keep");
        fs::set_permissions(&outside, Permissions::from_mode(0o770))?;
        assert!(unlock_path(&config, &outside).is_err());
        Ok(())
    }
}
