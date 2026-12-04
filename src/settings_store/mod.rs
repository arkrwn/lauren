use anyhow::{Context, Result, bail, ensure};
use lauren::config::{Config, Profile, VaultSettings};
use ring::digest::{SHA256, digest};
use serde::Serialize;
use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table};

const MAX: u64 = 1024 * 1024;

#[derive(Debug)]
pub struct Stale;
impl std::fmt::Display for Stale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Settings changed on disk. Reopen the profile before saving.")
    }
}
impl std::error::Error for Stale {}

fn read(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX,
        "settings must be a regular file no larger than 1 MiB"
    );
    let mut raw = String::new();
    fs::File::open(path)?
        .take(MAX + 1)
        .read_to_string(&mut raw)?;
    ensure!((raw.len() as u64) <= MAX, "settings exceed 1 MiB");
    Ok(raw)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|v| format!("{v:02x}")).collect()
}
pub fn revision(raw: &str) -> String {
    hex(digest(&SHA256, raw.as_bytes()).as_ref())
}
pub fn decode(raw: &str, path: &Path) -> Result<Config> {
    let mut cfg: Config = toml::from_str(raw).map_err(|e| {
        anyhow::anyhow!(
            "Invalid TOML near byte {}. Fix the file and reload.",
            e.span().map_or(0, |s| s.start)
        )
    })?;
    cfg.validate()?;
    for profile in cfg.profiles.values_mut() {
        profile.load_persona_files(path)?;
    }
    cfg.load_skill_files(path)?;
    Ok(cfg)
}
pub fn snapshot(path: &Path) -> Result<(String, Config)> {
    let raw = read(path)?;
    Ok((revision(&raw), decode(&raw, path)?))
}
fn overlay(current: &mut Table, previous: &Table, next: &Table) {
    for (key, before) in previous.iter() {
        if !next.contains_key(key) {
            current.remove(key);
        } else if let Some(after) = next.get(key)
            && before.to_string() != after.to_string()
        {
            match (current.get_mut(key), before, after) {
                (Some(Item::Table(existing)), Item::Table(old), Item::Table(new)) => {
                    overlay(existing, old, new);
                }
                (Some(Item::Value(existing)), _, Item::Value(new)) => {
                    let mut replacement = new.clone();
                    *replacement.decor_mut() = existing.decor().clone();
                    *existing = replacement;
                }
                _ => {
                    current.insert(key, after.clone());
                }
            }
        }
    }
    for (key, item) in next.iter() {
        if !previous.contains_key(key) {
            current.insert(key, item.clone());
        }
    }
}
fn document(cfg: &Config) -> Result<DocumentMut> {
    Ok(toml_edit::ser::to_document(cfg)?)
}
pub fn update(
    path: &Path,
    expected: Option<&str>,
    change: impl FnOnce(&mut Config) -> Result<()>,
) -> Result<()> {
    update_with_revision(path, expected, change).map(|_| ())
}
pub fn update_with_revision(
    path: &Path,
    expected: Option<&str>,
    change: impl FnOnce(&mut Config) -> Result<()>,
) -> Result<String> {
    let dir = path.parent().context("settings directory unavailable")?;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    let mutex = opts.open(dir.join(".lauren-settings.lock"))?;
    mutex.lock()?;
    let raw = read(path)?;
    if expected.is_some_and(|expected| expected != revision(&raw)) {
        return Err(Stale.into());
    }
    let mut cfg = decode(&raw, path)?;
    let before = document(&cfg)?;
    change(&mut cfg)?;
    let next = document(&cfg)?;
    let mut editable: DocumentMut = raw.parse()?;
    overlay(editable.as_table_mut(), before.as_table(), next.as_table());
    let pending = editable.to_string();
    ensure!((pending.len() as u64) <= MAX, "settings exceed 1 MiB");
    decode(&pending, path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(pending.as_bytes())?;
    tmp.as_file().sync_all()?;
    if read(path)? != raw {
        return Err(Stale.into());
    }
    tmp.persist(path).map_err(|e| e.error)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(revision(&pending))
}
pub fn name_valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}
pub fn key_valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|v| v.is_ascii_uppercase() || v.is_ascii_digit() || v == b'_')
}
pub fn keep_key_with_provider(
    profile: &Profile,
    old_provider: &str,
    old_key: Option<&str>,
) -> Result<()> {
    ensure!(
        profile.provider == old_provider
            || profile.api_key_env.is_none()
            || profile.api_key_env.as_deref() != old_key,
        "Changing the provider requires a new API key reference. An old provider's credential will not be reused.",
    );
    Ok(())
}
pub fn new_profile(path: &Path, name: &str, rev: &str) -> Result<()> {
    ensure!(
        name_valid(name),
        "Profile name: use letters, digits, underscores or hyphens (up to 48)."
    );
    update(path, Some(rev), |cfg| {
        ensure!(!cfg.profiles.contains_key(name), "Profile already exists.");
        let (provider, model) = cfg
            .profiles
            .get("personal")
            .or_else(|| cfg.profiles.values().next())
            .map(|p| (p.provider.clone(), p.model.clone()))
            .context("no starter provider")?;
        crate::bootstrap::add_profile_files(
            path.parent().context("missing settings directory")?,
            name,
        )?;
        let profile: Profile = toml::from_str(&toml::to_string(&Starter {
            provider,
            model,
            api_key_env: format!(
                "LAUREN_{}_API_KEY",
                name.to_ascii_uppercase().replace('-', "_")
            ),
            soul_file: format!("profiles/{name}/SOUL.md"),
            rules_file: format!("profiles/{name}/RULES.md"),
        })?)?;
        cfg.profiles.insert(name.into(), profile);
        Ok(())
    })
}
#[derive(Serialize)]
struct Starter {
    provider: String,
    model: String,
    api_key_env: String,
    soul_file: String,
    rules_file: String,
}

