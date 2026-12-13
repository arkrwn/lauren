//! Encryption for notes kept in the workspace's `Private` folder.
//!
//! A sealed note is a `.md.enc` file. On disk it holds only ciphertext, so
//! terminals, agents and other editors that read the workspace never see the
//! text. The portal decrypts it in memory with a per profile key derived from
//! `vault.key`, which lives in Lauren's private data directory next to the
//! legacy `notes.key`, never inside the workspace.
use super::workspace_notes::{create_key, derive, inspect_file, owned_private, random, read_key};
use anyhow::{Context, Result, ensure};
use ring::aead;
use std::{fs, path::Path};
use zeroize::Zeroizing;

/// The workspace folder whose notes are stored encrypted.
pub(super) const PRIVATE: &str = "Private";
/// File suffix of an encrypted note.
pub(super) const SUFFIX: &str = ".md.enc";
const KEY: &str = "vault.key";
const MAGIC: &[u8; 8] = b"LRNVLT01";
const KEY_ID: usize = 8;
const NONCE: usize = 12;
const TAG: usize = 16;
/// Bytes a sealed file adds on top of the note text.
pub(super) const OVERHEAD: usize = MAGIC.len() + KEY_ID + NONCE + TAG;

/// A private note cannot be read or written with the key this server holds.
#[derive(Debug)]
pub(super) struct Locked(pub &'static str);

impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Locked {}

pub(super) const MISSING: Locked =
    Locked("Private notes key is missing. Restore vault.key from your backup.");
const OTHER_KEY: Locked =
    Locked("This private note was encrypted with another key and cannot be opened.");
const DAMAGED: Locked = Locked("This private note is damaged and cannot be opened.");

/// True for an encrypted note name such as `Plan.md.enc`.
pub(super) fn is_sealed(name: &str) -> bool {
    name.len() > SUFFIX.len() && name.to_ascii_lowercase().ends_with(SUFFIX)
}

/// True when a split workspace path is the Private folder or inside it.
pub(super) fn in_private(parts: &[&str]) -> bool {
    parts.first() == Some(&PRIVATE)
}

/// True when a split workspace path starts with another spelling of the
/// Private folder, such as `private`. That folder is not encrypted, so new
/// entries there are refused rather than mistaken for private notes.
pub(super) fn looks_private(parts: &[&str]) -> bool {
    parts
        .first()
        .is_some_and(|first| first.eq_ignore_ascii_case(PRIVATE) && *first != PRIVATE)
}

pub(super) struct Seal {
    key: aead::LessSafeKey,
    id: [u8; KEY_ID],
}

impl Seal {
    /// Loads the profile's key from `dir`, a trusted private directory (0700).
    /// Returns `None` when no key exists yet and `create` is false.
    pub fn load(dir: &Path, profile: &str, create: bool) -> Result<Option<Self>> {
        ensure!(
            !profile.is_empty() && profile.len() <= 128,
            "Private notes scope unavailable."
        );
        ensure!(
            owned_private(&fs::symlink_metadata(dir)?, true),
            "Private notes storage permissions are unsafe."
        );
        let path = dir.join(KEY);
        if !inspect_file(&path).context("Private notes key file is unsafe.")? {
            if !create {
                return Ok(None);
            }
            create_key(dir, &path).context("Could not create the private notes key.")?;
        }
        let root = read_key(&path).context("Private notes key is invalid.")?;
        Ok(Some(Self::from_root(&root, profile)?))
    }

    fn from_root(root: &[u8; 32], profile: &str) -> Result<Self> {
        let fields = [profile.as_bytes()];
        let bytes = Zeroizing::new(derive(root, b"lauren/vault/v1/seal", &fields));
        let id = derive(root, b"lauren/vault/v1/key-id", &fields);
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &*bytes)
            .map_err(|_| anyhow::anyhow!("Private notes encryption unavailable."))?;
        Ok(Self {
            key: aead::LessSafeKey::new(key),
            id: id[..KEY_ID].try_into().expect("key id fits"),
        })
    }

    fn aad(&self) -> aead::Aad<[u8; MAGIC.len() + KEY_ID]> {
        let mut aad = [0u8; MAGIC.len() + KEY_ID];
        aad[..MAGIC.len()].copy_from_slice(MAGIC);
        aad[MAGIC.len()..].copy_from_slice(&self.id);
        aead::Aad::from(aad)
    }

    /// Encrypts note text into the on-disk format.
    pub fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE];
        random(&mut nonce)?;
        let mut payload = Zeroizing::new(plain.to_vec());
        self.key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                self.aad(),
                &mut *payload,
            )
            .map_err(|_| anyhow::anyhow!("Could not encrypt the note."))?;
        let mut out = Vec::with_capacity(OVERHEAD + plain.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.id);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&payload);
        Ok(out)
    }

    /// Decrypts a sealed file. A different key and tampered bytes report
    /// [`Locked`] with a message the portal can show.
    pub fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if sealed.len() < OVERHEAD || &sealed[..MAGIC.len()] != MAGIC {
            return Err(DAMAGED.into());
        }
        let (id, rest) = sealed[MAGIC.len()..].split_at(KEY_ID);
        if id != self.id {
            return Err(OTHER_KEY.into());
        }
        let (nonce, payload) = rest.split_at(NONCE);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| DAMAGED)?;
        let mut buffer = Zeroizing::new(payload.to_vec());
        let plain = self
            .key
            .open_in_place(nonce, self.aad(), &mut buffer)
            .map_err(|_| DAMAGED)?
            .len();
        buffer.truncate(plain);
        Ok(buffer)
    }
}

