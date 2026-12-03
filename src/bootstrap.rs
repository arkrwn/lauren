use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, DirBuilder},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

const DIRECTORIES: &[&str] = &[
    "profiles",
    "profiles/personal",
    "profiles/personal/skills",
    "profiles/personal/memory",
    "profiles/personal/knowledge",
];

const FILES: &[(&str, &str)] = &[
    (
        "profiles/personal/SOUL.md",
        include_str!("../starter/SOUL.md"),
    ),
    (
        "profiles/personal/RULES.md",
        include_str!("../starter/RULES.md"),
    ),
    (
        "profiles/personal/skills/concise-summary.md",
        include_str!("../starter/concise-summary.md"),
    ),
    (
        "profiles/personal/skills/task-checklist.md",
        include_str!("../starter/task-checklist.md"),
    ),
    (
        "profiles/personal/mcp.example.toml",
        include_str!("../starter/mcp.example.toml"),
    ),
    (
        "profiles/personal/README.md",
        include_str!("../starter/PROFILE.md"),
    ),
    // Make the active settings visible only after its referenced assets exist.
    ("lauren.toml", include_str!("../starter/lauren.toml")),
];

pub fn home_directory() -> Result<PathBuf> {
    if let Some(path) = env::var_os("LAUREN_HOME").filter(|p| !p.is_empty()) {
        return Ok(path.into());
    }
    env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(p).join(".lauren"))
        .context("HOME is unavailable; set LAUREN_HOME or specify a directory")
}

pub fn default_settings() -> PathBuf {
    let cwd = PathBuf::from("lauren.toml");
    let Ok(home) = home_directory() else {
        return cwd;
    };
    let saved = home.join("lauren.toml");
    if env::var_os("LAUREN_HOME").is_some_and(|p| !p.is_empty())
        || saved.symlink_metadata().is_ok()
        || cwd.symlink_metadata().is_err()
    {
        saved
    } else {
        cwd
    }
}

pub fn run(args: &[String]) -> Result<()> {
    ensure!(args.len() <= 1, "usage: lauren bootstrap [DIR]");
    let root = match args.first() {
        Some(arg) if arg == "--help" || arg == "-h" => {
            println!("Usage: lauren bootstrap [DIR]\nDefault: LAUREN_HOME or ~/.lauren");
            return Ok(());
        }
        Some(arg) if arg.starts_with('-') => anyhow::bail!("usage: lauren bootstrap [DIR]"),
        Some(dir) => PathBuf::from(dir),
        None => home_directory()?,
    };
    init_directory(&root)?;
    println!("Lauren starter ready at {}", root.display());
    Ok(())
}

pub fn init_directory(root: &Path) -> Result<()> {
    ensure!(!root.as_os_str().is_empty(), "empty starter directory");
    let root = env::current_dir()?.join(root);
    ensure!(
        root.file_name().is_some() && !root.components().any(|p| matches!(p, Component::ParentDir)),
        "starter directory must not contain parent traversal or be a filesystem root"
    );
    // The explicit root's parent must already exist. Refuse to traverse a symlink
    // in the path; prefer an explicit physical path if the OS aliases a directory.
    let mut path = PathBuf::new();
    for part in root
        .parent()
        .context("missing starter parent")?
        .components()
    {
        path.push(part.as_os_str());
        check_directory(&path, false)?;
    }
    create_private_directory(&root)?;
    for rel in DIRECTORIES {
        create_private_directory(&root.join(rel))?;
    }
    for (rel, _) in FILES {
        check_file(&root.join(rel))?;
    }
    for (rel, content) in FILES {
        write_private_file(&root.join(rel), content)?;
    }
    let config = lauren::config::Config::load(&root.join("lauren.toml"))?;
    for name in config.profiles.keys().filter(|name| *name != "personal") {
        let directory = root.join("profiles").join(name);
        create_private_directory(&directory)?;
        for folder in ["memory", "knowledge", "skills"] {
            create_private_directory(&directory.join(folder))?;
        }
        write_private_file(
            &directory.join("README.md"),
            include_str!("../starter/PROFILE.md"),
        )?;
        #[cfg(unix)]
        fs::File::open(directory)?.sync_all()?;
    }
    #[cfg(unix)]
    {
        // Include parent entry and each child directory entry in the durable view.
        for path in DIRECTORIES.iter().rev().map(|rel| root.join(rel)).chain([
            root.clone(),
            root.parent()
                .context("missing starter parent")?
                .to_path_buf(),
        ]) {
            fs::File::open(path)?.sync_all()?;
        }
    }
    Ok(())
}

