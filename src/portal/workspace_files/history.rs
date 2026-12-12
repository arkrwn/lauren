//! Earlier versions of edited files, kept in the hidden `.history` folder at
//! the workspace root. A version of an encrypted note stays encrypted, and a
//! plain version is encrypted when its note moves into `Private`.
use super::{
    AtFlags, DIR_FLAGS, Dir, Kind, MAX_SCAN, MAX_TEXT, Mode, OwnedFd, Result, WorkspaceFiles,
    is_sealed, open_child, parts, random_hex, revision, sealing, statat,
};
use anyhow::{Context, ensure};
use rustix::fs::fstat;
use serde::Serialize;
use zeroize::Zeroizing;

const HISTORY: &str = ".history";
/// Encrypted versions carry this suffix so they open whatever the note's
/// current name is.
const SEALED: &str = ".enc";
/// Versions kept for one file.
pub(in crate::portal) const KEEP: usize = 50;
/// Bytes of versions kept for one file.
const KEEP_BYTES: u64 = 8 * 1024 * 1024;
/// A save keeps the text it replaces only if the newest version is older.
const QUIET_MILLIS: u64 = 5 * 60 * 1000;

#[derive(Debug, Serialize)]
pub(in crate::portal) struct Version {
    pub id: String,
    pub saved_at: u64,
    pub size: u64,
}

#[derive(Debug, Serialize)]
pub(in crate::portal) struct OldText {
    pub path: String,
    pub id: String,
    pub saved_at: u64,
    pub text: String,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Folder name for a file's versions: part of the hash of its path.
fn key(relative: &str) -> String {
    revision(relative.as_bytes())[..32].to_owned()
}

fn version_id(id: &str) -> Option<u64> {
    let bare = id.strip_suffix(SEALED).unwrap_or(id);
    let (millis, tag) = bare.split_once('-')?;
    (!millis.is_empty()
        && millis.len() <= 20
        && millis.bytes().all(|b| b.is_ascii_digit())
        && tag.len() == 6
        && tag.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| millis.parse().ok())
    .flatten()
}

impl WorkspaceFiles {
    fn history_root(&self, create: bool) -> Result<Option<OwnedFd>> {
        self.hidden_dir(&self.root, HISTORY, create)
    }

    fn hidden_dir(&self, parent: &OwnedFd, name: &str, create: bool) -> Result<Option<OwnedFd>> {
        let fd = match open_child(parent, name, DIR_FLAGS) {
            Ok(fd) => fd,
            Err(rustix::io::Errno::NOENT) if create => {
                match rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                open_child(parent, name, DIR_FLAGS)?
            }
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            self.entry_kind(&fstat(&fd)?) == Some(Kind::Directory),
            "Version history unavailable."
        );
        Ok(Some(fd))
    }

    fn versions_dir(&self, relative: &str, create: bool) -> Result<Option<OwnedFd>> {
        let Some(root) = self.history_root(create)? else {
            return Ok(None);
        };
        self.hidden_dir(&root, &key(relative), create)
    }

