//! Read-only File Explorer. Routes must authorize the actor before calling this
//! module and obtain the workspace root from trusted host configuration.
use super::workspace_seal::{self as sealing, Locked, Seal, is_sealed};
use anyhow::{Context, Result, ensure};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};
use serde::Serialize;
use std::{
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
use zeroize::Zeroizing;

mod export;
mod find;
mod history;

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const MAX_SCAN: usize = 2048;
const MAX_ITEMS: usize = 256;
/// Largest text file that can be previewed or edited.
pub(super) const MAX_TEXT: usize = 1024 * 1024;
/// Largest file that can be uploaded or downloaded.
pub(super) const MAX_FILE: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_PATH: usize = 2048;
const TRASH: &str = ".trash";
const ORIGIN: &str = ".origin";

/// The entry changed since the caller read it, or the target already exists.
#[derive(Debug)]
pub(super) struct Conflict;

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Workspace entry changed.")
    }
}

impl std::error::Error for Conflict {}

pub(super) struct WorkspaceFiles {
    root: OwnedFd,
    id: Stat,
    uid: u32,
    seal: Option<Seal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Directory,
    File,
}

#[derive(Debug, Serialize)]
pub(super) struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: Option<u64>,
    pub previewable: bool,
    /// An encrypted note; open it through the Notes view.
    pub sealed: bool,
    /// Small enough to upload or download as a whole.
    pub downloadable: bool,
}

/// A whole file for the browser to save or show, never an encrypted note.
#[derive(Debug, Serialize)]
pub(super) struct Download {
    pub path: String,
    pub mime: &'static str,
    /// The bytes start like the image type the name claims.
    pub image: bool,
    pub revision: String,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Serialize)]
pub(super) struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Document {
    pub path: String,
    pub text: String,
    pub revision: String,
    pub sealed: bool,
}

/// Markdown notes read by [`WorkspaceFiles::walk_markdown`].
#[derive(Debug, Default)]
pub(super) struct Walk {
    pub documents: Vec<(String, String)>,
    pub truncated: bool,
    /// Encrypted notes this server's key cannot open.
    pub locked: usize,
}

#[derive(Debug, Serialize)]
pub(super) struct TrashEntry {
    pub id: String,
    pub original: String,
    pub kind: Kind,
    pub trashed_at: u64,
}

/// Lowercase hex SHA-256 of the bytes, used as an edit revision.
pub(super) fn revision(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub(super) fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn random_hex(bytes: usize) -> Result<String> {
    use ring::rand::SecureRandom;
    let mut raw = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| anyhow::anyhow!("Random source unavailable."))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

fn plain_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

// This is a secondary guard, not a substitute for provisioning a dedicated
// non-secret workspace. Do not mount an app home or user home as this root.
fn public_name(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 255
        || part.starts_with('.')
        || part.ends_with(['.', ' '])
        || part.starts_with(' ')
        || part.contains(['/', '\\', ':'])
        || part.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let lower = part.to_ascii_lowercase();
    // Notes are written by the people using the workspace, so a Markdown
    // title such as "Token leak.md" stays visible, encrypted or not. Other
    // names keep the filter.
    if !is_markdown(part)
        && !is_sealed(part)
        && lower.split(['.', '-', '_', ' ']).any(|word| {
            matches!(
                word,
                "auth"
                    | "config"
                    | "configs"
                    | "credential"
                    | "credentials"
                    | "password"
                    | "passwords"
                    | "secret"
                    | "secrets"
                    | "token"
                    | "tokens"
                    | "vault"
            )
        })
    {
        return false;
    }
    ![
        ".pem", ".key", ".crt", ".p12", ".pfx", ".jks", ".kdbx", ".vault", ".sqlite", ".sqlite3",
        ".db",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Workspace root must be absolute.");
    let mut normalized = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(value) => normalized.push(value),
            _ => anyhow::bail!("Invalid workspace path."),
        }
    }
    Ok(normalized)
}

#[cfg(target_os = "linux")]
fn open_child(parent: &impl AsFd, leaf: &str, flags: OFlags) -> rustix::io::Result<OwnedFd> {
    use rustix::fs::{ResolveFlags, openat2};
    openat2(
        parent,
        leaf,
        flags,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )
}

#[cfg(not(target_os = "linux"))]
fn open_child(_parent: &impl AsFd, _leaf: &str, _flags: OFlags) -> rustix::io::Result<OwnedFd> {
    Err(rustix::io::Errno::NOSYS)
}

#[cfg(target_os = "linux")]
fn list_entry_stat(parent: &impl AsFd, name: &str) -> rustix::io::Result<Stat> {
    let child = open_child(
        parent,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
    )?;
    fstat(&child)
}

#[cfg(not(target_os = "linux"))]
fn list_entry_stat(_parent: &impl AsFd, _name: &str) -> rustix::io::Result<Stat> {
    Err(rustix::io::Errno::NOSYS)
}

/// Refuses a new entry under another spelling of the Private folder, which
/// would hold notes in plain text while looking like the encrypted folder.
fn new_entry(path: &[&str]) -> Result<()> {
    ensure!(
        !sealing::looks_private(path),
        "Only the Private folder, with a capital P, is encrypted. Choose another name."
    );
    Ok(())
}

fn parts(value: &str) -> Result<Vec<&str>> {
    ensure!(value.len() <= MAX_PATH, "Workspace path is too long.");
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let parts = value.split('/').collect::<Vec<_>>();
    ensure!(
        parts.len() <= MAX_DEPTH && parts.iter().all(|p| public_name(p)),
        "Invalid workspace path."
    );
    Ok(parts)
}

type Magic = fn(&[u8]) -> bool;