pub fn add_profile_files(root: &Path, name: &str) -> Result<()> {
    let profiles = root.join("profiles");
    create_private_directory(&profiles)?;
    let dir = profiles.join(name);
    create_private_directory(&dir)?;
    for folder in ["memory", "knowledge", "skills"] {
        create_private_directory(&dir.join(folder))?;
    }
    for (file, content) in [
        ("README.md", include_str!("../starter/PROFILE.md")),
        ("SOUL.md", include_str!("../starter/SOUL.md")),
        ("RULES.md", include_str!("../starter/RULES.md")),
        (
            "mcp.example.toml",
            include_str!("../starter/mcp.example.toml"),
        ),
    ] {
        write_private_file(&dir.join(file), content)?;
    }
    Ok(())
}

fn check_directory(path: &Path, private: bool) -> Result<()> {
    let meta = path
        .symlink_metadata()
        .context("starter parent directory unavailable")?;
    ensure!(
        meta.is_dir(),
        "starter cannot use a symlink or non-directory"
    );
    if private {
        require_private(&meta)?;
    }
    Ok(())
}

fn create_private_directory(path: &Path) -> Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error).context("cannot create starter directory"),
    }
    check_directory(path, true)
}

fn require_private(meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "existing starter path is not private; choose a new directory or restrict permissions"
        );
    }
    Ok(())
}

fn check_file(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_file(), "starter cannot use a symlink or non-file");
            require_private(&meta)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).context("cannot inspect starter file"),
    }
}

fn write_private_file(path: &Path, contents: &str) -> Result<()> {
    if check_file(path)? {
        return Ok(());
    }
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("missing starter parent")?)
            .context("cannot create private starter file")?;
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            ensure!(check_file(path)?, "starter file disappeared");
            Ok(())
        }
        Err(error) => Err(error.error).context("cannot save starter file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_root(temp: &tempfile::TempDir) -> PathBuf {
        temp.path().canonicalize().unwrap().join("lauren")
    }

    #[test]
    fn creates_private_loaded_starter_and_never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let root = new_root(&tmp);
        init_directory(&root).unwrap();
        for name in ["memory", "knowledge", "skills"] {
            assert!(root.join("profiles/personal").join(name).is_dir(), "{name}");
        }
        let config = lauren::config::Config::load(&root.join("lauren.toml")).unwrap();
        let personal = &config.profiles["personal"];
        assert_eq!(personal.model, "openrouter/free");
        assert_eq!(personal.loaded_skills.len(), 2);
        assert!(personal.mcp.is_empty());
        assert!(personal.slack.is_none());
        assert!(personal.telegram.is_none());
        assert!(personal.whatsapp.is_none());
        assert!(personal.effective_soul().unwrap().contains("Lauren"));
        assert!(personal.effective_rules().unwrap().contains("authority"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in std::iter::once(root.clone()).chain(DIRECTORIES.iter().map(|p| root.join(p)))
            {
                assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
            }
            for (rel, _) in FILES {
                let mode = root.join(rel).metadata().unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
        }

        let rules = root.join("profiles/personal/RULES.md");
        fs::write(&rules, "Operator-owned rule").unwrap();
        let settings = root.join("lauren.toml");
        let mut custom = fs::read_to_string(&settings).unwrap();
        custom.push_str("\n# Operator customization\n");
        fs::write(&settings, &custom).unwrap();
        init_directory(&root).unwrap();
        assert_eq!(fs::read_to_string(rules).unwrap(), "Operator-owned rule");
        assert_eq!(fs::read_to_string(settings).unwrap(), custom);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_for_root_ancestor_and_file() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = new_root(&tmp);
        let alias = root.with_file_name("alias");
        create_private_directory(&root).unwrap();
        symlink(&root, &alias).unwrap();
        assert!(init_directory(&alias).is_err());
        assert!(init_directory(&alias.join("starter")).is_err());
        let redirected = root.join("redirected.toml");
        symlink(&redirected, root.join("lauren.toml")).unwrap();
        assert!(init_directory(&root).is_err());
        assert!(!redirected.exists());
        assert!(root.join("lauren.toml").is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_existing_public_settings_without_changing_contents_or_mode() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = new_root(&tmp);
        init_directory(&root).unwrap();
        let settings = root.join("lauren.toml");
        let before = fs::read(&settings).unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(init_directory(&root).is_err());
        assert_eq!(fs::read(&settings).unwrap(), before);
        assert_eq!(
            settings.metadata().unwrap().permissions().mode() & 0o777,
            0o644
        );
    }
}
