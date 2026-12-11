//! Read-only File Explorer. Routes must authorize the actor before calling this
//! module and obtain the workspace root from trusted host configuration.
use anyhow::{Context, Result, ensure};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};
use serde::Serialize;
use std::{
    fs::File,
    io::Read,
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
pub(super) struct Preview {
    pub path: String,
    pub text: String,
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
    if lower.split(['.', '-', '_']).any(|word| {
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
    }) {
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

    pub fn preview(&self, relative_file: &str) -> Result<Preview> {
        let path = parts(relative_file)?;
        let (leaf, parents) = path.split_last().context("Choose a workspace file.")?;
        ensure!(text_type(leaf), "This file type cannot be previewed.");
        let dir = self.directory(parents)?;
        let before = statat(&dir, *leaf, AtFlags::SYMLINK_NOFOLLOW)
            .context("Workspace file unavailable.")?;
        ensure!(
            self.entry_kind(&before) == Some(Kind::File) && before.st_size <= MAX_PREVIEW as i64,
            "Workspace file cannot be previewed."
        );
        let fd = open_child(&dir, leaf, FILE_FLAGS).context("Workspace file unavailable.")?;
        let after = fstat(&fd).context("Workspace file unavailable.")?;
        ensure!(
            before.st_dev == after.st_dev
                && before.st_ino == after.st_ino
                && self.entry_kind(&after) == Some(Kind::File)
                && after.st_size <= MAX_PREVIEW as i64,
            "Workspace file cannot be previewed."
        );
        let mut bytes = Vec::new();
        File::from(fd)
            .take(MAX_PREVIEW as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_PREVIEW,
            "Workspace preview exceeds 256 KiB."
        );
        let text = String::from_utf8(bytes).context("Workspace preview is not UTF-8.")?;
        ensure!(
            !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')),
            "Workspace preview is not plain text."
        );
        Ok(Preview {
            path: relative_file.to_owned(),
            text,
        })
    }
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
}
