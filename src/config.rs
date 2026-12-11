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
    ensure!(env_name(name), "Invalid profile credential reference.");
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
pub const MINIMAX_PLAN_PROVIDER: &str = "minimax-plan";
pub const MINIMAX_PLAN_URL: &str = "https://api.minimax.io/v1";

pub fn minimax_plan_endpoint(provider: &Provider) -> bool {
    provider.protocol == Protocol::OpenaiCompatible
        && provider.base_url.trim_end_matches('/') == MINIMAX_PLAN_URL
}

pub fn validate_minimax_plan_key(name: &str, provider: &Provider, key: Option<&str>) -> Result<()> {
    if name == MINIMAX_PLAN_PROVIDER {
        ensure!(
            minimax_plan_endpoint(provider),
            "MiniMax subscription requires its official endpoint."
        );
        ensure!(
            key.is_some_and(|s| s
                .strip_prefix("sk-cp-")
                .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic()))),
            "Enter a MiniMax subscription key, not a pay-as-you-go API key."
        );
    }
    Ok(())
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
    #[serde(default)]
    pub endpoint: String,
    pub token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_expires_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdio: Option<McpStdio>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_sse: bool,
    pub tools: Vec<String>,
}

/// Only a trusted host operator can add a local executable transport.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpStdio {
    pub program: std::path::PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}
pub const MCP_OAUTH_CREDENTIAL_PREFIX: &str = "LAUREN_MCP_OAUTH_";

pub fn validate_mcp_header(name: &str) -> Result<()> {
    ensure!(name.len() <= 64, "MCP header name is too long");
    let field = reqwest::header::HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| anyhow::anyhow!("invalid MCP header name"))?;
    // Some proxies normalize underscores to hyphens before enforcing rules.
    let field = field.as_str().replace('_', "-");
    ensure!(
        !field.starts_with("mcp-")
            && !field.starts_with("proxy-")
            && !field.starts_with("sec-")
            && !field.starts_with("x-forwarded-")
            && !field.starts_with("x-original-")
            && !matches!(
                field.as_str(),
                "accept"
                    | "accept-encoding"
                    | "connection"
                    | "content-encoding"
                    | "content-length"
                    | "content-type"
                    | "cookie"
                    | "cookie2"
                    | "expect"
                    | "forwarded"
                    | "host"
                    | "keep-alive"
                    | "origin"
                    | "referer"
                    | "te"
                    | "trailer"
                    | "transfer-encoding"
                    | "upgrade"
                    | "via"
                    | "x-real-ip"
                    | "x-http-method-override"
                    | "x-method-override"
                    | "x-http-method"
                    | "x-rewrite-url"
            ),
        "MCP header is reserved"
    );
    Ok(())
}