    /// Versions in `dir`, newest first.
    fn scan(&self, dir: &OwnedFd) -> Result<Vec<Version>> {
        let mut out = Vec::new();
        for (index, entry) in Dir::read_from(dir)?.enumerate() {
            if index >= MAX_SCAN {
                break;
            }
            let entry = entry?;
            let Ok(id) = entry.file_name().to_str() else {
                continue;
            };
            let Some(saved_at) = version_id(id) else {
                continue;
            };
            let Ok(stat) = statat(dir, id, AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            if self.entry_kind(&stat) != Some(Kind::File) {
                continue;
            }
            out.push(Version {
                id: id.to_owned(),
                saved_at,
                size: stat.st_size.max(0) as u64,
            });
        }
        out.sort_unstable_by(|a, b| b.saved_at.cmp(&a.saved_at).then(b.id.cmp(&a.id)));
        Ok(out)
    }

    /// Keeps `bytes`, the file's content before a save, as a version. Unless
    /// `force` is set, nothing is kept when the newest version is recent, so
    /// autosave does not fill the history.
    pub(super) fn keep_version(
        &self,
        relative: &str,
        bytes: &[u8],
        sealed: bool,
        force: bool,
    ) -> Result<()> {
        let dir = self
            .versions_dir(relative, true)?
            .context("Version history unavailable.")?;
        let now = now_millis();
        let versions = self.scan(&dir)?;
        if !force
            && versions
                .first()
                .is_some_and(|v| now.saturating_sub(v.saved_at) < QUIET_MILLIS)
        {
            return Ok(());
        }
        let id = format!(
            "{now}-{}{}",
            random_hex(3)?,
            if sealed { SEALED } else { "" }
        );
        self.create_at(&dir, &id, bytes, false)?;
        // Drop the oldest beyond the count and size limits.
        let mut total = bytes.len() as u64;
        for (index, version) in versions.iter().enumerate() {
            total += version.size;
            if index + 1 >= KEEP || total > KEEP_BYTES {
                let _ = rustix::fs::unlinkat(&dir, version.id.as_str(), AtFlags::empty());
            }
        }
        Ok(())
    }

    /// Saved versions of a file, newest first.
    pub fn history(&self, relative: &str) -> Result<Vec<Version>> {
        let path = parts(relative)?;
        ensure!(!path.is_empty(), "Choose a file.");
        Ok(match self.versions_dir(relative, false)? {
            Some(dir) => self.scan(&dir)?,
            None => Vec::new(),
        })
    }

    /// The text of one saved version, decrypted when it was encrypted.
    pub fn version(&self, relative: &str, id: &str) -> Result<OldText> {
        parts(relative)?;
        let saved_at = version_id(id).context("Choose a saved version.")?;
        let dir = self
            .versions_dir(relative, false)?
            .context("This file has no saved versions.")?;
        let sealed = id.ends_with(SEALED);
        let limit = if sealed {
            MAX_TEXT + sealing::OVERHEAD
        } else {
            MAX_TEXT
        };
        let bytes = self.read_limited(&dir, id, limit)?;
        let text = if sealed {
            let plain = self.seal()?.open(&bytes)?;
            String::from_utf8(plain.to_vec()).context("Saved version is not UTF-8.")?
        } else {
            String::from_utf8(bytes).context("Saved version is not UTF-8.")?
        };
        Ok(OldText {
            path: relative.to_owned(),
            id: id.to_owned(),
            saved_at,
            text,
        })
    }

    /// Removes every saved version of a file.
    pub(super) fn forget_versions(&self, relative: &str) {
        let Ok(Some(dir)) = self.versions_dir(relative, false) else {
            return;
        };
        if let Ok(versions) = self.scan(&dir) {
            for version in versions {
                let _ = rustix::fs::unlinkat(&dir, version.id.as_str(), AtFlags::empty());
            }
        }
        if let Ok(Some(root)) = self.history_root(false) {
            let _ = rustix::fs::unlinkat(&root, key(relative).as_str(), AtFlags::REMOVEDIR);
        }
    }

    /// Moves a file's versions to its new path. Plain versions are encrypted
    /// when the file now is an encrypted note; a plain version that cannot be
    /// encrypted is removed rather than left readable.
    pub(super) fn move_versions(&self, from: &str, to: &str) -> Result<()> {
        let Some(source) = self.versions_dir(from, false)? else {
            return Ok(());
        };
        let encrypt = is_sealed(to.rsplit('/').next().unwrap_or(to));
        let versions = self.scan(&source)?;
        if versions.is_empty() {
            return Ok(());
        }
        let target = self
            .versions_dir(to, true)?
            .context("Version history unavailable.")?;
        for version in versions {
            let id = version.id.as_str();
            if encrypt && !id.ends_with(SEALED) {
                let moved = (|| -> Result<()> {
                    let bytes = Zeroizing::new(self.read_limited(&source, id, MAX_TEXT)?);
                    let sealed = self.seal()?.seal(&bytes)?;
                    self.create_at(&target, &format!("{id}{SEALED}"), &sealed, false)
                })();
                // Removed either way: a plain copy must not stay readable.
                let _ = moved;
                rustix::fs::unlinkat(&source, id, AtFlags::empty())?;
            } else {
                let _ = super::rename_no_replace(&source, id, &target, id);
            }
        }
        if let Some(root) = self.history_root(false)? {
            let _ = rustix::fs::unlinkat(&root, key(from).as_str(), AtFlags::REMOVEDIR);
        }
        Ok(())
    }
}