/// The type a browser should use for a file, from its name, and for images
/// the leading bytes that type must have before it is shown as a picture.
fn media_type(name: &str) -> (&'static str, Option<Magic>) {
    let ext = Path::new(name)
        .extension()
        .and_then(|v| v.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => ("image/png", Some(|b| b.starts_with(b"\x89PNG\r\n\x1a\n"))),
        Some("jpg" | "jpeg") => ("image/jpeg", Some(|b| b.starts_with(&[0xff, 0xd8, 0xff]))),
        Some("gif") => (
            "image/gif",
            Some(|b| b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")),
        ),
        Some("webp") => (
            "image/webp",
            Some(|b| b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP"),
        ),
        Some("pdf") => ("application/pdf", None),
        _ if text_type(name) => ("text/plain", None),
        _ => ("application/octet-stream", None),
    }
}

fn text_type(name: &str) -> bool {
    matches!(
        Path::new(name)
            .extension()
            .and_then(|v| v.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some(
            "txt"
                | "md"
                | "markdown"
                | "rst"
                | "rs"
                | "py"
                | "js"
                | "mjs"
                | "ts"
                | "tsx"
                | "json"
                | "csv"
                | "tsv"
                | "toml"
                | "yaml"
                | "yml"
                | "xml"
                | "html"
                | "css"
                | "log"
                | "diff"
                | "patch"
                | "sql"
                | "c"
                | "h"
                | "cpp"
                | "go"
                | "java"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "ini"
                | "cfg"
                | "conf"
                | "tf"
                | "hcl"
                | "svg"
                | "jsx"
                | "vue"
                | "svelte"
                | "scss"
                | "less"
                | "rb"
                | "php"
                | "lua"
                | "kt"
                | "swift"
                | "proto"
                | "gradle"
                | "r"
                | "tex"
                | "adoc"
                | "org"
                | "graphql"
                | "dockerfile"
        )
    )
}

impl WorkspaceFiles {
    pub fn open(root: &Path, protected_roots: &[&Path]) -> Result<Self> {
        let root = absolute_path(root)?;
        ensure!(
            root != Path::new("/"),
            "Configure a dedicated workspace directory."
        );
        ensure!(
            !protected_roots.is_empty(),
            "Protected data roots must be configured."
        );
        for path in protected_roots {
            let path = absolute_path(path)?;
            let canonical = path
                .canonicalize()
                .context("Protected data directory unavailable.")?;
            ensure!(
                !root.starts_with(&path)
                    && !path.starts_with(&root)
                    && !root.starts_with(&canonical)
                    && !canonical.starts_with(&root),
                "Workspace must be separate from Lauren data."
            );
        }

        let uid = rustix::process::geteuid().as_raw();
        ensure!(uid != 0, "Configure a non-root Lauren service account.");
        let mut fd = open("/", DIR_FLAGS, Mode::empty()).context("Workspace unavailable.")?;
        for part in root.iter().skip(1) {
            fd = openat(&fd, part, DIR_FLAGS, Mode::empty()).context("Workspace unavailable.")?;
        }
        let id = fstat(&fd).context("Workspace unavailable.")?;
        ensure!(
            id.st_uid == uid && id.st_mode & 0o7777 == 0o700,
            "Workspace must be owned by Lauren's service user with mode 0700."
        );
        // Probe the descriptor policy at startup; old Linux kernels and
        // restrictive runtimes must leave the feature disabled.
        open_child(&fd, ".", DIR_FLAGS).context("Workspace descriptor policy unavailable.")?;
        Ok(Self {
            root: fd,
            id,
            uid,
            seal: None,
        })
    }

    /// Enables reading and writing encrypted notes with this key.
    pub fn with_seal(mut self, seal: Option<Seal>) -> Self {
        self.seal = seal;
        self
    }

    fn seal(&self) -> Result<&Seal> {
        self.seal.as_ref().ok_or_else(|| sealing::MISSING.into())
    }

    fn entry_kind(&self, stat: &Stat) -> Option<Kind> {
        if stat.st_uid != self.uid || stat.st_dev != self.id.st_dev || stat.st_mode & 0o022 != 0 {
            return None;
        }
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => Some(Kind::Directory),
            FileType::RegularFile if stat.st_nlink == 1 => Some(Kind::File),
            _ => None,
        }
    }

    fn directory(&self, path: &[&str]) -> Result<OwnedFd> {
        let mut dir = self.root.as_fd().try_clone_to_owned()?;
        for leaf in path {
            let next =
                open_child(&dir, leaf, DIR_FLAGS).context("Workspace directory unavailable.")?;
            ensure!(
                self.entry_kind(&fstat(&next)?) == Some(Kind::Directory),
                "Workspace directory unavailable."
            );
            dir = next;
        }
        Ok(dir)
    }

    pub fn list(&self, relative_dir: &str) -> Result<Listing> {
        let path = parts(relative_dir)?;
        let dir = self.directory(&path)?;
        let mut entries = Vec::new();
        let mut truncated = false;
        for (index, entry) in Dir::read_from(&dir)?.enumerate() {
            if index >= MAX_SCAN {
                truncated = true;
                break;
            }
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if !public_name(name)
                || path.len() >= MAX_DEPTH
                || relative_dir.len() + name.len() + 1 > MAX_PATH
            {
                continue;
            }
            let Ok(stat) = list_entry_stat(&dir, name) else {
                continue;
            };
            let Some(kind) = self.entry_kind(&stat) else {
                continue;
            };
            let size = (kind == Kind::File).then_some(stat.st_size.max(0) as u64);
            let sealed = size.is_some() && is_sealed(name);
            entries.push(Entry {
                name: name.to_owned(),
                kind,
                size,
                previewable: size.is_some_and(|n| n <= MAX_TEXT as u64) && text_type(name),
                sealed,
                downloadable: !sealed && size.is_some_and(|n| n <= MAX_FILE as u64),
            });
        }
        entries.sort_unstable_by(|a, b| {
            (a.kind == Kind::File)
                .cmp(&(b.kind == Kind::File))
                .then(a.name.cmp(&b.name))
        });
        truncated |= entries.len() > MAX_ITEMS;
        entries.truncate(MAX_ITEMS);
        Ok(Listing {
            path: relative_dir.to_owned(),
            entries,
            truncated,
        })
    }

    fn read_at(&self, dir: &OwnedFd, leaf: &str) -> Result<Vec<u8>> {
        let limit = if is_sealed(leaf) {
            MAX_TEXT + sealing::OVERHEAD
        } else {
            MAX_TEXT
        };
        self.read_limited(dir, leaf, limit)
    }

    fn read_limited(&self, dir: &OwnedFd, leaf: &str, limit: usize) -> Result<Vec<u8>> {
        let before = statat(dir, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
        ensure!(
            self.entry_kind(&before) == Some(Kind::File) && before.st_size <= limit as i64,
            "Workspace file cannot be opened."
        );
        let fd = open_child(dir, leaf, FILE_FLAGS).context("Workspace file unavailable.")?;
        let after = fstat(&fd).context("Workspace file unavailable.")?;
        ensure!(
            before.st_dev == after.st_dev
                && before.st_ino == after.st_ino
                && self.entry_kind(&after) == Some(Kind::File)
                && after.st_size <= limit as i64,
            "Workspace file cannot be opened."
        );
        let mut bytes = Vec::new();
        File::from(fd)
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= limit,
            "Workspace file is too large to open here."
        );
        Ok(bytes)
    }

    /// Note text from file bytes, decrypting an encrypted note.
    fn note_text(&self, leaf: &str, bytes: Vec<u8>) -> Result<String> {
        let plain = if is_sealed(leaf) {
            self.seal()?.open(&bytes)?.to_vec()
        } else {
            bytes
        };
        let text = String::from_utf8(plain).context("Workspace preview is not UTF-8.")?;
        ensure!(plain_text(&text), "Workspace preview is not plain text.");
        Ok(text)
    }

    /// Writes new bytes to `leaf`, failing if it already exists.
    fn create_at(&self, dir: &OwnedFd, leaf: &str, bytes: &[u8], replace: bool) -> Result<()> {
        let temp = format!(".lauren-{}.tmp", random_hex(8)?);
        let fd = openat(
            dir,
            temp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .context("Workspace file cannot be written.")?;
        let written = (|| -> Result<()> {
            let mut file = File::from(fd);
            file.write_all(bytes)?;
            file.sync_all()?;
            if replace {
                rustix::fs::renameat(dir, temp.as_str(), dir, leaf)?;
            } else {
                rename_no_replace(dir, &temp, dir, leaf)?;
            }
            Ok(())
        })();
        if let Err(error) = written {
            let _ = rustix::fs::unlinkat(dir, temp.as_str(), AtFlags::empty());
            return Err(error);
        }
        let _ = rustix::fs::fsync(dir);
        Ok(())
    }

    pub fn preview(&self, relative_file: &str) -> Result<Document> {
        let path = parts(relative_file)?;
        let (leaf, parents) = path.split_last().context("Choose a workspace file.")?;
        let sealed = is_sealed(leaf);
        ensure!(
            sealed || text_type(leaf),
            "This file type cannot be previewed."
        );
        let dir = self.directory(parents)?;
        let bytes = self.read_at(&dir, leaf)?;
        let revision = revision(&bytes);
        let text = self.note_text(leaf, bytes)?;
        Ok(Document {
            path: relative_file.to_owned(),
            text,
            revision,
            sealed,
        })
    }

    /// Creates a text file when `expected` is `None`, otherwise replaces the
    /// file only if its current bytes still hash to `expected`. An `.md.enc`
    /// path is written encrypted; new notes in `Private` must use it.
    #[cfg(test)]
    pub fn write(
        &self,
        relative_file: &str,
        text: &str,
        expected: Option<&str>,
    ) -> Result<Document> {
        self.save(relative_file, text, expected, false)
    }

    /// [`Self::write`] that also keeps the replaced text as a saved version.
    /// `force` keeps it even right after another version, as a restore does.
    pub fn save(
        &self,
        relative_file: &str,
        text: &str,
        expected: Option<&str>,
        force: bool,
    ) -> Result<Document> {
        let path = parts(relative_file)?;
        let (leaf, parents) = path.split_last().context("Choose a workspace file.")?;
        let sealed = is_sealed(leaf);
        ensure!(
            sealed || text_type(leaf),
            "This file type cannot be edited."
        );
        ensure!(
            text.len() <= MAX_TEXT,
            "Text files can be edited up to 1 MiB."
        );
        ensure!(plain_text(text), "Only plain text can be saved.");
        if expected.is_none() {
            new_entry(&path)?;
            let private = sealing::in_private(&path);
            ensure!(
                !private || sealed || !is_markdown(leaf),
                "Notes in Private are saved encrypted. Use a name ending in .md.enc."
            );
            ensure!(
                private || !sealed,
                "Encrypted notes are kept in the Private folder."
            );
        }
        let bytes = if sealed {
            self.seal()?.seal(text.as_bytes())?
        } else {
            text.as_bytes().to_vec()
        };
        let dir = self.directory(parents)?;
        match statat(&dir, *leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => {
                let Some(expected) = expected else {
                    return Err(Conflict.into());
                };
                let current = self.read_at(&dir, leaf)?;
                if revision(&current) != expected {
                    return Err(Conflict.into());
                }
                // History is a convenience: a failure to keep it never blocks a save.
                if current.as_slice() != bytes.as_slice() || force {
                    let _ = self.keep_version(relative_file, &current, sealed, force);
                }
            }
            Err(rustix::io::Errno::NOENT) if expected.is_none() => {}
            Err(rustix::io::Errno::NOENT) => return Err(Conflict.into()),
            Err(error) => return Err(error.into()),
        }
        self.create_at(&dir, leaf, &bytes, expected.is_some())?;
        Ok(Document {
            path: relative_file.to_owned(),
            text: text.to_owned(),
            revision: revision(&bytes),
            sealed,
        })
    }

    /// Reads a whole file of up to [`MAX_FILE`] for the browser to save.
    pub fn download(&self, relative_file: &str) -> Result<Download> {
        let path = parts(relative_file)?;
        let (leaf, parents) = path.split_last().context("Choose a workspace file.")?;
        ensure!(
            !is_sealed(leaf),
            "Encrypted notes open in Notes and are not downloaded as files."
        );
        let dir = self.directory(parents)?;
        let bytes = self.read_limited(&dir, leaf, MAX_FILE)?;
        let (mime, magic) = media_type(leaf);
        Ok(Download {
            path: relative_file.to_owned(),
            mime,
            image: magic.is_some_and(|m| m(&bytes)),
            revision: revision(&bytes),
            bytes,
        })
    }

    /// Saves an uploaded file without replacing anything. A Markdown note
    /// uploaded into `Private` is encrypted and saved as `.md.enc`. Returns
    /// the path that was written.
    pub fn upload(&self, relative_file: &str, bytes: &[u8]) -> Result<String> {
        let path = parts(relative_file)?;
        new_entry(&path)?;
        let (leaf, parents) = path.split_last().context("Choose a file name.")?;
        ensure!(
            bytes.len() <= MAX_FILE,
            "Files can be uploaded up to 4 MiB."
        );
        ensure!(
            !is_sealed(leaf),
            "Upload the note as .md. Notes in the Private folder are encrypted when saved."
        );
        let note = sealing::in_private(&path) && is_markdown(leaf);
        let (leaf, bytes) = if note {
            ensure!(
                bytes.len() <= MAX_TEXT,
                "Notes can be uploaded into Private up to 1 MiB."
            );
            let text = std::str::from_utf8(bytes).context("This note is not UTF-8 text.")?;
            ensure!(plain_text(text), "This note is not plain text.");
            let cut = if leaf.to_ascii_lowercase().ends_with(".markdown") {
                9
            } else {
                3
            };
            (
                format!("{}{}", &leaf[..leaf.len() - cut], sealing::SUFFIX),
                self.seal()?.seal(bytes)?,
            )
        } else {
            ((*leaf).to_owned(), bytes.to_vec())
        };
        ensure!(public_name(&leaf), "Choose a different file name.");
        let dir = self.directory(parents)?;
        self.create_at(&dir, &leaf, &bytes, false)?;
        let mut written: Vec<&str> = parents.to_vec();
        written.push(&leaf);
        Ok(written.join("/"))
    }

    pub fn mkdir(&self, relative_dir: &str) -> Result<()> {
        let path = parts(relative_dir)?;
        new_entry(&path)?;
        let (leaf, parents) = path.split_last().context("Choose a folder name.")?;
        let dir = self.directory(parents)?;
        match rustix::fs::mkdirat(&dir, *leaf, Mode::from_raw_mode(0o700)) {
            Err(rustix::io::Errno::EXIST) => Err(Conflict.into()),
            other => Ok(other?),
        }
    }

    /// Moves a file or folder without replacing anything at the target and
    /// returns the path it ended at. A note moved into `Private` is encrypted
    /// and gets the `.md.enc` suffix; one moved out is decrypted. Neither
    /// leaves the old form behind, so no plaintext copy stays on disk.
    pub fn rename(&self, from: &str, to: &str) -> Result<String> {
        let source = parts(from)?;
        let target = parts(to)?;
        ensure!(
            !source.is_empty() && !target.is_empty() && from != to,
            "Choose a new name."
        );
        ensure!(
            !to.starts_with(&format!("{from}/")),
            "A folder cannot move into itself."
        );
        ensure!(
            source != [sealing::PRIVATE],
            "The Private folder keeps its name and place."
        );
        new_entry(&target)?;
        let (old_leaf, old_parents) = source.split_last().context("Choose an entry.")?;
        let (new_leaf, new_parents) = target.split_last().context("Choose a new name.")?;
        let old_dir = self.directory(old_parents)?;
        let new_dir = self.directory(new_parents)?;
        let stat = statat(&old_dir, *old_leaf, AtFlags::SYMLINK_NOFOLLOW)
            .context("Workspace entry unavailable.")?;
        let kind = self
            .entry_kind(&stat)
            .context("Workspace entry cannot be moved.")?;
        let crossing = sealing::in_private(&source) != sealing::in_private(&target);
        if kind == Kind::Directory {
            ensure!(
                !crossing || !self.holds_notes(from)?,
                "Move the notes in this folder one at a time, so each is encrypted or decrypted."
            );
            rename_no_replace(&old_dir, old_leaf, &new_dir, new_leaf)?;
            // Saved versions follow the files to their new paths.
            let mut moved = Vec::new();
            let _ = self.walk(to, |path, entry| {
                if entry.kind == Kind::File {
                    moved.push(path.to_owned());
                }
                true
            });
            for path in moved {
                let old = format!("{from}{}", &path[to.len()..]);
                let _ = self.move_versions(&old, &path);
            }
            return Ok(to.to_owned());
        }
        let old_sealed = is_sealed(old_leaf);
        let new_private = sealing::in_private(&target);
        if !old_sealed && (!is_markdown(old_leaf) || (!new_private && !is_sealed(new_leaf))) {
            rename_no_replace(&old_dir, old_leaf, &new_dir, new_leaf)?;
            let _ = self.move_versions(from, to);
            return Ok(to.to_owned());
        }
        // A note: pick the form its new folder asks for.
        let bare = if is_sealed(new_leaf) {
            &new_leaf[..new_leaf.len() - 4]
        } else {
            new_leaf
        };
        ensure!(
            is_markdown(bare),
            "Notes in Private keep a .md name so they stay encrypted."
        );
        let new_sealed = new_private;
        let final_leaf = if new_sealed {
            // Encrypted notes are always `.md.enc`, so `.markdown` becomes `.md`.
            let lower = bare.to_ascii_lowercase();
            let cut = if lower.ends_with(".markdown") { 9 } else { 3 };
            format!("{}{}", &bare[..bare.len() - cut], sealing::SUFFIX)
        } else {
            bare.to_owned()
        };
        ensure!(public_name(&final_leaf), "Invalid workspace path.");
        let final_path = match new_parents {
            [] => final_leaf.clone(),
            dirs => format!("{}/{final_leaf}", dirs.join("/")),
        };
        ensure!(final_path != from, "Choose a new name.");
        if old_sealed == new_sealed {
            rename_no_replace(&old_dir, old_leaf, &new_dir, &final_leaf)?;
            let _ = self.move_versions(from, &final_path);
            return Ok(final_path);
        }
        let bytes = self.read_at(&old_dir, old_leaf)?;
        let text = Zeroizing::new(self.note_text(old_leaf, bytes)?);
        let converted = if new_sealed {
            self.seal()?.seal(text.as_bytes())?
        } else {
            text.as_bytes().to_vec()
        };
        self.create_at(&new_dir, &final_leaf, &converted, false)?;
        // Only remove the source if nobody changed it while it was converted.
        let now = statat(&old_dir, *old_leaf, AtFlags::SYMLINK_NOFOLLOW);
        let unchanged = now.as_ref().is_ok_and(|now| {
            now.st_ino == stat.st_ino
                && now.st_size == stat.st_size
                && now.st_mtime == stat.st_mtime
                && now.st_mtime_nsec == stat.st_mtime_nsec
        });
        if !unchanged {
            let _ = rustix::fs::unlinkat(&new_dir, final_leaf.as_str(), AtFlags::empty());
            return Err(Conflict.into());
        }
        rustix::fs::unlinkat(&old_dir, *old_leaf, AtFlags::empty())?;
        let _ = rustix::fs::fsync(&old_dir);
        // Moving into Private encrypts the saved versions too, so no plain
        // copy of the note stays behind in the history.
        if let Err(error) = self.move_versions(from, &final_path) {
            if new_sealed {
                self.forget_versions(from);
            }
            let _ = error;
        }
        Ok(final_path)
    }

    /// True when a folder holds Markdown or encrypted notes at any depth.
    fn holds_notes(&self, relative_dir: &str) -> Result<bool> {
        let mut found = false;
        self.walk(relative_dir, |_, entry| {
            found |= entry.kind == Kind::File && (is_markdown(&entry.name) || entry.sealed);
            !found
        })?;
        Ok(found)
    }

    /// True when the workspace holds an encrypted note anywhere.
    pub fn has_sealed(&self) -> Result<bool> {
        let mut found = false;
        self.walk("", |_, entry| {
            found |= entry.sealed;
            !found
        })?;
        Ok(found)
    }

    /// Visits entries breadth first. `visit` returns false to stop. Returns
    /// true when the walk was cut short by the scan limits.
    fn walk(&self, start: &str, mut visit: impl FnMut(&str, &Entry) -> bool) -> Result<bool> {
        let mut queue = std::collections::VecDeque::from([start.to_owned()]);
        let mut truncated = false;
        let mut folders = 0usize;
        while let Some(dir) = queue.pop_front() {
            folders += 1;
            if folders > MAX_SCAN {
                return Ok(true);
            }
            let Ok(listing) = self.list(&dir) else {
                continue;
            };
            truncated |= listing.truncated;
            for entry in &listing.entries {
                let path = if dir.is_empty() {
                    entry.name.clone()
                } else {
                    format!("{dir}/{}", entry.name)
                };
                if !visit(&path, entry) {
                    return Ok(truncated);
                }
                if entry.kind == Kind::Directory && !(dir.is_empty() && entry.name == TRASH) {
                    queue.push_back(path);
                }
            }
        }
        Ok(truncated)
    }

    fn trash_dir(&self, create: bool) -> Result<Option<OwnedFd>> {
        let opened = open_child(&self.root, TRASH, DIR_FLAGS);
        let fd = match opened {
            Ok(fd) => fd,
            Err(rustix::io::Errno::NOENT) if create => {
                match rustix::fs::mkdirat(&self.root, TRASH, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                open_child(&self.root, TRASH, DIR_FLAGS)?
            }
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            self.entry_kind(&fstat(&fd)?) == Some(Kind::Directory),
            "Workspace trash unavailable."
        );
        Ok(Some(fd))
    }

    /// Moves an entry into `.trash` and records where it came from.
    pub fn trash(&self, relative: &str) -> Result<String> {
        let path = parts(relative)?;
        let (leaf, parents) = path.split_last().context("Choose an entry.")?;
        let dir = self.directory(parents)?;
        let stat = statat(&dir, *leaf, AtFlags::SYMLINK_NOFOLLOW)
            .context("Workspace entry unavailable.")?;
        ensure!(
            self.entry_kind(&stat).is_some(),
            "Workspace entry cannot be deleted."
        );
        let trash = self
            .trash_dir(true)?
            .context("Workspace trash unavailable.")?;
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        let id = format!("{millis}-{}-{leaf}", random_hex(3)?);
        let origin = format!("{id}{ORIGIN}");
        let fd = openat(
            &trash,
            origin.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?;
        let mut file = File::from(fd);
        file.write_all(relative.as_bytes())?;
        file.sync_all()?;
        if let Err(error) = rename_no_replace(&dir, leaf, &trash, &id) {
            let _ = rustix::fs::unlinkat(&trash, origin.as_str(), AtFlags::empty());
            return Err(error);
        }
        Ok(id)
    }

    pub fn trash_list(&self) -> Result<Vec<TrashEntry>> {
        let Some(trash) = self.trash_dir(false)? else {
            return Ok(Vec::new());
        };
        let mut entries = Vec::new();
        for (index, entry) in Dir::read_from(&trash)?.enumerate() {
            if index >= MAX_SCAN {
                break;
            }
            let entry = entry?;
            let Ok(id) = entry.file_name().to_str() else {
                continue;
            };
            if !trash_id(id) {
                continue;
            }
            let Ok(stat) = list_entry_stat(&trash, id) else {
                continue;
            };
            let Some(kind) = self.entry_kind(&stat) else {
                continue;
            };
            let Ok(original) = self.trash_origin(&trash, id) else {
                continue;
            };
            let trashed_at = id
                .split('-')
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_default();
            entries.push(TrashEntry {
                id: id.to_owned(),
                original,
                kind,
                trashed_at,
            });
        }
        entries.sort_unstable_by(|a, b| b.trashed_at.cmp(&a.trashed_at).then(a.id.cmp(&b.id)));
        entries.truncate(MAX_ITEMS);
        Ok(entries)
    }

    fn trash_origin(&self, trash: &OwnedFd, id: &str) -> Result<String> {
        let name = format!("{id}{ORIGIN}");
        let stat = statat(trash, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        ensure!(
            self.entry_kind(&stat) == Some(Kind::File) && stat.st_size <= MAX_PATH as i64,
            "Trash record unavailable."
        );
        let fd = open_child(trash, &name, FILE_FLAGS)?;
        let mut text = String::new();
        File::from(fd)
            .take(MAX_PATH as u64)
            .read_to_string(&mut text)?;
        parts(&text)?;
        Ok(text)
    }

    /// Puts a trashed entry back at its original path, creating missing
    /// parent folders. Refuses to replace an entry that now exists there.
    pub fn restore(&self, id: &str) -> Result<String> {
        ensure!(trash_id(id), "Choose a trashed entry.");
        let trash = self.trash_dir(false)?.context("Trash is empty.")?;
        let original = self.trash_origin(&trash, id)?;
        let path = parts(&original)?;
        let (leaf, parents) = path.split_last().context("Trash record unavailable.")?;
        let mut dir = self.root.as_fd().try_clone_to_owned()?;
        for part in parents {
            match rustix::fs::mkdirat(&dir, *part, Mode::from_raw_mode(0o700)) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            let next = open_child(&dir, part, DIR_FLAGS)?;
            ensure!(
                self.entry_kind(&fstat(&next)?) == Some(Kind::Directory),
                "Workspace directory unavailable."
            );
            dir = next;
        }
        rename_no_replace(&trash, id, &dir, leaf)?;
        let _ = rustix::fs::unlinkat(&trash, format!("{id}{ORIGIN}").as_str(), AtFlags::empty());
        Ok(original)
    }

    /// Reads every Markdown note the listing rules allow, breadth first,
    /// decrypting encrypted notes in memory. Stops at `max_files` notes or
    /// `max_bytes` of text and reports that.
    pub fn walk_markdown(&self, max_files: usize, max_bytes: usize) -> Result<Walk> {
        let mut out = Walk::default();
        let mut bytes = 0usize;
        let mut notes = Vec::new();
        out.truncated = self.walk("", |path, entry| {
            let note = entry.kind == Kind::File
                && ((is_markdown(&entry.name) && entry.previewable)
                    || (entry.sealed
                        && entry.size.unwrap_or(u64::MAX)
                            <= (MAX_TEXT + sealing::OVERHEAD) as u64));
            if note {
                notes.push((path.to_owned(), entry.size.unwrap_or_default() as usize));
            }
            true
        })?;
        for (path, size) in notes {
            if out.documents.len() >= max_files || bytes + size > max_bytes {
                out.truncated = true;
                continue;
            }
            match self.preview(&path) {
                Ok(doc) => {
                    bytes += doc.text.len();
                    out.documents.push((path, doc.text));
                }
                Err(error) if error.is::<Locked>() => out.locked += 1,
                Err(_) => {}
            }
        }
        out.documents.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}

fn trash_id(id: &str) -> bool {
    let mut pieces = id.splitn(3, '-');
    let (Some(millis), Some(tag), Some(leaf)) = (pieces.next(), pieces.next(), pieces.next())
    else {
        return false;
    };
    !millis.is_empty()
        && millis.len() <= 20
        && millis.bytes().all(|b| b.is_ascii_digit())
        && tag.len() == 6
        && tag.bytes().all(|b| b.is_ascii_hexdigit())
        && public_name(leaf)
        && !id.ends_with(ORIGIN)
}

#[cfg(target_os = "linux")]
fn rename_no_replace(old_dir: &impl AsFd, old: &str, new_dir: &impl AsFd, new: &str) -> Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};
    match renameat_with(old_dir, old, new_dir, new, RenameFlags::NOREPLACE) {
        Err(rustix::io::Errno::EXIST) => Err(Conflict.into()),
        other => Ok(other?),
    }
}

#[cfg(not(target_os = "linux"))]
fn rename_no_replace(
    _old_dir: &impl AsFd,
    _old: &str,
    _new_dir: &impl AsFd,
    _new: &str,
) -> Result<()> {
    Err(rustix::io::Errno::NOSYS.into())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn root(t: &tempfile::TempDir, leaf: &str) -> PathBuf {
        let p = t.path().join(leaf);
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        p.canonicalize().unwrap()
    }

    // Set modes explicitly: a group-writable umask (for example 0002) would
    // otherwise make fixture entries invisible to the listing policy.
    fn public_dir(p: &Path) -> Result<()> {
        fs::create_dir(p)?;
        fs::set_permissions(p, fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    fn public_file(p: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
        fs::write(p, contents)?;
        fs::set_permissions(p, fs::Permissions::from_mode(0o644))?;
        Ok(())
    }

    #[test]
    fn files_are_read_only_sorted_and_previews_are_bounded() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let workspace = root(&tmp, "workspace");
        let secrets = root(&tmp, "data");
        public_dir(&workspace.join("source"))?;
        public_file(&workspace.join("source/lib.rs"), "fn example() {}")?;
        public_file(&workspace.join("binary.md"), [0, 1])?;
        public_file(&workspace.join("large.md"), vec![b'a'; MAX_TEXT + 1])?;
        let files = WorkspaceFiles::open(&workspace, &[&secrets])?;
        let listing = files.list("")?;
        assert_eq!(listing.entries[0].name, "source");
        assert_eq!(listing.entries[0].kind, Kind::Directory);
        assert!(!listing.truncated);
        assert_eq!(files.preview("source/lib.rs")?.text, "fn example() {}");
        assert!(files.preview("large.md").is_err());
        assert!(files.preview("binary.md").is_err());
        for invalid in [
            "/etc/passwd",
            "../data",
            "source/../../data",
            "source//lib.rs",
            "source\\lib.rs",
            ".git",
            "source/./lib.rs",
        ] {
            assert!(files.preview(invalid).is_err());
            assert!(files.list(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn refuses_data_overlap_bad_ownership_mode_symlinks_and_hardlinks() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let workspace = root(&tmp, "workspace");
        let data = root(&tmp, "data");
        let private = data.join("outside.txt");
        fs::write(&private, "do not expose")?;
        symlink(&data, workspace.join("soft-dir"))?;
        symlink(&private, workspace.join("soft.txt"))?;
        fs::hard_link(&private, workspace.join("hard.txt"))?;
        fs::write(workspace.join(".hidden.md"), "hidden")?;
        fs::write(workspace.join("config.toml"), "hidden")?;
        fs::write(workspace.join("access_token.txt"), "hidden")?;
        fs::create_dir(workspace.join("unsafe"))?;
        fs::set_permissions(workspace.join("unsafe"), fs::Permissions::from_mode(0o777))?;
        let child = workspace.join("service");
        fs::create_dir(&child)?;
        assert!(WorkspaceFiles::open(&workspace, &[&child]).is_err());
        fs::remove_dir(&child)?;
        let alias = tmp.path().join("workspace-alias");
        symlink(&workspace, &alias)?;
        assert!(WorkspaceFiles::open(&workspace, &[&alias]).is_err());
        assert!(WorkspaceFiles::open(&workspace, &[workspace.parent().unwrap()]).is_err());
        assert!(WorkspaceFiles::open(&workspace.join("soft-dir"), &[&data]).is_err());
        assert!(WorkspaceFiles::open(&workspace.join("unsafe"), &[&data]).is_err());
        let files = WorkspaceFiles::open(&workspace, &[&data])?;
        assert!(files.list("")?.entries.is_empty());
        assert!(files.preview("soft.txt").is_err());
        assert!(files.preview("hard.txt").is_err());
        assert!(files.list("soft-dir").is_err());
        assert!(files.list("unsafe").is_err());
        Ok(())
    }

    #[test]
    fn reports_truncation_and_does_not_follow_renamed_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let workspace = root(&tmp, "workspace");
        let data = root(&tmp, "data");
        let files = WorkspaceFiles::open(&workspace, &[&data])?;
        for i in 0..MAX_ITEMS + 3 {
            public_file(&workspace.join(format!("{i}.txt")), "")?;
        }
        let listing = files.list("")?;
        assert_eq!(listing.entries.len(), MAX_ITEMS);
        assert!(listing.truncated);
        fs::create_dir(workspace.join("docs"))?;
        fs::rename(workspace.join("docs"), workspace.join("moved"))?;
        symlink(&data, workspace.join("docs"))?;
        assert!(files.list("docs").is_err());
        Ok(())
    }

    fn conflict(result: Result<impl std::fmt::Debug>) -> bool {
        result.is_err_and(|e| e.is::<Conflict>())
    }

    fn opened(tmp: &tempfile::TempDir) -> Result<(PathBuf, WorkspaceFiles)> {
        let workspace = root(tmp, "workspace");
        let data = root(tmp, "data");
        let files = WorkspaceFiles::open(&workspace, &[&data])?;
        Ok((workspace, files))
    }

    #[test]
    fn write_creates_updates_and_reports_revision() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        let created = files.write("Daily.md", "# Today\n", None)?;
        assert_eq!(created.revision, revision(b"# Today\n"));
        assert_eq!(fs::read_to_string(workspace.join("Daily.md"))?, "# Today\n");
        let mode = fs::metadata(workspace.join("Daily.md"))?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let updated = files.write("Daily.md", "# Today\nDone\n", Some(&created.revision))?;
        assert_eq!(files.preview("Daily.md")?.revision, updated.revision);
        assert!(conflict(files.write("Daily.md", "again", None)));
        assert!(files.write("image.png", "x", None).is_err());
        assert!(files.write("bad.md", "a\u{0}b", None).is_err());
        assert!(
            files
                .write("big.md", &"a".repeat(MAX_TEXT + 1), None)
                .is_err()
        );
        assert!(files.write("missing/new.md", "x", None).is_err());
        let leftovers = fs::read_dir(&workspace)?
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }

    #[test]
    fn write_rejects_stale_revision() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = opened(&tmp)?;
        let first = files.write("Plan.md", "one", None)?;
        files.write("Plan.md", "two", Some(&first.revision))?;
        assert!(conflict(files.write(
            "Plan.md",
            "three",
            Some(&first.revision)
        )));
        assert!(conflict(files.write("Gone.md", "x", Some(&first.revision))));
        assert_eq!(files.preview("Plan.md")?.text, "two");
        Ok(())
    }

    #[test]
    fn write_refuses_symlink_and_hardlink_targets() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        let outside = tmp.path().join("outside.md");
        fs::write(&outside, "keep")?;
        symlink(&outside, workspace.join("soft.md"))?;
        fs::hard_link(&outside, workspace.join("hard.md"))?;
        let any = revision(b"keep");
        assert!(files.write("soft.md", "x", Some(&any)).is_err());
        assert!(files.write("hard.md", "x", Some(&any)).is_err());
        assert!(files.write("soft.md", "x", None).is_err());
        assert!(files.trash("soft.md").is_err());
        assert!(files.rename("hard.md", "moved.md").is_err());
        assert_eq!(fs::read_to_string(&outside)?, "keep");
        Ok(())
    }

    #[test]
    fn rename_refuses_existing_target_and_own_descendant() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        files.mkdir("Projects")?;
        assert!(conflict(files.mkdir("Projects")));
        files.mkdir("Projects/Lauren")?;
        files.write("Projects/a.md", "a", None)?;
        files.write("b.md", "b", None)?;
        assert!(conflict(files.rename("b.md", "Projects/a.md")));
        assert!(
            files
                .rename("Projects", "Projects/Lauren/Projects")
                .is_err()
        );
        assert!(files.rename("b.md", ".b.md").is_err());
        files.rename("b.md", "Projects/Lauren/b.md")?;
        assert_eq!(
            fs::read_to_string(workspace.join("Projects/Lauren/b.md"))?,
            "b"
        );
        files.rename("Projects", "Archive")?;
        assert_eq!(files.preview("Archive/a.md")?.text, "a");
        Ok(())
    }

    #[test]
    fn trash_and_restore_round_trip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        assert!(files.trash_list()?.is_empty());
        files.mkdir("Notes")?;
        files.write("Notes/Idea.md", "idea", None)?;
        let id = files.trash("Notes/Idea.md")?;
        assert!(!workspace.join("Notes/Idea.md").exists());
        assert!(files.list("")?.entries.iter().all(|e| e.name != ".trash"));
        assert!(files.list(".trash").is_err());
        let listed = files.trash_list()?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].original, "Notes/Idea.md");
        assert_eq!(listed[0].kind, Kind::File);
        files.write("Notes/Idea.md", "replacement", None)?;
        assert!(conflict(files.restore(&id)));
        files.trash("Notes")?;
        assert_eq!(files.restore(&id)?, "Notes/Idea.md");
        assert_eq!(files.preview("Notes/Idea.md")?.text, "idea");
        assert!(files.restore("../../etc").is_err());
        assert!(files.restore(&format!("{id}.origin")).is_err());
        assert!(files.trash("").is_err());
        Ok(())
    }

    #[test]
    fn markdown_names_bypass_word_filter_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        fs::write(workspace.join("Token leak.md"), "note")?;
        fs::write(workspace.join("token.txt"), "hidden")?;
        fs::write(workspace.join("server.key"), "hidden")?;
        fs::create_dir(workspace.join("secrets"))?;
        let names = files
            .list("")?
            .entries
            .into_iter()
            .map(|e| e.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["Token leak.md"]);
        assert_eq!(files.preview("Token leak.md")?.text, "note");
        Ok(())
    }

    #[test]
    fn write_refuses_hidden_and_sensitive_new_names() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = opened(&tmp)?;
        for name in [
            ".env.md",
            "secrets/a.md",
            "api-token.txt",
            "a.md/../b.md",
            ".trash/x.md",
        ] {
            assert!(files.write(name, "x", None).is_err(), "{name}");
        }
        assert!(files.mkdir(".trash").is_err());
        assert!(files.mkdir("config").is_err());
        Ok(())
    }

    #[test]
    fn refuses_new_entries_under_other_spellings_of_private() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        assert!(files.mkdir("private").is_err());
        assert!(files.mkdir("PRIVATE").is_err());
        public_dir(&workspace.join("private"))?;
        assert!(files.write("private/Salary.md", "x", None).is_err());
        assert!(files.upload("private/Salary.md", b"x").is_err());
        files.write("Plan.md", "x", None)?;
        assert!(files.rename("Plan.md", "private/Plan.md").is_err());
        assert!(files.rename("Plan.md", "private").is_err());
        files.mkdir("privately")?;
        files.rename("Plan.md", "privately/Plan.md")?;
        Ok(())
    }

    #[test]
    fn walk_reads_markdown_in_order_and_reports_limits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = opened(&tmp)?;
        files.mkdir("b")?;
        files.write("b/Two.md", "2", None)?;
        files.write("One.md", "1", None)?;
        files.write("skip.txt", "x", None)?;
        let walk = files.walk_markdown(10, 1024)?;
        assert!(!walk.truncated);
        assert_eq!(
            walk.documents,
            [
                ("One.md".to_owned(), "1".to_owned()),
                ("b/Two.md".to_owned(), "2".to_owned())
            ]
        );
        let walk = files.walk_markdown(1, 1024)?;
        assert_eq!(walk.documents.len(), 1);
        assert!(walk.truncated);
        Ok(())
    }

    fn sealed_files(tmp: &tempfile::TempDir) -> Result<(PathBuf, WorkspaceFiles)> {
        let (workspace, files) = opened(tmp)?;
        let files = files.with_seal(Some(sealing::test_seal("work", 3)));
        files.mkdir("Private")?;
        Ok((workspace, files))
    }

    #[test]
    fn uploads_never_replace_and_downloads_report_images() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        let png = b"\x89PNG\r\n\x1a\nrest of the picture";
        assert_eq!(files.upload("shot.png", png)?, "shot.png");
        assert_eq!(fs::read(workspace.join("shot.png"))?, png);
        assert!(conflict(files.upload("shot.png", b"other")));
        let listing = files.list("")?;
        let entry = listing
            .entries
            .iter()
            .find(|e| e.name == "shot.png")
            .unwrap();
        assert!(entry.downloadable && !entry.previewable);
        let got = files.download("shot.png")?;
        assert_eq!(
            (got.mime, got.image, got.bytes.as_slice()),
            ("image/png", true, &png[..])
        );
        // A name that claims an image but is not one is never shown as one.
        files.upload("fake.png", b"<svg onload=x>")?;
        assert!(!files.download("fake.png")?.image);
        files.upload("big.bin", &vec![0u8; MAX_FILE])?;
        assert!(
            files
                .upload("bigger.bin", &vec![0u8; MAX_FILE + 1])
                .is_err()
        );
        fs::write(workspace.join("huge.bin"), vec![0u8; MAX_FILE + 1])?;
        assert!(files.download("huge.bin").is_err());
        let listed = files.list("")?;
        assert!(
            !listed
                .entries
                .iter()
                .any(|e| e.name == "huge.bin" && e.downloadable)
        );
        // Text edits are allowed up to 1 MiB.
        files.write("long.txt", &"a".repeat(MAX_TEXT), None)?;
        assert_eq!(files.preview("long.txt")?.text.len(), MAX_TEXT);
        // Names keep the usual filter, and hidden names stay out.
        assert!(files.upload(".env", b"x").is_err());
        assert!(files.upload("server.key", b"x").is_err());
        Ok(())
    }

    #[test]
    fn notes_uploaded_into_private_are_encrypted() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        assert_eq!(
            files.upload("Private/Plan.markdown", b"# Plan\nquiet")?,
            "Private/Plan.md.enc"
        );
        let raw = fs::read(workspace.join("Private/Plan.md.enc"))?;
        assert!(!raw.windows(5).any(|w| w == b"quiet"));
        assert_eq!(files.preview("Private/Plan.md.enc")?.text, "# Plan\nquiet");
        assert!(files.download("Private/Plan.md.enc").is_err());
        assert!(files.upload("Private/Copy.md.enc", &raw).is_err());
        assert!(files.upload("Private/Bad.md", &[0xff, 0xfe]).is_err());
        // Other files in Private are kept as uploaded.
        assert_eq!(
            files.upload("Private/diagram.png", b"png")?,
            "Private/diagram.png"
        );
        assert_eq!(fs::read(workspace.join("Private/diagram.png"))?, b"png");
        // Outside Private a Markdown upload stays a plain file.
        assert_eq!(files.upload("Open.md", b"hello")?, "Open.md");
        Ok(())
    }

    #[test]
    fn private_notes_are_encrypted_on_disk_and_readable_here() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        let made = files.write("Private/Token plan.md.enc", "# Launch\nsecret date", None)?;
        assert!(made.sealed);
        let raw = fs::read(workspace.join("Private/Token plan.md.enc"))?;
        assert!(!raw.windows(6).any(|w| w == b"secret"));
        assert_eq!(made.revision, revision(&raw));
        let doc = files.preview("Private/Token plan.md.enc")?;
        assert_eq!(doc.text, "# Launch\nsecret date");
        assert!(doc.sealed);
        let saved = files.write("Private/Token plan.md.enc", "v2", Some(&doc.revision))?;
        assert!(conflict(files.write(
            "Private/Token plan.md.enc",
            "v3",
            Some(&doc.revision)
        )));
        assert_eq!(
            files.preview("Private/Token plan.md.enc")?.revision,
            saved.revision
        );
        let listing = files.list("Private")?;
        assert!(listing.entries[0].sealed && !listing.entries[0].previewable);
        // New notes in Private must be encrypted; encrypted ones stay there.
        assert!(files.write("Private/Plain.md", "x", None).is_err());
        assert!(files.write("Loose.md.enc", "x", None).is_err());
        files.write("Private/list.txt", "fine", None)?;
        Ok(())
    }

    #[test]
    fn moving_notes_across_private_encrypts_and_decrypts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        files.write("Idea.md", "plain idea", None)?;
        assert_eq!(
            files.rename("Idea.md", "Private/Idea.md")?,
            "Private/Idea.md.enc"
        );
        assert!(!workspace.join("Idea.md").exists());
        assert!(
            !fs::read(workspace.join("Private/Idea.md.enc"))?
                .windows(5)
                .any(|w| w == b"plain")
        );
        assert_eq!(
            files.rename("Private/Idea.md.enc", "Private/Better.md")?,
            "Private/Better.md.enc"
        );
        assert_eq!(
            files.rename("Private/Better.md.enc", "Out.md.enc")?,
            "Out.md"
        );
        assert_eq!(fs::read_to_string(workspace.join("Out.md"))?, "plain idea");
        assert!(!workspace.join("Private/Better.md.enc").exists());
        files.write("Long.markdown", "long form", None)?;
        assert_eq!(
            files.rename("Long.markdown", "Private/Long.markdown")?,
            "Private/Long.md.enc"
        );
        assert_eq!(files.preview("Private/Long.md.enc")?.text, "long form");
        // A plaintext note dropped into Private is encrypted in place.
        public_file(&workspace.join("Private/Dropped.md"), "dropped")?;
        assert_eq!(
            files.rename("Private/Dropped.md", "Private/Dropped.md.enc")?,
            "Private/Dropped.md.enc"
        );
        assert_eq!(files.preview("Private/Dropped.md.enc")?.text, "dropped");
        // The target is never replaced.
        files.write("Taken.md", "a", None)?;
        files.write("Private/Taken.md.enc", "b", None)?;
        assert!(conflict(files.rename("Taken.md", "Private/Taken.md")));
        assert!(workspace.join("Taken.md").exists());
        assert!(files.rename("Taken.md", "Private/Taken.txt").is_err());
        assert_eq!(files.rename("Taken.md", "Taken.txt")?, "Taken.txt");
        Ok(())
    }

    #[test]
    fn private_folder_and_note_folders_keep_the_boundary() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = sealed_files(&tmp)?;
        assert!(files.rename("Private", "Archive").is_err());
        files.mkdir("Empty")?;
        assert_eq!(files.rename("Empty", "Private/Empty")?, "Private/Empty");
        files.mkdir("Work")?;
        files.mkdir("Work/Deep")?;
        files.write("Work/Deep/Plan.md", "x", None)?;
        let refused = files.rename("Work", "Private/Work").unwrap_err();
        assert!(refused.to_string().contains("one at a time"));
        assert_eq!(files.rename("Work", "Projects")?, "Projects");
        Ok(())
    }

    #[test]
    fn walk_decrypts_private_notes_and_counts_locked_ones() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        files.write("Open.md", "open", None)?;
        files.write("Private/Shut.md.enc", "shut", None)?;
        let walk = files.walk_markdown(10, 1024)?;
        assert_eq!(
            walk.documents,
            [
                ("Open.md".to_owned(), "open".to_owned()),
                ("Private/Shut.md.enc".to_owned(), "shut".to_owned())
            ]
        );
        assert_eq!(walk.locked, 0);
        assert!(files.has_sealed()?);
        let other = WorkspaceFiles::open(&workspace, &[&tmp.path().join("data")])?
            .with_seal(Some(sealing::test_seal("work", 4)));
        let walk = other.walk_markdown(10, 1024)?;
        assert_eq!(walk.documents.len(), 1);
        assert_eq!(walk.locked, 1);
        assert!(
            other
                .preview("Private/Shut.md.enc")
                .unwrap_err()
                .is::<Locked>()
        );
        let keyless = WorkspaceFiles::open(&workspace, &[&tmp.path().join("data")])?;
        assert!(
            keyless
                .write("Private/New.md.enc", "x", None)
                .unwrap_err()
                .is::<Locked>()
        );
        Ok(())
    }

    fn contains(path: &Path, needle: &[u8]) -> Result<bool> {
        let mut found = false;
        for entry in walkdir(path)? {
            found |= fs::read(&entry)?.windows(needle.len()).any(|w| w == needle);
        }
        Ok(found)
    }

    fn walkdir(path: &Path) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        if !path.exists() {
            return Ok(out);
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?.path();
            if entry.is_dir() {
                out.extend(walkdir(&entry)?);
            } else {
                out.push(entry);
            }
        }
        Ok(out)
    }

    #[test]
    fn saves_keep_earlier_versions_that_can_be_read_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = opened(&tmp)?;
        let first = files.write("Plan.md", "first draft", None)?;
        let second = files.save("Plan.md", "second draft", Some(&first.revision), false)?;
        // Autosave right after does not add another version.
        let third = files.save("Plan.md", "third draft", Some(&second.revision), false)?;
        let versions = files.history("Plan.md")?;
        assert_eq!(versions.len(), 1);
        assert_eq!(
            files.version("Plan.md", &versions[0].id)?.text,
            "first draft"
        );
        // A restore keeps the text it replaces even right away.
        let old = files.version("Plan.md", &versions[0].id)?.text;
        files.save("Plan.md", &old, Some(&third.revision), true)?;
        let versions = files.history("Plan.md")?;
        assert_eq!(versions.len(), 2);
        assert_eq!(
            files.version("Plan.md", &versions[0].id)?.text,
            "third draft"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("Plan.md"))?,
            "first draft"
        );
        // History is hidden from listings and refuses made up ids.
        assert!(files.list("")?.entries.iter().all(|e| e.name != ".history"));
        assert!(files.version("Plan.md", "../Plan.md").is_err());
        assert!(files.version("Plan.md", "1-zzzzzz").is_err());
        assert!(files.history("Other.md")?.is_empty());
        // Versions follow a rename, also of the folder around the file.
        files.mkdir("Ideas")?;
        files.rename("Plan.md", "Ideas/Plan.md")?;
        assert_eq!(files.history("Ideas/Plan.md")?.len(), 2);
        assert!(files.history("Plan.md")?.is_empty());
        files.rename("Ideas", "Later")?;
        assert_eq!(files.history("Later/Plan.md")?.len(), 2);
        Ok(())
    }

    #[test]
    fn versions_of_private_notes_stay_encrypted() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        let first = files.write("Secret plan.md", "plain words", None)?;
        files.save("Secret plan.md", "newer words", Some(&first.revision), true)?;
        assert!(contains(&workspace.join(".history"), b"plain words")?);
        // Moving the note into Private encrypts its saved versions too.
        let moved = files.rename("Secret plan.md", "Private/Secret plan.md")?;
        assert_eq!(moved, "Private/Secret plan.md.enc");
        assert!(!contains(&workspace.join(".history"), b"plain words")?);
        let versions = files.history(&moved)?;
        assert_eq!(versions.len(), 1);
        assert_eq!(files.version(&moved, &versions[0].id)?.text, "plain words");
        let current = files.preview(&moved)?;
        files.save(&moved, "sealed edit", Some(&current.revision), true)?;
        assert!(!contains(&workspace.join(".history"), b"newer words")?);
        let versions = files.history(&moved)?;
        assert_eq!(files.version(&moved, &versions[0].id)?.text, "newer words");
        // Without the key the versions stay locked.
        let locked = WorkspaceFiles::open(&workspace, &[&tmp.path().join("data")])?;
        assert!(
            locked
                .version(&moved, &versions[0].id)
                .unwrap_err()
                .is::<Locked>()
        );
        Ok(())
    }

    #[test]
    fn history_keeps_a_bounded_number_of_versions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = opened(&tmp)?;
        let mut doc = files.write("Log.md", "0", None)?;
        for n in 1..=history::KEEP + 5 {
            doc = files.save("Log.md", &n.to_string(), Some(&doc.revision), true)?;
        }
        assert_eq!(files.history("Log.md")?.len(), history::KEEP);
        Ok(())
    }

    #[test]
    fn folders_download_as_zip_without_encrypted_notes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = sealed_files(&tmp)?;
        files.mkdir("Docs")?;
        files.mkdir("Docs/Deep")?;
        files.write("Docs/a.md", "alpha", None)?;
        files.write("Docs/Deep/b.txt", "beta", None)?;
        files.write("Private/c.md.enc", "gamma", None)?;
        let archive = files.zip_folder("Docs")?;
        assert_eq!(archive.name, "Docs.zip");
        assert_eq!(archive.files, 2);
        let bytes = &archive.bytes;
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let text = String::from_utf8_lossy(bytes);
        assert!(text.contains("Docs/a.md") && text.contains("Docs/Deep/b.txt"));
        assert!(text.contains("alpha") && text.contains("beta"));
        // The end record counts both entries.
        let end = bytes.len() - 22;
        assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([bytes[end + 10], bytes[end + 11]]), 2);
        let all = files.zip_folder("")?;
        assert_eq!(all.name, "workspace.zip");
        assert_eq!(all.sealed, 1);
        assert!(!String::from_utf8_lossy(&all.bytes).contains("gamma"));
        assert!(files.zip_folder("Private").is_err());
        assert!(files.zip_folder("Missing").is_err());
        Ok(())
    }

    #[test]
    fn content_search_finds_lines_in_text_files_and_private_notes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (workspace, files) = sealed_files(&tmp)?;
        files.mkdir("src")?;
        files.write(
            "src/main.rs",
            "fn main() {\n    launch_rocket();\n}\n",
            None,
        )?;
        files.write("notes.md", "Rocket launch on Friday", None)?;
        files.write("Private/plan.md.enc", "the ROCKET budget", None)?;
        let found = files.find_text("", "rocket")?;
        let mut paths: Vec<_> = found
            .hits
            .iter()
            .map(|h| (h.path.as_str(), h.line))
            .collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                ("Private/plan.md.enc", 1),
                ("notes.md", 1),
                ("src/main.rs", 2)
            ]
        );
        assert_eq!(found.files, 3);
        let scoped = files.find_text("src", "ROCKET")?;
        assert_eq!(scoped.hits.len(), 1);
        assert_eq!(scoped.hits[0].text, "launch_rocket();");
        assert!(files.find_text("", "r").is_err());
        let locked = WorkspaceFiles::open(&workspace, &[&tmp.path().join("data")])?;
        let found = locked.find_text("", "rocket")?;
        assert_eq!(found.locked, 1);
        assert_eq!(found.hits.len(), 2);
        Ok(())
    }
}