impl McpServer {
    pub fn validate_auth(&self) -> Result<()> {
        if let Some(stdio) = &self.stdio {
            ensure!(
                self.endpoint.is_empty()
                    && !self.legacy_sse
                    && self.token_env.is_none()
                    && self.header_env.is_empty()
                    && self.oauth_expires_unix.is_none(),
                "MCP stdio cannot be combined with HTTP configuration."
            );
            ensure!(
                stdio.program.is_absolute()
                    && stdio.program.file_name().is_some()
                    && stdio
                        .program
                        .components()
                        .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
                    && stdio.program.as_os_str().as_encoded_bytes().len() <= 1024
                    && stdio.args.len() <= 32
                    && stdio
                        .args
                        .iter()
                        .all(|arg| arg.len() <= 1024 && !arg.chars().any(char::is_control))
                    && stdio.env.len() <= 16
                    && stdio.env.iter().all(|(key, reference)| env_name(key)
                        && env_name(reference)
                        && !reference.starts_with(MCP_OAUTH_CREDENTIAL_PREFIX)),
                "Invalid MCP stdio executable, args or environment references."
            );
            return Ok(());
        }
        ensure!(
            !self.legacy_sse || self.oauth_expires_unix.is_none(),
            "OAuth uses Streamable HTTP."
        );

        ensure!(
            self.token_env.as_deref().is_none_or(env_name),
            "invalid MCP token reference"
        );
        let oauth_ref = self
            .token_env
            .as_deref()
            .is_some_and(|name| name.starts_with(MCP_OAUTH_CREDENTIAL_PREFIX));
        ensure!(
            match self.oauth_expires_unix {
                Some(expiry) => oauth_ref && (1..=i64::MAX as u64).contains(&expiry),
                None => !oauth_ref,
            },
            "invalid MCP OAuth expiry or bearer reference"
        );
        ensure!(self.header_env.len() <= 16, "too many MCP headers");
        let mut names = HashSet::new();
        for (name, reference) in &self.header_env {
            validate_mcp_header(name)?;
            let name = name.to_ascii_lowercase().replace('_', "-");
            ensure!(
                name != "authorization" || self.token_env.is_none(),
                "MCP authorization is configured twice"
            );
            ensure!(names.insert(name), "duplicate MCP header");
            ensure!(
                env_name(reference) && !reference.starts_with(MCP_OAUTH_CREDENTIAL_PREFIX),
                "invalid MCP header credential reference"
            );
        }
        Ok(())
    }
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatsAppReplyMode {
    #[default]
    Bot,
    Hybrid,
    OwnerFirst,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WhatsAppPolicy {
    pub mode: WhatsAppReplyMode,
    pub owner_delay_seconds: u16,
    pub handoff_seconds: u16,
    pub decision_check: bool,
}

pub const MAX_WHATSAPP_OWNER_DELAY_SECONDS: u16 = 3600;

impl WhatsAppPolicy {
    pub fn delay(self) -> i64 {
        if self.mode == WhatsAppReplyMode::OwnerFirst {
            i64::from(self.owner_delay_seconds)
        } else {
            0
        }
    }

    pub fn requires_decision(self) -> bool {
        self.mode == WhatsAppReplyMode::Hybrid && self.decision_check
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WhatsApp {
    /// The linked handset number in international format, digits only.
    pub account: String,
    /// Direct contacts' international phone numbers, digits only.
    pub allowed_users: Vec<String>,
    #[serde(default)]
    pub policy: WhatsAppPolicy,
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

fn trusted_owner_and_mode(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let uid = rustix::process::geteuid().as_raw();
    (metadata.uid() == uid || metadata.uid() == 0) && metadata.mode() & 0o022 == 0
}

fn check_prompt_directory(directory: &std::fs::File) -> Result<()> {
    let metadata = directory
        .metadata()
        .context("cannot inspect prompt directory")?;
    ensure!(
        metadata.is_dir() && trusted_owner_and_mode(&metadata),
        "prompt directory must be owned by Lauren's operator or root and cannot be writable by group/other"
    );
    Ok(())
}

fn read_trusted_markdown(root: &Path, path: &Path, max_bytes: usize) -> Result<String> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::os::unix::fs::MetadataExt;

    ensure!(persona_path(path), "expected a relative Markdown path");
    let root = root
        .canonicalize()
        .context("settings directory unavailable")?;
    let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parent = std::fs::File::from(
        open(&root, directory, Mode::empty()).context("cannot open settings directory")?,
    );
    check_prompt_directory(&parent)?;
    let mut parts = path.components().peekable();
    while let Some(Component::Normal(part)) = parts.next() {
        if parts.peek().is_some() {
            parent = std::fs::File::from(
                openat(&parent, part, directory, Mode::empty())
                    .context("prompt parent must be a real local directory")?,
            );
            check_prompt_directory(&parent)?;
            continue;
        }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = std::fs::File::from(
            openat(&parent, part, flags, Mode::empty()).context("cannot open Markdown document")?,
        );
        let metadata = file
            .metadata()
            .context("cannot inspect Markdown document")?;
        ensure!(
            metadata.is_file() && metadata.nlink() == 1,
            "prompt document must be a regular Markdown file without hard links"
        );
        ensure!(
            trusted_owner_and_mode(&metadata),
            "prompt document must be owned by Lauren's operator or root and cannot be writable by group/other"
        );
        ensure!(
            metadata.len() <= max_bytes as u64,
            "prompt document too large"
        );
        let mut text = String::new();
        file.take(max_bytes as u64 + 1)
            .read_to_string(&mut text)
            .context("cannot read UTF-8 Markdown document")?;
        ensure!(text.len() <= max_bytes, "prompt document too large");
        ensure!(
            !text.trim().is_empty() && !text.contains('\0'),
            "prompt document must contain Markdown text"
        );
        return Ok(text);
    }
    bail!("expected a relative Markdown path")
}

fn read_persona_file(root: &Path, path: &Path) -> Result<String> {
    read_trusted_markdown(root, path, MAX_PERSONA_BYTES)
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

/// These values authorize server management, not individual profile integrations.
pub fn host_only_credential(name: &str) -> bool {
    matches!(
        name,
        "LAUREN_TELEGRAM_MANAGER_TOKEN" | "LAUREN_VAULT_PASSWORD_FILE" | "LAUREN_PORTAL_UNLOCK_DIR"
    )
}

pub fn profile_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn env_name(name: &str) -> bool {
    if host_only_credential(name) {
        return false;
    }
    let mut chars = name.bytes();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == b'_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}
pub fn secret(name: &str) -> Result<String> {
    ensure!(env_name(name), "Invalid profile credential reference.");
    let value =
        std::env::var(name).with_context(|| format!("missing environment variable {name}"))?;
    ensure!(!value.trim().is_empty(), "{name} is empty");
    Ok(value)
}
pub const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// Open once, then validate and read from the same descriptor.
pub fn read_settings_text(path: &Path) -> Result<String> {
    use rustix::fs::{Mode, OFlags, open};
    let file = std::fs::File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES,
        "Settings must be a regular file no larger than 1 MiB."
    );
    ensure!(
        trusted_owner_and_mode(&meta),
        "Settings must be owned by Lauren's operator or root and cannot be writable by group/other."
    );
    let mut raw = String::new();
    file.take(MAX_SETTINGS_BYTES + 1).read_to_string(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_SETTINGS_BYTES,
        "Settings exceed 1 MiB."
    );
    Ok(raw)
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = read_settings_text(path).context("cannot read settings")?;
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
            .unwrap_or(Path::new("."));
        for profile in self.profiles.values_mut() {
            profile.loaded_skills.clear();
            for (name, file) in &profile.skill_files {
                let contents = read_trusted_markdown(root, file, 4096)
                    .context("cannot load configured skill file")?;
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
        for (name, p) in &self.providers {
            endpoint(&p.base_url)?;
            if name == MINIMAX_PLAN_PROVIDER {
                ensure!(
                    minimax_plan_endpoint(p),
                    "MiniMax subscription requires its official endpoint."
                );
            }
            if let Some(base) = match name.as_str() {
                "opencode-go" => Some(crate::provider_catalog::GO_BASE),
                "kimi-code" => Some(crate::provider_catalog::KIMI_CODE_BASE),
                _ => None,
            } {
                ensure!(
                    crate::provider_catalog::endpoint_is(p, base),
                    "Subscription provider requires its official endpoint."
                );
            }
        }
        let mut accounts = HashSet::new();
        let mut handsets = HashSet::new();
        let mut profile_names = HashSet::new();
        for (name, p) in &self.profiles {
            ensure!(
                profile_name_valid(name),
                "invalid profile name (maximum 48 characters)"
            );
            ensure!(
                profile_names.insert(name.to_ascii_lowercase()),
                "Profile names must be unique ignoring ASCII case."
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
                p.builtin_tools
                    .web_search
                    .as_ref()
                    .and_then(|s| s.token_env.as_deref())
                    .is_none_or(env_name),
                "{name}: invalid web search token reference"
            );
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
                if settings.stdio.is_none() {
                    endpoint(&settings.endpoint)?;
                }
                settings
                    .validate_auth()
                    .with_context(|| format!("{name}: invalid MCP authentication"))?;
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
                    w.policy.owner_delay_seconds <= MAX_WHATSAPP_OWNER_DELAY_SECONDS
                        && w.policy.handoff_seconds <= 3600,
                    "{name}: WhatsApp delays must be between 0 and 3600 seconds"
                );
                ensure!(
                    !w.policy.requires_decision()
                        || p.hooks.system_one.as_ref().is_some_and(|s| s.enabled),
                    "{name}: WhatsApp hybrid decision check requires an enabled System One policy"
                );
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
    fn config_names_are_bounded_and_case_folded() {
        let mut cfg: Config = toml::from_str(include_str!("../starter/lauren.toml")).unwrap();
        cfg.validate().unwrap();
        let p = cfg.profiles["personal"].clone();
        cfg.profiles.insert("PERSONAL".into(), p.clone());
        assert!(
            cfg.validate()
                .unwrap_err()
                .to_string()
                .contains("ignoring ASCII case")
        );
        cfg.profiles.remove("PERSONAL");
        cfg.profiles.insert("x".repeat(49), p);
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn host_only_secrets_are_not_profile_credentials() {
        let mut cfg: Config = toml::from_str(include_str!("../starter/lauren.toml")).unwrap();
        for reserved in [
            "LAUREN_TELEGRAM_MANAGER_TOKEN",
            "LAUREN_VAULT_PASSWORD_FILE",
        ] {
            cfg.profiles.get_mut("personal").unwrap().api_key_env = Some(reserved.into());
            assert!(cfg.validate().is_err());
            assert!(
                credential("personal", reserved)
                    .unwrap_err()
                    .to_string()
                    .contains("Invalid profile credential")
            );
            assert!(
                secret(reserved)
                    .unwrap_err()
                    .to_string()
                    .contains("Invalid profile credential")
            );
        }
        cfg.profiles.get_mut("personal").unwrap().api_key_env = Some("OPENAI_API_KEY".into());
        cfg.validate().unwrap();
    }

    #[test]
    fn settings_reader_only_accepts_bounded_trusted_regular_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings");
        std::fs::write(&file, "profile fixture").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_settings_text(&file).unwrap(), "profile fixture");
        let alias = dir.path().join("alias");
        symlink(&file, &alias).unwrap();
        assert!(read_settings_text(&alias).is_err());
        assert!(read_settings_text(dir.path()).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o664)).unwrap();
        assert!(read_settings_text(&file).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_SETTINGS_BYTES + 1)
            .unwrap();
        assert!(read_settings_text(&file).is_err());
    }

    #[test]
    fn trusted_prompts_and_skills_reject_shared_write_paths() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("docs");
        std::fs::create_dir(&nested).unwrap();
        let markdown = nested.join("prompt.md");
        std::fs::write(&markdown, "safe text fixture").unwrap();
        let chmod = |path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        // tempfile follows the process umask; keep the fixture root trusted.
        chmod(dir.path(), 0o700);
        chmod(&nested, 0o755);
        chmod(&markdown, 0o644);

        let mut cfg: Config = toml::from_str(include_str!("../starter/lauren.toml")).unwrap();
        let profile = cfg.profiles.get_mut("personal").unwrap();
        profile.soul_file = Some("docs/prompt.md".into());
        profile.rules_file = Some("docs/prompt.md".into());
        profile.skill_files = BTreeMap::from([("trusted".into(), "docs/prompt.md".into())]);
        let config = dir.path().join("lauren.toml");
        std::fs::write(&config, toml::to_string(&cfg).unwrap()).unwrap();
        chmod(&config, 0o644);
        assert!(Config::load(&config).is_ok());

        chmod(&markdown, 0o664);
        let error = cfg
            .profiles
            .get_mut("personal")
            .unwrap()
            .load_persona_files(&config)
            .unwrap_err();
        assert!(format!("{error:#}").contains("writable by group/other"));
        let error = cfg.load_skill_files(&config).unwrap_err();
        assert!(format!("{error:#}").contains("writable by group/other"));
        chmod(&markdown, 0o644);

        chmod(&nested, 0o775);
        assert!(cfg.load_skill_files(&config).is_err());
        chmod(&nested, 0o755);
        symlink(&markdown, nested.join("alias.md")).unwrap();
        cfg.profiles
            .get_mut("personal")
            .unwrap()
            .skill_files
            .insert("trusted".into(), "docs/alias.md".into());
        assert!(cfg.load_skill_files(&config).is_err());
    }

    #[test]
    fn requires_secure_endpoints() {
        assert!(endpoint("http://example.test/v1").is_err());
        assert!(endpoint("http://127.0.0.1:1234/v1").is_ok());
        assert!(endpoint("https://user:password@example.test/v1").is_err());
    }
}
