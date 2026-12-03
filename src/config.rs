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
        if let Some(path) = self.vault_path(config_path) {
            let pass = crate::vault::passphrase(interactive)?;
            let vault = crate::vault::Vault::read(&path, pass.as_bytes())?;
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
    pub soul: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rules: String,
    #[serde(default)]
    pub stream_replies: bool,
    pub slack: Option<Slack>,
    pub telegram: Option<Telegram>,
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
    #[serde(skip)]
    pub loaded_skills: BTreeMap<String, String>,
}
impl Profile {
    pub fn skill_instructions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.skills
            .iter()
            .chain(&self.loaded_skills)
            .map(|(name, instructions)| (name.as_str(), instructions.as_str()))
    }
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
                !p.soul.trim().is_empty() && !p.model.trim().is_empty(),
                "{name}: model and soul required"
            );
            ensure!(
                p.mcp.len() <= 8 && p.skills.len() + p.skill_files.len() <= 8,
                "{name}: too many MCP servers or skills"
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
                    phone_number(&w.account) && handsets.insert(&w.account),
                    "{name}: invalid or shared WhatsApp handset"
                );
                ensure!(
                    !w.allowed_users.is_empty()
                        && w.allowed_users.len() <= 256
                        && w.allowed_users
                            .iter()
                            .all(|id| id != &w.account && phone_number(id)),
                    "{name}: allowlist must contain up to 256 WhatsApp contact numbers (international digits)"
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