pub fn path(path: PathBuf) -> Result<PathBuf> {
    let abs = std::env::current_dir()?.join(path);
    let original = abs.file_name().context("config must be a file path")?;
    let parent = abs
        .parent()
        .context("config must have a directory")?
        .canonicalize()?;
    Ok(parent.join(original))
}
pub fn cli(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let action = args.next().context("run lauren config --help")?;
    if action == "unlock-file" {
        let destination = path(PathBuf::from(
            args.next().context("unlock file path required")?,
        ))?;
        let mut file = crate::bootstrap::default_settings();
        if let Some(arg) = args.next() {
            ensure!(
                arg == "--config",
                "usage: lauren config unlock-file DEST [--config PATH]"
            );
            file = args.next().context("--config needs a path")?.into();
        }
        ensure!(args.next().is_none(), "unexpected argument");
        let file = path(file)?;
        ensure!(
            destination != file,
            "unlock file must not be the settings file"
        );
        let cfg = Config::load(&file)?;
        let storage = cfg.vault_path(&file).context("configure a vault first")?;
        let pass = lauren::vault::prompt_hidden("Vault passphrase: ")?;
        ensure!(
            !pass.contains(['\n', '\r']),
            "passphrase must fit on one line"
        );
        lauren::vault::Vault::read(&storage, pass.as_bytes())?;
        let mut temp = tempfile::NamedTempFile::new_in(
            destination
                .parent()
                .context("unlock directory unavailable")?,
        )?;
        writeln!(temp, "{}", pass.as_str())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&destination)
            .map_err(|e| e.error)
            .context("could not save unlock file; an existing file will not be overwritten")?;
        fs::File::open(
            destination
                .parent()
                .context("unlock directory unavailable")?,
        )?
        .sync_all()?;
        println!(
            "Private unlock file created. Point LAUREN_VAULT_PASSWORD_FILE at it before restarting the service."
        );
        return Ok(());
    }
    if action == "vault-init" {
        let mut file = crate::bootstrap::default_settings();
        if let Some(arg) = args.next() {
            ensure!(
                arg == "--config",
                "usage: lauren config vault-init [--config PATH]"
            );
            file = args.next().context("--config needs a path")?.into();
        }
        ensure!(args.next().is_none(), "unexpected argument");
        let file = path(file)?;
        let pass = lauren::vault::prompt_hidden("New vault passphrase: ")?;
        let again = lauren::vault::prompt_hidden("Confirm passphrase: ")?;
        ensure!(
            pass.len() >= 12 && pass.as_str() == again.as_str(),
            "passphrases must match and be at least 12 bytes"
        );
        update(&file, None, |cfg| {
            ensure!(cfg.vault.is_none(), "vault already configured");
            let storage = file.with_file_name("secrets.vault");
            ensure!(
                !storage.exists(),
                "unreferenced vault already exists; inspect the config first"
            );
            lauren::vault::Vault::update(&storage, pass.as_bytes(), |vault| {
                for (name, p) in &cfg.profiles {
                    for reference in credential_refs(p) {
                        if let Some(value) = environment_secret(reference)? {
                            vault.set(name, reference, &value)?;
                        }
                    }
                }
                Ok(())
            })?;
            cfg.vault = Some(VaultSettings {
                path: "secrets.vault".into(),
            });
            Ok(())
        })?;
        println!("Vault initialized. Restart any running gateway.");
        return Ok(());
    }
    ensure!(action == "set", "run lauren config --help");
    let profile = args
        .next()
        .and_then(|a| a.into_string().ok())
        .context("profile required")?;
    let mut file = crate::bootstrap::default_settings();
    let (mut provider, mut model, mut key) = (None, None, None);
    while let Some(arg) = args.next() {
        let val = args.next().context("option needs a value")?;
        match arg.to_str() {
            Some("--config") => file = val.into(),
            Some("--provider") => {
                provider = Some(
                    val.into_string()
                        .map_err(|_| anyhow::anyhow!("invalid provider"))?,
                )
            }
            Some("--model") => {
                model = Some(
                    val.into_string()
                        .map_err(|_| anyhow::anyhow!("invalid model"))?,
                )
            }
            Some("--key-ref") => {
                let value = val
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid key reference"))?;
                ensure!(
                    key_valid(&value),
                    "use an environment or vault reference, not a secret"
                );
                key = Some(value);
            }
            _ => bail!("unknown option; run lauren config --help"),
        }
    }
    ensure!(
        provider.is_some() || model.is_some() || key.is_some(),
        "specify --provider, --model or --key-ref"
    );
    update(&path(file)?, None, |cfg| {
        let p = cfg.profiles.get_mut(&profile).context("unknown profile")?;
        let previous_provider = p.provider.clone();
        let previous_key = p.api_key_env.clone();
        if let Some(provider) = provider {
            p.provider = provider;
        }
        if let Some(model) = model {
            p.model = model;
        }
        if let Some(key) = key {
            p.api_key_env = Some(key);
        }
        keep_key_with_provider(p, &previous_provider, previous_key.as_deref())?;
        Ok(())
    })?;
    println!("Settings saved. Restart any running gateway.");
    Ok(())
}

