use anyhow::{Context, Result, ensure};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    num::NonZeroU32,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"LAUREN01";
const MAX_FILE: u64 = 1024 * 1024;
const HEADER: usize = 8 + 16 + 12;
const ITERATIONS: u32 = 600_000;

#[derive(Default)]
pub struct Vault(BTreeMap<String, BTreeMap<String, String>>);

impl Drop for Vault {
    fn drop(&mut self) {
        for values in self.0.values_mut() {
            for value in values.values_mut() {
                value.zeroize();
            }
        }
    }
}
impl Vault {
    pub fn get(&self, profile: &str, name: &str) -> Option<&str> {
        self.0.get(profile)?.get(name).map(String::as_str)
    }
    pub fn set(&mut self, profile: &str, name: &str, value: &str) -> Result<()> {
        ensure!(
            !profile.is_empty() && !name.is_empty(),
            "profile and key reference required"
        );
        ensure!(
            !value.trim().is_empty() && value.len() <= 8192,
            "invalid secret length"
        );
        if let Some(mut old) = self
            .0
            .entry(profile.into())
            .or_default()
            .insert(name.into(), value.into())
        {
            old.zeroize();
        }
        Ok(())
    }
    pub fn remove(&mut self, profile: &str, name: &str) -> bool {
        if let Some(mut old) = self.0.get_mut(profile).and_then(|m| m.remove(name)) {
            old.zeroize();
            return true;
        }
        false
    }
    pub fn seal(&self, pass: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            pass.len() >= 12,
            "vault passphrase must be at least 12 bytes"
        );
        let mut header = [0u8; HEADER];
        header[..8].copy_from_slice(MAGIC);
        SystemRandom::new()
            .fill(&mut header[8..])
            .map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
        let key = key(pass, &header[8..24])?;
        let nonce = aead::Nonce::try_assume_unique_for_key(&header[24..])
            .map_err(|_| anyhow::anyhow!("invalid nonce"))?;
        let mut payload = Zeroizing::new(serde_json::to_vec(&self.0)?);
        ensure!(
            payload.len() as u64 + HEADER as u64 + 16 <= MAX_FILE,
            "vault is full"
        );
        key.seal_in_place_append_tag(nonce, aead::Aad::from(header), &mut *payload)
            .map_err(|_| anyhow::anyhow!("cannot seal vault"))?;
        let mut out = header.to_vec();
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn open(bytes: &[u8], pass: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() >= HEADER + 16 && bytes.len() as u64 <= MAX_FILE && &bytes[..8] == MAGIC,
            "invalid vault format"
        );
        let (header, payload) = bytes.split_at(HEADER);
        let key = key(pass, &header[8..24])?;
        let nonce = aead::Nonce::try_assume_unique_for_key(&header[24..])
            .map_err(|_| anyhow::anyhow!("invalid nonce"))?;
        let mut buffer = Zeroizing::new(payload.to_vec());
        let plaintext = key
            .open_in_place(nonce, aead::Aad::from(header), &mut buffer)
            .map_err(|_| anyhow::anyhow!("vault unlock failed"))?;
        Ok(Self(
            serde_json::from_slice(plaintext)
                .map_err(|_| anyhow::anyhow!("invalid vault contents"))?,
        ))
    }

    pub fn read(path: &Path, pass: &[u8]) -> Result<Self> {
        let file = open_private(path, rustix::fs::OFlags::RDONLY).context("cannot open vault")?;
        Self::read_file(file, pass)
    }

    fn read_file(file: File, pass: &[u8]) -> Result<Self> {
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        Self::open(&bytes, pass)
    }

    pub fn update(
        path: &Path,
        pass: &[u8],
        change: impl FnOnce(&mut Vault) -> Result<()>,
    ) -> Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let lock_name = path.with_extension("vault.lock");
        ensure!(lock_name != path, "invalid vault path");
        // Atomic replacement is only safe in a directory other users cannot
        // modify. The directory may be readable (e.g. an operator's home).
        let parent_meta = fs::metadata(parent).context("cannot inspect vault directory")?;
        ensure!(
            parent_meta.is_dir()
                && parent_meta.uid() == rustix::process::geteuid().as_raw()
                && parent_meta.mode() & 0o022 == 0,
            "vault directory must be owned by the current user and not writable by group/other"
        );
        use rustix::fs::OFlags;
        let lock = open_private(&lock_name, OFlags::RDWR | OFlags::CREATE)
            .context("cannot open vault lock")?;
        lock.lock().context("cannot lock vault")?;

        let (mut vault, original) = match open_private(path, OFlags::RDONLY) {
            Ok(file) => {
                let meta = file.metadata()?;
                let original = (meta.dev(), meta.ino());
                (Self::read_file(file, pass)?, Some(original))
            }
            Err(err)
                if err.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                (Self::default(), None)
            }
            Err(err) => return Err(err.context("cannot open vault")),
        };

        change(&mut vault)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        temp.write_all(&vault.seal(pass)?)?;
        temp.as_file().sync_all()?;
        if let Some(original) = original {
            let current = open_private(path, OFlags::RDONLY)?.metadata()?;
            ensure!(
                (current.dev(), current.ino()) == original,
                "vault changed while updating; retry with the current file"
            );
            temp.persist(path).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(path).map_err(|e| e.error)?;
        }
        File::open(parent)?.sync_all()?;
        Ok(())
    }
}