#[cfg(test)]
pub(super) fn test_seal(profile: &str, byte: u8) -> Seal {
    Seal::from_root(&[byte; 32], profile).expect("test key")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn round_trips_and_hides_text() -> Result<()> {
        let seal = test_seal("work", 7);
        let sealed = seal.seal(b"# Plan\nsecret launch")?;
        assert_eq!(sealed.len(), OVERHEAD + 20);
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(&*seal.open(&sealed)?, b"# Plan\nsecret launch");
        assert_ne!(seal.seal(b"same")?, seal.seal(b"same")?);
        Ok(())
    }

    #[test]
    fn rejects_other_profile_key_and_tampering() -> Result<()> {
        let seal = test_seal("work", 7);
        let sealed = seal.seal(b"hello")?;
        let other = test_seal("home", 7).open(&sealed).unwrap_err();
        assert!(other.is::<Locked>() && other.to_string().contains("another key"));
        assert!(test_seal("work", 8).open(&sealed).is_err());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(
            seal.open(&bent)
                .unwrap_err()
                .to_string()
                .contains("damaged")
        );
        assert!(seal.open(b"LRNVLT01").is_err());
        assert!(
            seal.open(b"# plain markdown, not sealed at all...........")
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn names_and_folders() {
        assert!(is_sealed("Plan.md.enc") && is_sealed("Plan.MD.ENC"));
        assert!(!is_sealed(".md.enc") && !is_sealed("Plan.md") && !is_sealed("x.enc"));
        assert!(in_private(&["Private", "a.md.enc"]) && in_private(&["Private"]));
        assert!(!in_private(&["private"]) && !in_private(&[]) && !in_private(&["Work"]));
    }

    #[test]
    fn key_file_is_created_lazily_and_reused() -> Result<()> {
        if rustix::process::geteuid().is_root() {
            return Ok(());
        }
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("keys");
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        assert!(Seal::load(&dir, "work", false)?.is_none());
        let first = Seal::load(&dir, "work", true)?.unwrap();
        let mode = fs::metadata(dir.join(KEY))?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let sealed = first.seal(b"kept")?;
        let again = Seal::load(&dir, "work", false)?.unwrap();
        assert_eq!(&*again.open(&sealed)?, b"kept");
        fs::set_permissions(dir.join(KEY), fs::Permissions::from_mode(0o644))?;
        assert!(Seal::load(&dir, "work", false).is_err());
        Ok(())
    }
}