pub fn environment_secret(reference: &str) -> Result<Option<zeroize::Zeroizing<String>>> {
    match std::env::var(reference) {
        Ok(value) => {
            let secret = zeroize::Zeroizing::new(value);
            Ok((!secret.trim().is_empty()).then_some(secret))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(_) => anyhow::bail!("A configured environment credential is not UTF-8."),
    }
}

pub fn credential_refs(profile: &Profile) -> impl Iterator<Item = &str> {
    profile
        .api_key_env
        .as_deref()
        .into_iter()
        .chain(profile.history.iter().map(|h| h.key_env.as_str()))
        .chain(
            profile
                .slack
                .iter()
                .flat_map(|s| [s.app_token_env.as_str(), s.bot_token_env.as_str()]),
        )
        .chain(profile.telegram.iter().map(|t| t.token_env.as_str()))
        .chain(
            profile
                .telegram_link
                .iter()
                .filter(|_| profile.telegram.is_none())
                .map(|t| t.token_env.as_str()),
        )
        .chain(
            profile
                .fallback
                .iter()
                .flat_map(|f| f.models.iter().filter_map(|m| m.api_key_env.as_deref())),
        )
        .chain(
            profile
                .hooks
                .system_one
                .iter()
                .map(|h| h.token_env.as_str()),
        )
        .chain(profile.mcp.values().filter_map(|s| s.token_env.as_deref()))
        .chain(
            profile
                .speech
                .iter()
                .filter_map(|s| s.api_key_env.as_deref()),
        )
        .chain(
            profile
                .builtin_tools
                .web_search
                .iter()
                .filter_map(|s| s.token_env.as_deref()),
        )
}