fn open_private(path: &Path, access: rustix::fs::OFlags) -> Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    // Do not wait on a FIFO or follow a link before checking the opened
    // descriptor. The same policy applies to the secret and the writer lock.
    let file = File::from(open(
        path,
        access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let info = file.metadata()?;
    ensure!(
        info.is_file()
            && info.uid() == rustix::process::geteuid().as_raw()
            && info.nlink() == 1
            && info.mode() & 0o077 == 0,
        "vault file must be an owner-only, single-link regular file"
    );
    Ok(file)
}

fn key(pass: &[u8], salt: &[u8]) -> Result<aead::LessSafeKey> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(ITERATIONS).unwrap(),
        salt,
        pass,
        &mut *bytes,
    );
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &*bytes)
            .map_err(|_| anyhow::anyhow!("invalid derived key"))?,
    ))
}

pub fn prompt_hidden(prompt: &str) -> Result<Zeroizing<String>> {
    // Disable echo before publishing the prompt, including for callers that
    // type or paste as soon as the prompt becomes visible.
    use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr};
    struct Restore(File, Termios);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = tcsetattr(&self.0, OptionalActions::Now, &self.1);
        }
    }
    let tty = File::open("/dev/tty").context("hidden input needs a controlling terminal")?;
    let saved = tcgetattr(&tty)?;
    let mut quiet = saved.clone();
    quiet
        .local_modes
        .remove(LocalModes::ECHO | LocalModes::ECHONL);
    tcsetattr(&tty, OptionalActions::Now, &quiet)?;
    let _restore = Restore(tty, saved);
    Ok(Zeroizing::new(rpassword::prompt_password(prompt)?))
}

/// Read a bounded host-owned unlock file without following links or devices.
pub fn passphrase_file(path: &Path) -> Result<Zeroizing<String>> {
    let f = open_private(path, rustix::fs::OFlags::RDONLY)
        .context("cannot open private vault passphrase file")?;
    let mut pass = Zeroizing::new(String::new());
    f.take(4097).read_to_string(&mut pass)?;
    ensure!(pass.len() <= 4096, "vault passphrase is too long");
    while pass.ends_with(['\r', '\n']) {
        pass.pop();
    }
    Ok(pass)
}

pub fn passphrase(interactive: bool) -> Result<Zeroizing<String>> {
    if let Some(path) = std::env::var_os("LAUREN_VAULT_PASSWORD_FILE") {
        return passphrase_file(Path::new(&path));
    }
    ensure!(
        interactive,
        "set LAUREN_VAULT_PASSWORD_FILE to unlock on daemon startup"
    );
    prompt_hidden("Vault passphrase: ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_rejects_unsafe_files_without_altering_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        // tempfile follows the process umask; keep the fixture root trusted.
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let path = dir.path().join("secrets.vault");
        let pass = b"synthetic test passphrase";
        Vault::update(&path, pass, |v| v.set("personal", "FIXTURE", "sample"))?;
        let initial = fs::read(&path)?;
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        assert!(Vault::read(&path, pass).is_err());
        assert!(Vault::update(&path, pass, |_| Ok(())).is_err());
        assert_eq!(fs::read(&path)?, initial);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&path, &alias)?;
        assert!(Vault::read(&alias, pass).is_err());
        fs::remove_file(&alias)?;
        fs::hard_link(&path, &alias)?;
        assert!(Vault::read(&path, pass).is_err());
        fs::remove_file(&alias)?;

        let lock = path.with_extension("vault.lock");
        fs::remove_file(&lock)?;
        fs::create_dir(&lock)?;
        assert!(Vault::update(&path, pass, |_| Ok(())).is_err());
        fs::remove_dir(&lock)?;
        Vault::update(&path, pass, |v| v.set("personal", "SECOND", "updated"))?;
        let vault = Vault::read(&path, pass)?;
        assert_eq!(vault.get("personal", "FIXTURE"), Some("sample"));
        assert_eq!(vault.get("personal", "SECOND"), Some("updated"));
        Ok(())
    }
}
