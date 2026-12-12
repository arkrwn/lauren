//! Read-only File Explorer. Routes must authorize the actor before calling this
//! module and obtain the workspace root from trusted host configuration.
use anyhow::{Context, Result, ensure};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};
use serde::Serialize;
use std::{
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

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
const MAX_PREVIEW: usize = 256 * 1024;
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
    // title such as "Token leak.md" stays visible. Other names keep the filter.
    if !is_markdown(part)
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
        Ok(Self { root: fd, id, uid })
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
            entries.push(Entry {
                name: name.to_owned(),
                kind,
                size,
                previewable: size.is_some_and(|n| n <= MAX_PREVIEW as u64) && text_type(name),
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
        let before = statat(dir, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
        ensure!(
            self.entry_kind(&before) == Some(Kind::File) && before.st_size <= MAX_PREVIEW as i64,
            "Workspace file cannot be opened."
        );
        let fd = open_child(dir, leaf, FILE_FLAGS).context("Workspace file unavailable.")?;
        let after = fstat(&fd).context("Workspace file unavailable.")?;
        ensure!(
            before.st_dev == after.st_dev
                && before.st_ino == after.st_ino
                && self.entry_kind(&after) == Some(Kind::File)
                && after.st_size <= MAX_PREVIEW as i64,
            "Workspace file cannot be opened."
        );
        let mut bytes = Vec::new();
        File::from(fd)
            .take(MAX_PREVIEW as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_PREVIEW,
            "Workspace file exceeds 256 KiB."
        );
        Ok(bytes)
    }

    pub fn preview(&self, relative_file: &str) -> Result<Document> {
        let path = parts(relative_file)?;
        let (leaf, parents) = path.split_last().context("Choose a workspace file.")?;
        ensure!(text_type(leaf), "This file type cannot be previewed.");
        let dir = self.directory(parents)?;
        let bytes = self.read_at(&dir, leaf)?;
        let revision = revision(&bytes);
        let text = String::from_utf8(bytes).context("Workspace preview is not UTF-8.")?;
        ensure!(plain_text(&text), "Workspace preview is not plain text.");
        Ok(Document {
            path: relative_file.to_owned(),
            text,
            revision,
        })
    }

    /// Creates a text file when `expected` is `None`, otherwise replaces the
    /// file only if its current bytes still hash to `expected`.
    pub fn write(
        &self,
        relative_file: &str,
        text: &str,
        expected: Option<&str>,
    ) -> Result<Document> {
        let path = parts(relative_file)?;
        let (leaf, parents) = path.split_last().context("Choose a workspace file.")?;
        ensure!(text_type(leaf), "This file type cannot be edited.");
        ensure!(text.len() <= MAX_PREVIEW, "Workspace file exceeds 256 KiB.");
        ensure!(plain_text(text), "Only plain text can be saved.");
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
            }
            Err(rustix::io::Errno::NOENT) if expected.is_none() => {}
            Err(rustix::io::Errno::NOENT) => return Err(Conflict.into()),
            Err(error) => return Err(error.into()),
        }
        let temp = format!(".lauren-{}.tmp", random_hex(8)?);
        let fd = openat(
            &dir,
            temp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .context("Workspace file cannot be written.")?;
        let written = (|| -> Result<()> {
            let mut file = File::from(fd);
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            if expected.is_none() {
                rename_no_replace(&dir, &temp, &dir, leaf)?;
            } else {
                rustix::fs::renameat(&dir, temp.as_str(), &dir, *leaf)?;
            }
            Ok(())
        })();
        if let Err(error) = written {
            let _ = rustix::fs::unlinkat(&dir, temp.as_str(), AtFlags::empty());
            return Err(error);
        }
        let _ = rustix::fs::fsync(&dir);
        Ok(Document {
            path: relative_file.to_owned(),
            text: text.to_owned(),
            revision: revision(text.as_bytes()),
        })
    }

    pub fn mkdir(&self, relative_dir: &str) -> Result<()> {
        let path = parts(relative_dir)?;
        let (leaf, parents) = path.split_last().context("Choose a folder name.")?;
        let dir = self.directory(parents)?;
        match rustix::fs::mkdirat(&dir, *leaf, Mode::from_raw_mode(0o700)) {
            Err(rustix::io::Errno::EXIST) => Err(Conflict.into()),
            other => Ok(other?),
        }
    }

    /// Moves a file or folder without replacing anything at the target.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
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
        let (old_leaf, old_parents) = source.split_last().context("Choose an entry.")?;
        let (new_leaf, new_parents) = target.split_last().context("Choose a new name.")?;
        let old_dir = self.directory(old_parents)?;
        let new_dir = self.directory(new_parents)?;
        let stat = statat(&old_dir, *old_leaf, AtFlags::SYMLINK_NOFOLLOW)
            .context("Workspace entry unavailable.")?;
        ensure!(
            self.entry_kind(&stat).is_some(),
            "Workspace entry cannot be moved."
        );
        rename_no_replace(&old_dir, old_leaf, &new_dir, new_leaf)?;
        Ok(())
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

    /// Reads every Markdown file the listing rules allow, breadth first.
    /// Stops at `max_files` files or `max_bytes` of text and reports that.
    pub fn walk_markdown(
        &self,
        max_files: usize,
        max_bytes: usize,
    ) -> Result<(Vec<(String, String)>, bool)> {
        let mut queue = std::collections::VecDeque::from([String::new()]);
        let mut found = Vec::new();
        let mut bytes = 0usize;
        let mut truncated = false;
        let mut folders = 0usize;
        while let Some(dir) = queue.pop_front() {
            folders += 1;
            if folders > MAX_SCAN {
                truncated = true;
                break;
            }
            let Ok(listing) = self.list(&dir) else {
                continue;
            };
            truncated |= listing.truncated;
            for entry in listing.entries {
                let path = if dir.is_empty() {
                    entry.name.clone()
                } else {
                    format!("{dir}/{}", entry.name)
                };
                match entry.kind {
                    Kind::Directory => queue.push_back(path),
                    Kind::File if is_markdown(&entry.name) && entry.previewable => {
                        if found.len() >= max_files
                            || bytes + entry.size.unwrap_or_default() as usize > max_bytes
                        {
                            truncated = true;
                            continue;
                        }
                        if let Ok(doc) = self.preview(&path) {
                            bytes += doc.text.len();
                            found.push((path, doc.text));
                        }
                    }
                    Kind::File => {}
                }
            }
        }
        found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok((found, truncated))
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
        public_file(&workspace.join("large.md"), vec![b'a'; MAX_PREVIEW + 1])?;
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
                .write("big.md", &"a".repeat(MAX_PREVIEW + 1), None)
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
    fn walk_reads_markdown_in_order_and_reports_limits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (_, files) = opened(&tmp)?;
        files.mkdir("b")?;
        files.write("b/Two.md", "2", None)?;
        files.write("One.md", "1", None)?;
        files.write("skip.txt", "x", None)?;
        let (found, truncated) = files.walk_markdown(10, 1024)?;
        assert!(!truncated);
        assert_eq!(
            found,
            [
                ("One.md".to_owned(), "1".to_owned()),
                ("b/Two.md".to_owned(), "2".to_owned())
            ]
        );
        let (found, truncated) = files.walk_markdown(1, 1024)?;
        assert_eq!(found.len(), 1);
        assert!(truncated);
        Ok(())
    }
}
