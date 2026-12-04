use anyhow::{Context, Result, bail, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io::Read,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub vault: Option<VaultSettings>,
    pub providers: BTreeMap<String, Provider>,
    pub profiles: BTreeMap<String, Profile>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VaultSettings {
    pub path: std::path::PathBuf,
}

static VAULT: std::sync::OnceLock<crate::vault::Vault> = std::sync::OnceLock::new();

pub fn credential(profile: &str, name: &str) -> Result<String> {
    if let Some(vault) = VAULT.get() {
        return vault
            .get(profile, name)
            .map(ToOwned::to_owned)
            .with_context(|| format!("missing vault entry {profile}/{name}"));
    }
    secret(name)
}
impl Config {
    pub fn vault_path(&self, config_path: &std::path::Path) -> Option<std::path::PathBuf> {
        let path = &self.vault.as_ref()?.path;
        Some(
            config_path
                .parent()
                .unwrap_or(std::path::Path::new("."))
                .join(path),
        )
    }
    pub fn unlock(&self, config_path: &std::path::Path, interactive: bool) -> Result<()> {
        if self.vault.is_some() {
            let pass = crate::vault::passphrase(interactive)?;
            self.unlock_with(config_path, pass.as_bytes())?;
        }
        Ok(())
    }

    pub fn unlock_with(&self, config_path: &std::path::Path, pass: &[u8]) -> Result<()> {
        if let Some(path) = self.vault_path(config_path) {
            let vault = crate::vault::Vault::read(&path, pass)?;
            ensure!(VAULT.set(vault).is_ok(), "vault is already initialized");
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    OpenaiCompatible,
    AnthropicCompatible,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub protocol: Protocol,
    pub base_url: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub provider: String,
    pub model: String,
    pub api_key_env: Option<String>,
    pub fallback: Option<FallbackSettings>,
    #[serde(
        default,
        skip_serializing_if = "crate::builtin_tools::BuiltinTools::is_empty"
    )]
    pub builtin_tools: crate::builtin_tools::BuiltinTools,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub handoff_peers: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub soul: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soul_file: Option<PathBuf>,
    #[serde(skip)]
    pub loaded_soul: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rules: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_file: Option<PathBuf>,
    #[serde(skip)]
    pub loaded_rules: Option<String>,
    #[serde(default)]
    pub stream_replies: bool,
    pub slack: Option<Slack>,
    pub telegram: Option<Telegram>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_link: Option<TelegramLink>,
    pub whatsapp: Option<WhatsApp>,
    pub history: Option<HistorySettings>,
    pub speech: Option<SpeechSettings>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp: BTreeMap<String, McpServer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skills: BTreeMap<String, String>,
    #[serde(default)]
    pub hooks: Hooks,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skill_files: BTreeMap<String, PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_skills: BTreeSet<String>,
    #[serde(skip)]
    pub loaded_skills: BTreeMap<String, String>,
}
impl Profile {
    pub fn has_gateway(&self) -> bool {
        self.slack.is_some() || self.telegram.is_some() || self.whatsapp.is_some()
    }

    pub fn effective_soul(&self) -> Result<&str> {
        if self.soul_file.is_some() {
            self.loaded_soul
                .as_deref()
                .context("persona file not loaded")
        } else {
            Ok(&self.soul)
        }
    }

    pub fn effective_rules(&self) -> Result<&str> {
        if self.rules_file.is_some() {
            self.loaded_rules
                .as_deref()
                .context("rules file not loaded")
        } else {
            Ok(&self.rules)
        }
    }

    /// Resolve configured files relative to the settings directory. Do this
    /// on load and when validating a local settings edit, never for untrusted chat input.
    pub fn load_persona_files(&mut self, settings: &Path) -> Result<()> {
        // Clear old values even when a new path is invalid.
        self.loaded_soul = None;
        self.loaded_rules = None;
        let root = settings
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let soul = self
            .soul_file
            .as_deref()
            .map(|file| {
                read_persona_file(root, file).context("cannot load configured persona file")
            })
            .transpose()?;
        let rules = self
            .rules_file
            .as_deref()
            .map(|file| read_persona_file(root, file).context("cannot load configured rules file"))
            .transpose()?;
        self.loaded_soul = soul;
        self.loaded_rules = rules;
        Ok(())
    }

    pub fn skill_instructions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.skills
            .iter()
            .chain(&self.loaded_skills)
            .filter(|(name, _)| !self.disabled_skills.contains(*name))
            .map(|(name, instructions)| (name.as_str(), instructions.as_str()))
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSettings {
    #[serde(default)]
    pub mode: FallbackMode,
    #[serde(default)]
    pub retries: u8,
    #[serde(default)]
    pub models: Vec<FallbackModel>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackMode {
    #[default]
    Stop,
    Retry,
    Loop,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackModel {
    pub provider: String,
    pub model: String,
    pub api_key_env: Option<String>,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}
fn enabled_by_default() -> bool {
    true
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySettings {
    pub key_env: String,
    pub days: u8,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpServer {
    pub endpoint: String,
    pub token_env: Option<String>,
    pub tools: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechSettings {
    pub base_url: String,
    pub api_key_env: Option<String>,
    pub stt_model: String,
    pub tts_model: String,
    pub voice: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    #[serde(default)]
    pub managers: Vec<String>,
    #[serde(default)]
    pub reviewed_pins: bool,
    #[serde(default)]
    pub user_actions: BTreeSet<ReviewedAction>,
    #[serde(default)]
    pub manager_actions: BTreeSet<ReviewedAction>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewedAction {
    #[default]
    Pin,
    ToolWordCount,
    SystemVersion,
    McpTool,
    BuiltinWebSearch,
}

impl Permissions {
    pub fn allows(&self, actor: &str, action: ReviewedAction) -> bool {
        let grants = if self.managers.iter().any(|manager| manager == actor) {
            &self.manager_actions
        } else {
            &self.user_actions
        };
        (action == ReviewedAction::Pin && self.reviewed_pins) || grants.contains(&action)
    }

    pub fn reviews_enabled(&self) -> bool {
        self.reviewed_pins || !self.user_actions.is_empty() || !self.manager_actions.is_empty()
    }
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hooks {
    #[serde(default)]
    pub ignore_prefixes: Vec<String>,
    pub system_one: Option<SystemOne>,
    #[serde(default)]
    pub audit_completed_turns: bool,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SystemOne {
    #[serde(default)]
    pub enabled: bool,
    pub endpoint: String,
    pub token_env: String,
    pub model: String,
    #[serde(default = "default_decision_timeout")]
    pub timeout_ms: u64,
}
fn default_decision_timeout() -> u64 {
    3_000
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Slack {
    pub app_token_env: String,
    pub bot_token_env: String,
    pub allowed_users: Vec<String>,
    #[serde(default)]
    pub allowed_channels: Vec<String>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramLink {
    pub username: String,
    pub bot_id: i64,
    pub owner_user: i64,
    pub token_env: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Telegram {
    pub token_env: String,
    pub allowed_users: Vec<i64>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WhatsApp {
    /// The linked handset number in international format, digits only.
    pub account: String,
    /// Direct contacts' international phone numbers, digits only.
    pub allowed_users: Vec<String>,
}

fn phone_number(value: &str) -> bool {
    (5..=15).contains(&value.len())
        && !value.starts_with('0')
        && value.bytes().all(|b| b.is_ascii_digit())
}

const MAX_PERSONA_BYTES: usize = 16_384;

fn persona_path(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().len() <= 1024
        && path
            .extension()
            .is_some_and(|extension| extension == "md" || extension == "markdown")
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn read_persona_file(root: &Path, path: &Path) -> Result<String> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::os::unix::fs::MetadataExt;

    ensure!(persona_path(path), "expected a relative Markdown path");
    let root = root
        .canonicalize()
        .context("settings directory unavailable")?;
    let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parent =
        open(&root, directory, Mode::empty()).context("cannot open settings directory")?;
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(part)) = parts.next() {
        if parts.peek().is_some() {
            parent = openat(&parent, part, directory, Mode::empty())
                .context("persona parent must be a real local directory")?;
            continue;
        }
        // Nonblocking prevents an unexpected pipe from stalling startup. No
        // instructions are read until the opened descriptor is validated.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = std::fs::File::from(
            openat(&parent, part, flags, Mode::empty()).context("cannot open persona document")?,
        );
        let metadata = file.metadata().context("cannot inspect persona document")?;
        ensure!(
            metadata.is_file() && metadata.nlink() == 1,
            "persona document must be a regular Markdown file without hard links"
        );
        ensure!(
            metadata.len() <= MAX_PERSONA_BYTES as u64,
            "persona document too large"
        );
        let mut bytes = Vec::new();
        file.take((MAX_PERSONA_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .context("cannot read persona document")?;
        ensure!(
            bytes.len() <= MAX_PERSONA_BYTES,
            "persona document too large"
        );
        let text = String::from_utf8(bytes).context("persona document is not UTF-8")?;
        ensure!(
            !text.trim().is_empty() && !text.contains('\0'),
            "persona document must contain Markdown text"
        );
        return Ok(text);
    }
    anyhow::bail!("expected a relative Markdown path")
}

pub fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!("invalid endpoint URL"))?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        "endpoints must use HTTPS or loopback HTTP"
    );
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid endpoint components"
    );
    Ok(url)
}

fn capability_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn env_name(name: &str) -> bool {
    let mut chars = name.bytes();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == b'_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}
pub fn secret(name: &str) -> Result<String> {
    let value =
        std::env::var(name).with_context(|| format!("missing environment variable {name}"))?;
    ensure!(!value.trim().is_empty(), "{name} is empty");
    Ok(value)
}
impl Config {
    pub fn load(path: &std::path::Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).context("cannot read settings")?;
        let mut cfg: Self = toml::from_str(&raw)
            .map_err(|e| anyhow::anyhow!("invalid settings TOML at byte range {:?}", e.span()))?;
        cfg.validate()?;
        for (name, profile) in &mut cfg.profiles {
            profile
                .load_persona_files(path)
                .with_context(|| format!("{name}: invalid persona documents"))?;
        }
        cfg.load_skill_files(path)?;
        Ok(cfg)
    }
    pub fn load_skill_files(&mut self, settings: &Path) -> Result<()> {
        if self
            .profiles
            .values()
            .all(|profile| profile.skill_files.is_empty())
        {
            return Ok(());
        }
        let root = settings
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .context("skill directory unavailable")?;
        for profile in self.profiles.values_mut() {
            profile.loaded_skills.clear();
            for (name, file) in &profile.skill_files {
                let path = root
                    .join(file)
                    .canonicalize()
                    .context("configured skill unavailable")?;
                ensure!(
                    path.starts_with(&root) && path.is_file(),
                    "skill file must stay within the settings directory"
                );
                let mut contents = String::new();
                std::fs::File::open(&path)
                    .context("cannot open skill file")?
                    .take(4097)
                    .read_to_string(&mut contents)
                    .context("cannot read skill file")?;
                ensure!(
                    !contents.trim().is_empty() && contents.len() <= 4096,
                    "skill file must contain 1–4096 bytes"
                );
                profile.loaded_skills.insert(name.clone(), contents);
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.profiles.is_empty(),
            "at least one profile is required"
        );
        for p in self.providers.values() {
            endpoint(&p.base_url)?;
        }
        let mut accounts = HashSet::new();
        let mut handsets = HashSet::new();
        for (name, p) in &self.profiles {
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
                "invalid profile name"
            );
            let provider = self
                .providers
                .get(&p.provider)
                .context("unknown provider")?;
            ensure!(
                (p.soul_file.is_some() || !p.soul.trim().is_empty()) && !p.model.trim().is_empty(),
                "{name}: model and soul required"
            );
            ensure!(
                [p.soul_file.as_deref(), p.rules_file.as_deref()]
                    .into_iter()
                    .flatten()
                    .all(persona_path),
                "{name}: persona and rules files must be relative Markdown paths"
            );
            ensure!(
                p.mcp.len() <= 8 && p.skills.len() + p.skill_files.len() <= 8,
                "{name}: too many MCP servers or skills"
            );
            if let Some(fallback) = &p.fallback {
                ensure!(
                    fallback.models.len() <= 5
                        && fallback.retries <= 5
                        && (fallback.mode == FallbackMode::Retry || fallback.retries == 0),
                    "{name}: invalid fallback limits"
                );
                let mut routes = BTreeSet::from([(&p.provider, &p.model)]);
                for entry in &fallback.models {
                    ensure!(
                        self.providers.contains_key(&entry.provider)
                            && !entry.model.trim().is_empty()
                            && entry.model.len() <= 512
                            && !entry.model.chars().any(char::is_control)
                            && entry.api_key_env.as_deref().is_none_or(env_name)
                            && routes.insert((&entry.provider, &entry.model)),
                        "{name}: unknown, invalid, or duplicate fallback route"
                    );
                }
            }
            p.builtin_tools.validate()?;
            ensure!(
                p.handoff_peers.len() <= 16
                    && p.handoff_peers
                        .iter()
                        .all(|peer| { peer != name && self.profiles.contains_key(peer) }),
                "{name}: invalid handoff peers"
            );
            for (server, settings) in &p.mcp {
                ensure!(
                    capability_name(server),
                    "{name}: invalid MCP server identifier"
                );
                endpoint(&settings.endpoint)?;
                ensure!(
                    settings.token_env.as_deref().is_none_or(env_name),
                    "{name}: invalid MCP token reference"
                );
                ensure!(
                    !settings.tools.is_empty()
                        && settings.tools.len() <= 64
                        && settings.tools.iter().all(|tool| capability_name(tool)),
                    "{name}: invalid MCP tool allowlist"
                );
            }
            for (name, file) in &p.skill_files {
                ensure!(
                    capability_name(name)
                        && !p.skills.contains_key(name)
                        && file.extension().is_some_and(|suffix| suffix == "md")
                        && file
                            .components()
                            .all(|part| matches!(part, Component::Normal(_))),
                    "{name}: invalid skill file configuration"
                );
            }
            ensure!(
                p.disabled_skills
                    .iter()
                    .all(|name| p.skills.contains_key(name) || p.skill_files.contains_key(name)),
                "{name}: disabled skill not in the profile library"
            );
            for (skill, instructions) in &p.skills {
                ensure!(
                    capability_name(skill)
                        && !instructions.trim().is_empty()
                        && instructions.len() <= 4096,
                    "{name}: invalid skill instructions"
                );
            }
            if let Some(speech) = &p.speech {
                let url = endpoint(&speech.base_url)?;
                ensure!(
                    speech.api_key_env.as_deref().map_or_else(
                        || matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
                        env_name,
                    ) && [&speech.stt_model, &speech.tts_model, &speech.voice]
                        .iter()
                        .all(|field| !field.trim().is_empty()
                            && field.len() <= 128
                            && !field.chars().any(char::is_control)),
                    "{name}: invalid speech settings"
                );
            }
            if let Some(history) = &p.history {
                ensure!(
                    env_name(&history.key_env) && (1..=30).contains(&history.days),
                    "{name}: invalid history configuration"
                );
            }
            if let Some(key) = &p.api_key_env {
                ensure!(env_name(key), "{name}: invalid key reference");
            } else if !matches!(
                endpoint(&provider.base_url)?.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            ) {
                bail!("{name}: remote provider needs an API key reference");
            }
            ensure!(
                !p.hooks
                    .ignore_prefixes
                    .iter()
                    .any(|prefix| prefix.trim().is_empty()),
                "{name}: empty ignore prefix"
            );
            if let Some(s) = &p.slack {
                ensure!(
                    !s.allowed_users.is_empty()
                        && s.allowed_users.iter().all(|id| !id.trim().is_empty()),
                    "{name}: Slack allowlist required"
                );
                for token in [&s.app_token_env, &s.bot_token_env] {
                    ensure!(
                        env_name(token) && accounts.insert(token),
                        "{name}: invalid or reused bot credential reference"
                    );
                }
            }
            if let Some(w) = &p.whatsapp {
                ensure!(
                    phone_number(&w.account),
                    "{name}: WhatsApp account must use an international number such as +<country code><number> in setup"
                );
                ensure!(
                    handsets.insert(&w.account),
                    "{name}: WhatsApp account is already used by another profile"
                );
                ensure!(
                    !w.allowed_users.is_empty()
                        && w.allowed_users.len() <= 256
                        && w.allowed_users
                            .iter()
                            .all(|id| id != &w.account && phone_number(id)),
                    "{name}: add 1 to 256 WhatsApp contact numbers you want to allow, excluding the linked account"
                );
            }
            if let Some(link) = &p.telegram_link {
                ensure!(
                    self.vault.is_some()
                        && link.bot_id > 0
                        && link.owner_user > 0
                        && link.token_env == format!("LAUREN_TELEGRAM_LINK_{}", link.bot_id)
                        && (5..=32).contains(&link.username.len())
                        && link
                            .username
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        && p.telegram
                            .as_ref()
                            .is_none_or(|t| t.token_env == link.token_env),
                    "{name}: invalid linked Telegram bot settings"
                );
            }
            if let Some(t) = &p.telegram {
                ensure!(
                    !t.allowed_users.is_empty() && t.allowed_users.iter().all(|id| *id > 0),
                    "{name}: Telegram allowlist required"
                );
                ensure!(
                    env_name(&t.token_env) && accounts.insert(&t.token_env),
                    "{name}: invalid or reused bot credential reference"
                );
            }
            ensure!(
                !p.permissions.reviews_enabled() || !p.permissions.managers.is_empty(),
                "{name}: reviewed actions require a manager"
            );
            for manager in &p.permissions.managers {
                ensure!(
                    manager.len() <= 128
                        && manager.split_once(':').is_some_and(|(transport, id)| {
                            matches!(transport, "slack" | "telegram" | "whatsapp")
                                && !id.is_empty()
                                && !id.chars().any(char::is_whitespace)
                        }),
                    "{name}: invalid scoped manager ID"
                );
            }
            if let Some(s) = &p.hooks.system_one {
                endpoint(&s.endpoint)?;
                ensure!(
                    env_name(&s.token_env)
                        && !s.model.trim().is_empty()
                        && (100..=15_000).contains(&s.timeout_ms),
                    "{name}: invalid System One settings"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_secure_endpoints() {
        assert!(endpoint("http://example.test/v1").is_err());
        assert!(endpoint("http://127.0.0.1:1234/v1").is_ok());
        assert!(endpoint("https://user:password@example.test/v1").is_err());
    }
}
