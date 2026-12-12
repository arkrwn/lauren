use crate::settings_store as store;
use anyhow::{Context, Result, bail, ensure};
use lauren::{
    config::{
        Config, FallbackSettings, Profile, Provider, Slack, SpeechSettings, SystemOne, Telegram,
        VaultSettings, WhatsApp, WhatsAppPolicy, WhatsAppReplyMode,
    },
    vault::Vault,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    provider: String,
    model: String,
    key_ref: String,
    soul_file: String,
    rules_file: String,
    stream_replies: bool,
    handoff_peers: String,
    telegram: bool,
    telegram_key: String,
    telegram_users: String,
    slack: bool,
    slack_app: String,
    slack_bot: String,
    slack_users: String,
    slack_channels: String,
    whatsapp: bool,
    whatsapp_number: String,
    whatsapp_users: String,
    #[serde(default)]
    whatsapp_reply_mode: WhatsAppReplyMode,
    #[serde(default)]
    whatsapp_owner_delay: String,
    #[serde(default)]
    whatsapp_handoff: String,
    #[serde(default)]
    whatsapp_decision_check: bool,
}
fn whatsapp_seconds(value: &str) -> Result<u16> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(0);
    }
    let seconds: u16 = value
        .parse()
        .context("Enter WhatsApp durations in seconds.")?;
    ensure!(
        seconds <= 3600,
        "WhatsApp durations are limited to 3600 seconds."
    );
    Ok(seconds)
}
fn join<T: ToString>(values: impl IntoIterator<Item = T>) -> String {
    values
        .into_iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}
fn split(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|v| !v.is_empty())
}
fn path(s: &str) -> Option<PathBuf> {
    (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()))
}
fn reference(s: &str) -> Result<String> {
    let s = s.trim();
    ensure!(
        store::key_valid(s),
        "Use a secret reference (uppercase letters, digits, underscores), not a credential."
    );
    Ok(s.into())
}
impl From<&Profile> for Fields {
    fn from(p: &Profile) -> Self {
        let (t, s, w) = (p.telegram.as_ref(), p.slack.as_ref(), p.whatsapp.as_ref());
        Self {
            provider: p.provider.clone(),
            model: p.model.clone(),
            key_ref: p.api_key_env.clone().unwrap_or_default(),
            soul_file: p
                .soul_file
                .as_ref()
                .map(|s| s.to_string_lossy().into())
                .unwrap_or_default(),
            rules_file: p
                .rules_file
                .as_ref()
                .map(|s| s.to_string_lossy().into())
                .unwrap_or_default(),
            stream_replies: p.stream_replies,
            handoff_peers: join(&p.handoff_peers),
            telegram: t.is_some(),
            telegram_key: t
                .map(|s| s.token_env.clone())
                .or_else(|| p.telegram_link.as_ref().map(|link| link.token_env.clone()))
                .unwrap_or_default(),
            telegram_users: t.map(|s| join(&s.allowed_users)).unwrap_or_default(),
            slack: s.is_some(),
            slack_app: s.map(|s| s.app_token_env.clone()).unwrap_or_default(),
            slack_bot: s.map(|s| s.bot_token_env.clone()).unwrap_or_default(),
            slack_users: s.map(|s| join(&s.allowed_users)).unwrap_or_default(),
            slack_channels: s.map(|s| join(&s.allowed_channels)).unwrap_or_default(),
            whatsapp: w.is_some(),
            whatsapp_number: w.map(|s| s.account.clone()).unwrap_or_default(),
            whatsapp_users: w.map(|s| join(&s.allowed_users)).unwrap_or_default(),
            whatsapp_reply_mode: w.map(|s| s.policy.mode).unwrap_or_default(),
            whatsapp_owner_delay: w
                .map(|s| s.policy.owner_delay_seconds.to_string())
                .unwrap_or_default(),
            whatsapp_handoff: w
                .map(|s| s.policy.handoff_seconds.to_string())
                .unwrap_or_default(),
            whatsapp_decision_check: w.is_some_and(|s| s.policy.decision_check),
        }
    }
}
impl Fields {
    fn apply(self, p: &mut Profile) -> Result<()> {
        let Self {
            provider,
            model,
            key_ref,
            soul_file,
            rules_file,
            stream_replies,
            handoff_peers,
            telegram,
            telegram_key,
            telegram_users,
            slack,
            slack_app,
            slack_bot,
            slack_users,
            slack_channels,
            whatsapp,
            whatsapp_number,
            whatsapp_users,
            whatsapp_reply_mode,
            whatsapp_owner_delay,
            whatsapp_handoff,
            whatsapp_decision_check,
        } = self;
        let previous_provider = p.provider.clone();
        let previous_key = p.api_key_env.clone();
        p.provider = provider.trim().into();
        p.model = model.trim().into();
        p.api_key_env = if key_ref.is_empty() {
            None
        } else {
            Some(reference(&key_ref)?)
        };
        store::keep_key_with_provider(p, &previous_provider, previous_key.as_deref())?;
        p.soul_file = path(&soul_file);
        p.rules_file = path(&rules_file);
        p.stream_replies = stream_replies;
        p.handoff_peers = split(&handoff_peers).map(str::to_owned).collect();
        p.telegram = if telegram {
            Some(Telegram {
                token_env: if let Some(link) = &p.telegram_link {
                    link.token_env.clone()
                } else {
                    reference(&telegram_key)?
                },
                allowed_users: split(&telegram_users)
                    .map(str::parse)
                    .collect::<Result<Vec<i64>, _>>()
                    .context("Telegram allowlist requires numeric user IDs.")?,
            })
        } else {
            None
        };
        p.slack = if slack {
            Some(Slack {
                app_token_env: reference(&slack_app)?,
                bot_token_env: reference(&slack_bot)?,
                allowed_users: split(&slack_users).map(str::to_owned).collect(),
                allowed_channels: split(&slack_channels).map(str::to_owned).collect(),
            })
        } else {
            None
        };
        p.whatsapp = if whatsapp {
            Some(WhatsApp {
                account: whatsapp_number.trim().trim_start_matches('+').to_owned(),
                policy: WhatsAppPolicy {
                    mode: whatsapp_reply_mode,
                    owner_delay_seconds: whatsapp_seconds(&whatsapp_owner_delay)?,
                    handoff_seconds: whatsapp_seconds(&whatsapp_handoff)?,
                    decision_check: whatsapp_decision_check,
                },
                allowed_users: split(&whatsapp_users)
                    .map(|s| s.trim_start_matches('+').to_owned())
                    .collect(),
            })
        } else {
            None
        };
        Ok(())
    }
}
fn field<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("{key} is required."))
}
fn name(body: &Value) -> Result<&str> {
    let name = field(body, "name")?;
    ensure!(
        store::name_valid(name),
        "Use letters, digits, underscores or hyphens for the profile name."
    );
    Ok(name)
}
const WRITABLE_CREDENTIAL_KINDS: [&str; 11] = [
    "provider",
    "telegram",
    "speech",
    "system-one",
    "slack-app",
    "slack-bot",
    "fallback-1",
    "fallback-2",
    "fallback-3",
    "fallback-4",
    "fallback-5",
];

fn credential_slot<'a>(profile: &'a Profile, kind: &str) -> Result<Option<&'a str>> {
    Ok(match kind {
        "provider" => profile.api_key_env.as_deref(),
        "telegram" => profile.telegram.as_ref().map(|t| t.token_env.as_str()),
        "speech" => profile
            .speech
            .as_ref()
            .and_then(|s| s.api_key_env.as_deref()),
        "system-one" => profile
            .hooks
            .system_one
            .as_ref()
            .map(|hook| hook.token_env.as_str()),
        "slack-app" => profile.slack.as_ref().map(|s| s.app_token_env.as_str()),
        "slack-bot" => profile.slack.as_ref().map(|s| s.bot_token_env.as_str()),
        _ => {
            let [slot @ b'1'..=b'5'] = kind
                .strip_prefix("fallback-")
                .map(str::as_bytes)
                .unwrap_or_default()
            else {
                bail!("Unknown credential kind.");
            };
            profile
                .fallback
                .as_ref()
                .and_then(|routes| routes.models.get(usize::from(*slot - b'1')))
                .and_then(|route| route.api_key_env.as_deref())
        }
    })
}

fn managed_credential(profile: &Profile, reference: &str) -> bool {
    profile
        .telegram_link
        .as_ref()
        .is_some_and(|link| link.token_env == reference)
}

const CREDENTIAL_MASK: &str = "••••••••";

fn masked_credential(value: &str) -> String {
    // Never disclose the full length, a vendor prefix, or any fragment of a
    // short/non-ASCII secret. Suffix characters must be safe display text.
    if value.len() >= 24 && value.bytes().all(|b| b.is_ascii_graphic()) {
        let suffix = &value[value.len() - 4..];
        if suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return format!("{CREDENTIAL_MASK}{suffix}");
        }
    }
    CREDENTIAL_MASK.into()
}

fn credential_entry(
    profile: &Profile,
    reference: &str,
    locked: bool,
    value: Option<&str>,
    in_environment: bool,
) -> Value {
    let managed = managed_credential(profile, reference);
    let (status, preview) = if locked {
        ("locked", Some(CREDENTIAL_MASK.into()))
    } else if in_environment {
        ("environment", Some(CREDENTIAL_MASK.into()))
    } else if let Some(value) = value {
        ("saved", Some(masked_credential(value)))
    } else {
        ("missing", None)
    };
    let kind = if locked || managed || in_environment {
        None
    } else {
        WRITABLE_CREDENTIAL_KINDS.into_iter().find(
            |kind| matches!(credential_slot(profile, kind), Ok(Some(slot)) if slot == reference),
        )
    };
    json!({
        "reference": reference, "status": status, "masked_preview": preview,
        "editable": kind.is_some(), "kind": kind
    })
}

fn apply_vault(path: &Path, body: &mut Value) -> Result<()> {
    let pass = Zeroizing::new(take_sensitive(body, "passphrase")?);
    let confirm = Zeroizing::new(take_sensitive(body, "confirm").unwrap_or_default());
    let secret = Zeroizing::new(take_sensitive(body, "secret")?);
    let name = name(body)?;
    let kind = field(body, "kind")?;
    let rev = field(body, "revision")?;
    ensure!(
        (12..=4096).contains(&pass.len()),
        "Vault passphrase must be 12 to 4096 bytes."
    );
    ensure!(secret.len() <= 16_384, "Credential too long.");
    store::update(path, Some(rev), |cfg| {
        let profile = cfg.profiles.get(name).context("Unknown profile.")?;
        let reference = credential_slot(profile, kind)?
            .context("Save the credential reference in this profile first.")?
            .to_owned();
        ensure!(
            !managed_credential(profile, &reference),
            "Manage or reconnect this Telegram credential from its channel settings."
        );
        if cfg.vault.is_none() {
            let env = store::environment_secret(&reference)?.map(Zeroizing::new);
            ensure!(
                env.is_none(),
                "This credential is managed by the server environment."
            );
        }
        save_vault_secret(path, cfg, name, &reference, &pass, &confirm, &secret)
    })
}
fn save_vault_secret(
    path: &Path,
    cfg: &mut Config,
    name: &str,
    reference: &str,
    pass: &str,
    confirm: &str,
    secret: &str,
) -> Result<()> {
    save_vault_secrets(path, cfg, name, pass, confirm, &[(reference, secret)])
}
fn save_vault_secrets(
    path: &Path,
    cfg: &mut Config,
    name: &str,
    pass: &str,
    confirm: &str,
    secrets: &[(&str, &str)],
) -> Result<()> {
    let storage = if let Some(existing) = cfg.vault_path(path) {
        ensure!(
            existing.is_file(),
            "Configured vault file is missing. Recover it before saving."
        );
        existing
    } else {
        ensure!(pass == confirm, "Confirm the new vault passphrase.");
        let new = path.with_file_name("secrets.vault");
        ensure!(
            !new.exists(),
            "An unreferenced vault already exists. Verify its origin, then use lauren config vault-recover."
        );
        cfg.vault = Some(VaultSettings {
            path: "secrets.vault".into(),
        });
        new
    };
    let migrating = !storage.exists();
    Vault::update(&storage, pass.as_bytes(), |vault| {
        if migrating {
            for (other, profile) in &cfg.profiles {
                for key in store::credential_refs(profile) {
                    if other == name && secrets.iter().any(|(reference, _)| key == *reference) {
                        continue;
                    }
                    // Unconfigured profiles have references but no secret to migrate.
                    // Do not fall back to the host environment once a vault is enabled.
                    if let Some(value) = store::environment_secret(key)? {
                        vault.set(other, key, &value)?;
                    }
                }
            }
        }
        for (reference, secret) in secrets {
            vault.set(name, reference, secret)?;
        }
        Ok(())
    })
}
pub(super) fn save_managed_telegram(
    path: &Path,
    revision: &str,
    profile: &str,
    link: lauren::config::TelegramLink,
    pass: &str,
    token: &str,
) -> Result<()> {
    ensure!(
        link.bot_id > 0
            && link.owner_user > 0
            && super::telegram_connect::username_valid(&link.username),
        "Invalid Telegram bot identity."
    );
    store::update(path, Some(revision), |cfg| {
        let p = cfg.profiles.get(profile).context("Unknown profile.")?;
        ensure!(
            p.telegram.is_none() && p.telegram_link.is_none(),
            "This profile already has a Telegram bot."
        );
        ensure!(
            cfg.vault.is_some(),
            "Set up the vault once before connecting Telegram."
        );
        ensure!(
            !cfg.profiles
                .values()
                .any(|p| store::credential_refs(p).any(|r| r == link.token_env)),
            "That Telegram bot is already linked or its credential reference is in use."
        );
        save_vault_secret(path, cfg, profile, &link.token_env, pass, "", token)?;
        cfg.profiles
            .get_mut(profile)
            .context("Unknown profile.")?
            .telegram_link = Some(link);
        Ok(())
    })
}
pub(super) fn preset_provider(name: &str) -> Result<Provider> {
    let preset = lauren::provider_catalog::preset(name)
        .context("Add a custom endpoint in Model settings first.")?;
    Ok(Provider {
        protocol: preset.protocol,
        base_url: preset.base_url.into(),
    })
}

fn setup_model(path: &Path, body: &mut Value) -> Result<Value> {
    let secret = Zeroizing::new(optional_sensitive(body, "secret")?);
    let pass = Zeroizing::new(optional_sensitive(body, "passphrase")?);
    let confirm = Zeroizing::new(optional_sensitive(body, "confirm")?);
    let n = name(body)?;
    let rev = field(body, "revision")?;
    let p = field(body, "provider")?;
    ensure!(store::name_valid(p), "Choose a supported provider.");
    let model = field(body, "model")?.trim();
    ensure!(
        !model.is_empty() && model.len() <= 256 && !model.chars().any(char::is_control),
        "Enter a model ID of up to 256 bytes."
    );
    let new_ref = if secret.is_empty() {
        None
    } else {
        ensure!(
            secret.len() <= 16_384 && !secret.chars().any(char::is_control),
            "Invalid API key."
        );
        ensure!(
            (12..=4096).contains(&pass.len()),
            "Vault passphrase must be 12 to 4096 bytes."
        );
        let random = ring::rand::SystemRandom::new();
        let mut bytes = [0_u8; 16];
        ring::rand::SecureRandom::fill(&random, &mut bytes)
            .map_err(|_| anyhow::anyhow!("Cannot generate a credential reference."))?;
        Some(format!(
            "LAUREN_WEB_{}",
            bytes.iter().map(|b| format!("{b:02X}")).collect::<String>()
        ))
    };
    store::update(path, Some(rev), |cfg| {
        if !cfg.providers.contains_key(p) {
            let provider = preset_provider(p)?;
            cfg.providers.insert(p.into(), provider);
        }
        let profile = cfg.profiles.get_mut(n).context("Unknown profile.")?;
        let changed = profile.provider != p;
        if !secret.is_empty() || changed {
            lauren::config::validate_minimax_plan_key(p, &cfg.providers[p], Some(&secret))?;
        }
        if secret.is_empty()
            && !changed
            && cfg.vault.is_none()
            && let Some(key) = profile.api_key_env.as_deref()
        {
            ensure!(
                store::environment_secret(key)?.is_some(),
                "Enter an API key before opening chat."
            );
        }
        if secret.is_empty() && changed {
            ensure!(
                p == "ollama" && cfg.providers[p].base_url == "http://127.0.0.1:11434/v1",
                "Enter an API key when switching to this provider."
            );
            profile.api_key_env = None;
        }
        if let Some(ref reference) = new_ref {
            profile.api_key_env = Some(reference.clone());
        }
        profile.provider = p.into();
        profile.model = model.into();
        if let Some(ref reference) = new_ref {
            save_vault_secret(path, cfg, n, reference, &pass, &confirm, &secret)?;
        }
        Ok(())
    })?;
    if !secret.is_empty() && super::provider_access::can_remember(path) {
        super::provider_access::remember(path, &pass, true).context(
            "Model saved, but its server access could not be enabled. Check the server credential directory."
        )?;
    }
    Ok(json!({"message":"Model saved. Send a message to test the connection."}))
}
fn mcp_settings_view(path: &Path, profile_name: &str) -> Result<Value> {
    let (revision, cfg) = store::snapshot(path)?;
    let profile = cfg.profiles.get(profile_name).context("Unknown profile.")?;
    let servers = profile
        .mcp
        .iter()
        .map(|(id, server)| {
            json!({
                    "id":id,"endpoint":server.endpoint,"tools":server.tools,
                    "token_env":server.token_env,"header_env":server.header_env,
            "oauth_expires_unix":server.oauth_expires_unix,
            "transport":if server.stdio.is_some() { "stdio" } else if server.legacy_sse { "legacy_sse" } else { "http" },
                })
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"name":profile_name,"revision":revision,"servers":servers,"vault_configured":cfg.vault.is_some()}),
    )
}

fn save_mcp_settings(path: &Path, body: &mut Value) -> Result<Value> {
    save_mcp_with_expiry(path, body, None)
}
pub(super) fn save_mcp_with_expiry(
    path: &Path,
    body: &mut Value,
    expiry: Option<u64>,
) -> Result<Value> {
    let pass = Zeroizing::new(optional_sensitive(body, "passphrase")?);
    let confirm = Zeroizing::new(optional_sensitive(body, "confirm")?);
    let token = Zeroizing::new(optional_sensitive(body, "token")?);
    let mut headers = body["headers"].take();
    let supplied = match &mut headers {
        Value::Array(values) if values.len() <= 8 => values.as_mut_slice(),
        Value::Null => &mut [],
        _ => bail!("Add at most eight custom headers."),
    };
    let mut secrets = Vec::new();
    let mut header_env = BTreeMap::new();
    if !token.is_empty() {
        ensure!(
            token.len() <= 8185
                && !token.chars().any(char::is_whitespace)
                && reqwest::header::HeaderValue::from_str(&token).is_ok(),
            "Invalid bearer token."
        );
        secrets.push((mcp_credential_ref(expiry.is_some())?, token));
    }
    let token_env = secrets.first().map(|(reference, _)| reference.clone());
    for header in supplied {
        let value = Zeroizing::new(take_sensitive(header, "value")?);
        let name = field(header, "name")?.trim().to_ascii_lowercase();
        lauren::config::validate_mcp_header(&name)?;
        ensure!(
            !(name == "authorization" && token_env.is_some()),
            "Choose a bearer token or a custom Authorization header, not both."
        );
        ensure!(
            value.len() <= 8192
                && value.trim() == value.as_str()
                && reqwest::header::HeaderValue::from_str(&value).is_ok(),
            "Invalid header value."
        );
        let reference = mcp_credential_ref(false)?;
        ensure!(
            header_env.insert(name, reference.clone()).is_none(),
            "Duplicate header name."
        );
        secrets.push((reference, value));
    }
    if !secrets.is_empty() {
        ensure!(
            (12..=4096).contains(&pass.len()),
            "Enter your Vault passphrase (12 to 4096 bytes)."
        );
    }
    let profile_name = name(body)?;
    let revision = field(body, "revision")?;
    let id = field(body, "id")?.trim();
    let endpoint = field(body, "endpoint")?.trim();
    ensure!(endpoint.len() <= 2048, "MCP endpoint is too long.");
    let url = lauren::config::endpoint(endpoint)?;
    // HTTP loopback MCP can be configured on disk by an operator. The portal
    // only accepts HTTPS; the owner must trust the configured service.
    ensure!(url.scheme() == "https", "Use an HTTPS MCP server URL.");
    let tools = body["tools"]
        .as_array()
        .context("Choose at least one allowed tool.")?;
    ensure!(
        (1..=64).contains(&tools.len()),
        "Choose one to 64 allowed tools."
    );
    let tools = tools
        .iter()
        .map(|tool| {
            let raw = tool.as_str().context("Invalid tool name.")?;
            Ok(raw.trim().to_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        tools.iter().collect::<BTreeSet<_>>().len() == tools.len(),
        "Duplicate tool name."
    );
    if let Some(expires_unix) = expiry {
        ensure!(
            secrets.len() == 1 && header_env.is_empty(),
            "OAuth requires a bearer grant."
        );
        let entry = &mut secrets[0].1;
        #[derive(Serialize)]
        struct Grant<'a> {
            resource: &'a str,
            expires_unix: u64,
            access_token: &'a str,
        }
        let wrapped = serde_json::to_string(&Grant {
            resource: url.as_str(),
            expires_unix,
            access_token: entry.as_str(),
        })?;
        let wrapped = Zeroizing::new(wrapped);
        ensure!(wrapped.len() <= 8192, "OAuth grant is too large to store.");
        *entry = wrapped;
    }
    let legacy_sse = match body["transport"].as_str().unwrap_or("http") {
        "http" => false,
        "legacy_sse" if expiry.is_none() => true,
        _ => bail!("Choose Streamable HTTP or legacy HTTP+SSE."),
    };
    ensure!(
        body.get("stdio").is_none() && body.get("program").is_none(),
        "Local MCP requires host-operator configuration."
    );
    let server = lauren::config::McpServer {
        endpoint: url.to_string(),
        token_env,
        tools,
        header_env,
        oauth_expires_unix: expiry,
        stdio: None,
        legacy_sse,
    };
    let written_revision = store::update_with_revision(path, Some(revision), |cfg| {
        let pairs = secrets
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        ensure!(
            pairs
                .iter()
                .map(|(key, _)| key)
                .collect::<BTreeSet<_>>()
                .len()
                == pairs.len()
                && pairs.iter().all(|(key, _)| !cfg
                    .profiles
                    .values()
                    .any(|p| store::credential_refs(p).any(|r| r == *key))),
            "Credential reference collision."
        );
        let profile = cfg
            .profiles
            .get_mut(profile_name)
            .context("Unknown profile.")?;
        ensure!(
            profile.mcp.get(id).is_none_or(|old| expiry.is_some()
                && old.oauth_expires_unix.is_some()
                && old.endpoint == server.endpoint
                && old.tools == server.tools),
            "An MCP connection with that name already exists."
        );
        profile.mcp.insert(id.to_owned(), server);
        cfg.validate()?;
        if !pairs.is_empty() {
            save_vault_secrets(path, cfg, profile_name, &pass, &confirm, &pairs)?;
        }
        Ok(())
    })?;
    let mut view = mcp_settings_view(path, profile_name)?;
    view["written_revision"] = json!(written_revision);
    Ok(view)
}

pub(super) async fn test_mcp_connection(path: PathBuf, mut body: Value) -> Result<Value> {
    let (profile, server, vault) = tokio::task::spawn_blocking(move || {
        let pass = Zeroizing::new(optional_sensitive(&mut body, "passphrase")?);
        let profile = name(&body)?;
        let expected = field(&body, "revision")?;
        let id = field(&body, "id")?;
        let (revision, cfg) = store::snapshot(&path)?;
        if expected != revision {
            return Err(store::Stale.into());
        }
        let server = cfg
            .profiles
            .get(profile)
            .and_then(|p| p.mcp.get(id))
            .context("Unknown MCP server.")?
            .clone();
        let url = lauren::config::endpoint(&server.endpoint)?;
        ensure!(
            url.scheme() == "https",
            "Browser connection tests require HTTPS."
        );
        let mut vault = None;
        if (server.token_env.is_some() || !server.header_env.is_empty())
            && let Some(vault_path) = cfg.vault_path(&path)
        {
            ensure!(
                (12..=4096).contains(&pass.len()),
                "Enter your Vault passphrase."
            );
            vault =
                Some(Vault::read(&vault_path, pass.as_bytes()).context("Could not unlock Vault.")?);
        }
        Ok::<_, anyhow::Error>((profile.to_owned(), server, vault))
    })
    .await
    .context("Could not read MCP credentials.")??;
    crate::mcp::test_connection(&profile, &server, |profile, reference| {
        if let Some(vault) = &vault {
            return vault
                .get(profile, reference)
                .map(str::to_owned)
                .context("MCP credential is missing.");
        }
        store::environment_secret(reference)?
            .map(|value| value.to_string())
            .context("MCP credential is missing.")
    })
    .await
    .context("MCP connection failed.")?;
    Ok(json!({"connected":true}))
}

fn mcp_credential_ref(oauth: bool) -> Result<String> {
    let mut bytes = [0_u8; 16];
    let random = ring::rand::SystemRandom::new();
    ring::rand::SecureRandom::fill(&random, &mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot generate a credential reference."))?;
    Ok(format!(
        "{}{}",
        if oauth {
            lauren::config::MCP_OAUTH_CREDENTIAL_PREFIX
        } else {
            "LAUREN_WEB_MCP_"
        },
        bytes.iter().map(|b| format!("{b:02X}")).collect::<String>()
    ))
}
fn browser_chat_scope(path: &Path) -> String {
    ring::digest::digest(&ring::digest::SHA256, path.as_os_str().as_encoded_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn optional_sensitive(body: &mut Value, key: &str) -> Result<String> {
    match body[key].take() {
        Value::Null => Ok(String::new()),
        Value::String(value) => Ok(value),
        _ => bail!("Invalid credential field."),
    }
}
fn take_sensitive(body: &mut Value, key: &str) -> Result<String> {
    match body[key].take() {
        Value::String(s) if !s.is_empty() => Ok(s),
        _ => bail!("{key} is required."),
    }
}
fn profile_summary(cfg: &Config) -> Value {
    json!(
        cfg.profiles
            .iter()
            .map(|(n, p)| json!({"name":n,"model":p.model,"provider":p.provider,"telegram":p.telegram.is_some(),"slack":p.slack.is_some(),"whatsapp":p.whatsapp.is_some()}))
            .collect::<Vec<_>>()
    )
}
fn check_fallback_credentials(
    cfg: &Config,
    p: &Profile,
    next: Option<&FallbackSettings>,
) -> Result<()> {
    let destination = |provider: &str| -> Result<_> {
        let provider = cfg
            .providers
            .get(provider)
            .context("Unknown fallback provider.")?;
        Ok((
            provider.protocol,
            reqwest::Url::parse(&provider.base_url)?.origin(),
        ))
    };
    let mut bindings = std::collections::BTreeMap::new();
    if let Some(key) = &p.api_key_env {
        bindings.insert(key.as_str(), destination(&p.provider)?);
    }
    for old in p.fallback.iter().flat_map(|settings| &settings.models) {
        if let Some(key) = &old.api_key_env {
            bindings
                .entry(key.as_str())
                .or_insert(destination(&old.provider)?);
        }
    }
    for new in next.into_iter().flat_map(|settings| &settings.models) {
        if let Some(key) = &new.api_key_env {
            let target = destination(&new.provider)?;
            if let Some(previous) = bindings.get(key.as_str()) {
                ensure!(
                    *previous == target,
                    "A fallback on a different provider origin needs a different credential reference."
                );
            } else {
                bindings.insert(key.as_str(), target);
            }
        }
    }
    Ok(())
}
pub fn dispatch(route: &str, path: &Path, mut body: Value) -> Result<Value> {
    match route {
        "/api/memory/automatic" => super::automatic_memory::dispatch(path, body),
        "/api/knowledge" => super::knowledge::dispatch(
            path,
            serde_json::from_value(body).context("Invalid knowledge request.")?,
        ),
        "/api/chat/model" => {
            let n = name(&body)?;
            let model = field(&body, "model")?.trim();
            ensure!(
                !model.is_empty() && model.len() <= 256 && !model.chars().any(char::is_control),
                "Invalid model ID."
            );
            let expected = field(&body, "revision")?;
            let (current, cfg) = store::snapshot(path)?;
            if current != expected {
                return Err(store::Stale.into());
            }
            let p = cfg.profiles.get(n).context("Unknown profile.")?;
            let swap = p.fallback.as_ref().is_some_and(|settings| {
                settings
                    .models
                    .iter()
                    .any(|entry| entry.provider == p.provider && entry.model == model)
            });
            if swap && body["swap_fallback"].as_bool() != Some(true) {
                return Ok(json!({"requires_fallback_swap":true,"previous_model":p.model}));
            }
            let mut fallback = None;
            let revision = store::update_with_revision(path, Some(expected), |cfg| {
                let p = cfg.profiles.get_mut(n).context("Unknown profile.")?;
                if swap {
                    let settings = p.fallback.as_mut().context("Fallback settings changed.")?;
                    let entry = settings
                        .models
                        .iter_mut()
                        .find(|entry| entry.provider == p.provider && entry.model == model)
                        .context("Fallback route changed.")?;
                    entry.model.clone_from(&p.model);
                    fallback.clone_from(&p.fallback);
                }
                p.model = model.to_owned();
                Ok(())
            })?;
            Ok(json!({"revision":revision,"model":model,"swapped":swap,"fallback":fallback}))
        }
        "/api/credentials" => {
            let (revision, cfg) = store::snapshot(path)?;
            if field(&body, "revision")? != revision {
                return Err(store::Stale.into());
            }
            let pass = Zeroizing::new(optional_sensitive(&mut body, "passphrase")?);
            let n = name(&body)?;
            let profile = cfg.profiles.get(n).context("Unknown profile.")?;
            ensure!(pass.len() <= 4096, "Vault passphrase is too long.");
            let vault_path = cfg.vault_path(path);
            let vault = vault_path
                .as_ref()
                .filter(|_| !pass.is_empty())
                .map(|p| Vault::read(p, pass.as_bytes()).context("Cannot unlock the vault."))
                .transpose()?;
            let locked = vault_path.is_some() && vault.is_none();
            let unlock_choice = |value: &Value| -> Result<Option<bool>> {
                match value {
                    Value::Null => Ok(None),
                    Value::String(s) if s == "remember" => Ok(Some(true)),
                    Value::String(s) if s == "forget" => Ok(Some(false)),
                    _ => bail!("Invalid server unlock choice."),
                }
            };
            let chat_session = body["chat_session"].as_bool().unwrap_or(false);
            let end_chat_session = body["end_chat_session"].as_bool().unwrap_or(false);
            let chat = unlock_choice(&body["chat_unlock"])?;
            let task = unlock_choice(&body["task_unlock"])?;
            ensure!(
                usize::from(chat.is_some())
                    + usize::from(task.is_some())
                    + usize::from(chat_session)
                    + usize::from(end_chat_session)
                    <= 1,
                "Change Chat access and Task access separately."
            );
            if end_chat_session {
                super::provider_access::end_session(path);
            }
            if chat_session {
                ensure!(vault.is_some(), "Verify your Vault passphrase first.");
                super::provider_access::authorize_session(path, &pass)?;
            }
            if let Some(save) = chat.or(task) {
                ensure!(vault.is_some(), "Verify your Vault passphrase first.");
                if task.is_some() {
                    super::provider_access::remember_tasks(path, &pass, save)?;
                } else {
                    super::provider_access::remember(path, &pass, save)?;
                    super::provider_access::end_session(path);
                }
            }
            let entries = store::credential_refs(profile)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|reference| -> Result<Value> {
                    let in_environment = if vault_path.is_none() {
                        store::environment_secret(reference)?
                            .map(Zeroizing::new)
                            .is_some()
                    } else {
                        false
                    };
                    Ok(credential_entry(
                        profile,
                        reference,
                        locked,
                        vault.as_ref().and_then(|vault| vault.get(n, reference)),
                        in_environment,
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(
                json!({"locked":locked,"entries":entries,"chat_unlock_remembered":super::provider_access::remembered(path),"chat_session_active":super::provider_access::session_active(path),"task_unlock_remembered":super::provider_access::tasks_remembered(path)}),
            )
        }
        "/api/system-one" => {
            let n = name(&body)?.to_owned();
            let rev = field(&body, "revision")?.to_owned();
            ensure!(
                body.get("settings").is_some(),
                "System One settings are required."
            );
            let settings: Option<SystemOne> = serde_json::from_value(body["settings"].take())
                .map_err(|_| anyhow::anyhow!("Invalid System One settings."))?;
            store::update(path, Some(&rev), |cfg| {
                let p = cfg.profiles.get_mut(&n).context("Unknown profile.")?;
                if let (Some(old), Some(new)) = (&p.hooks.system_one, &settings) {
                    ensure!(
                        old.endpoint == new.endpoint || old.token_env != new.token_env,
                        "A new decision endpoint needs a different credential reference."
                    );
                }
                p.hooks.system_one = settings;
                Ok(())
            })?;
            Ok(json!({"message":"System One settings saved. Restart the gateway to apply them."}))
        }
        "/api/references" | "/api/references/save" => {
            let (revision, cfg) = store::snapshot(path)?;
            let n = name(&body)?;
            ensure!(cfg.profiles.contains_key(n), "Unknown profile.");
            if route.ends_with("/save") {
                if field(&body, "revision")? != revision {
                    return Err(store::Stale.into());
                }
                let id = crate::profile_state::put_owner_record(
                    path,
                    n,
                    field(&body, "kind")?,
                    body["key"].as_str(),
                    field(&body, "text")?.trim(),
                )?;
                Ok(json!({"id":id,"message":"Saved to this profile's local references."}))
            } else {
                let page = if body["page"].is_null() {
                    1
                } else {
                    body["page"].as_u64().context("Invalid reference page.")?
                };
                let kind = if body["kind"].is_null() {
                    ""
                } else {
                    body["kind"].as_str().context("Invalid reference type.")?
                };
                let query = if body["query"].is_null() {
                    ""
                } else {
                    body["query"].as_str().context("Invalid reference query.")?
                };
                Ok(serde_json::to_value(crate::profile_state::owner_records(
                    path, n, page, kind, query,
                )?)?)
            }
        }
        "/api/profiles" => {
            let (revision, cfg) = store::snapshot(path)?;
            Ok(
                json!({"revision":revision, "profiles":profile_summary(&cfg), "browser_chat_scope":browser_chat_scope(path)}),
            )
        }
        "/api/profile" => {
            let (revision, cfg) = store::snapshot(path)?;
            let profile = name(&body)?;
            let p = cfg.profiles.get(profile).context("Unknown profile.")?;
            let local_whatsapp = crate::whatsapp::local_links(
                path.parent().context("Missing settings directory.")?,
                profile,
                p.whatsapp.as_ref().map(|w| w.account.as_str()),
            );
            let whatsapp_link = match local_whatsapp.as_slice() {
                [account] => json!({"state":"linked","account":account}),
                [] if p.whatsapp.is_some() => json!({"state":"unverified"}),
                [] => json!({"state":"none"}),
                _ => json!({"state":"multiple"}),
            };
            // An authenticated client only receives the state, never the key.
            let provider_key_missing = cfg.vault.is_none()
                && p.api_key_env
                    .as_deref()
                    .is_some_and(|key| !matches!(store::environment_secret(key), Ok(Some(_))));
            Ok(
                json!({"revision":revision, "settings":Fields::from(p), "providers":cfg.providers,"provider_presets":lauren::provider_catalog::PRESETS,"whatsapp_link":whatsapp_link,
                "vault":cfg.vault.is_some(),"provider_unlock":super::chat::provider_unlock_mode(path,&cfg,p),"chat_unlock_can_remember":super::provider_access::can_remember(path),"chat_session_active":super::provider_access::session_active(path),"chat_unlock_remembered":super::provider_access::remembered(path),"task_unlock_remembered":super::provider_access::tasks_remembered(path),"telegram_link":p.telegram_link.as_ref().map(|link| json!({"username":link.username,"owner_user":link.owner_user})),
                "telegram_manager":super::telegram_connect::available(),"provider_key_missing":provider_key_missing,"mcp":p.mcp.keys().collect::<Vec<_>>(),"skills":p.skill_files.keys().chain(p.skills.keys()).collect::<Vec<_>>(),
                "fallback":p.fallback,"system_one":p.hooks.system_one,"builtins":p.builtin_tools,"peers":p.handoff_peers,
                "speech":p.speech,
                "skill_library":p.skills.keys().chain(p.skill_files.keys()).map(|id|json!({"id":id,"enabled":!p.disabled_skills.contains(id),"editable":p.skills.contains_key(id)})).collect::<Vec<_>>(),
                "browser_chat_scope": browser_chat_scope(path)}),
            )
        }
        "/api/save" => {
            let settings: Fields = serde_json::from_value(body["settings"].take())
                .map_err(|_| anyhow::anyhow!("Invalid profile fields."))?;
            let n = name(&body)?;
            store::update(path, Some(field(&body, "revision")?), |cfg| {
                settings.apply(cfg.profiles.get_mut(n).context("Unknown profile.")?)
            })?;
            Ok(json!({"message":"Profile saved. Restart any running gateway to apply changes."}))
        }
        "/api/fallback" => {
            let fallback: Option<FallbackSettings> =
                serde_json::from_value(body["fallback"].take())
                    .map_err(|_| anyhow::anyhow!("Invalid fallback settings."))?;
            let n = name(&body)?;
            let revision =
                store::update_with_revision(path, Some(field(&body, "revision")?), |cfg| {
                    let p = cfg.profiles.get(n).context("Unknown profile.")?;
                    check_fallback_credentials(cfg, p, fallback.as_ref())?;
                    cfg.profiles
                        .get_mut(n)
                        .context("Unknown profile.")?
                        .fallback = fallback;
                    Ok(())
                })?;
            Ok(
                json!({"revision":revision,"message":"Fallback saved. Restart a running gateway to apply changes."}),
            )
        }
        "/api/provider" => {
            let provider: Provider = serde_json::from_value(body["provider"].take())
                .map_err(|_| anyhow::anyhow!("Invalid provider settings."))?;
            let n = name(&body)?;
            store::update(path, Some(field(&body, "revision")?), |cfg| {
                ensure!(
                    !cfg.providers.contains_key(n),
                    "Provider already exists. Use a new name or edit its endpoint in TOML."
                );
                cfg.providers.insert(n.into(), provider);
                Ok(())
            })?;
            Ok(json!({"message":"Provider added. Select it in Model and save the profile."}))
        }
        "/api/create" => {
            store::new_profile(path, name(&body)?, field(&body, "revision")?)?;
            Ok(
                json!({"message":"Profile created with separate persona, memory, knowledge and skills folders."}),
            )
        }
        "/api/voice/config" => {
            let n = name(&body)?.to_owned();
            let speech: Option<SpeechSettings> = serde_json::from_value(body["speech"].take())
                .map_err(|_| anyhow::anyhow!("Invalid speech settings."))?;
            store::update(path, Some(field(&body, "revision")?), |cfg| {
                let p = cfg.profiles.get_mut(&n).context("Unknown profile.")?;
                if let (Some(old), Some(new)) = (&p.speech, &speech) {
                    ensure!(
                        old.base_url == new.base_url
                            || new.api_key_env.is_none()
                            || old.api_key_env != new.api_key_env,
                        "A new speech endpoint needs a different credential reference."
                    );
                }
                p.speech = speech;
                Ok(())
            })?;
            Ok(json!({"message":"Voice settings saved."}))
        }
        "/api/skills" => {
            let n = name(&body)?;
            let id = field(&body, "id")?.trim();
            ensure!(
                store::name_valid(id),
                "Use letters, digits, underscores or hyphens for the skill name."
            );
            store::update(path, Some(field(&body, "revision")?), |cfg| {
                let p = cfg.profiles.get_mut(n).context("Unknown profile.")?;
                match field(&body, "action")? {
                    "save" => {
                        let text = field(&body, "instructions")?.trim();
                        ensure!(
                            !text.is_empty() && text.len() <= 4096,
                            "Enter up to 4096 bytes of skill instructions."
                        );
                        ensure!(
                            !p.skill_files.contains_key(id),
                            "Edit file-backed instructions on disk."
                        );
                        if p.skills.insert(id.into(), text.into()).is_none() {
                            p.disabled_skills.insert(id.into());
                        }
                    }
                    "enable" | "disable" => {
                        ensure!(
                            p.skills.contains_key(id) || p.skill_files.contains_key(id),
                            "Unknown skill."
                        );
                        if field(&body, "action")? == "enable" {
                            p.disabled_skills.remove(id);
                        } else {
                            p.disabled_skills.insert(id.into());
                        }
                    }
                    "remove" => {
                        ensure!(
                            p.skills.remove(id).is_some(),
                            "This skill cannot be removed from the portal."
                        );
                        p.disabled_skills.remove(id);
                    }
                    _ => bail!("Invalid skill action."),
                }
                Ok(())
            })?;
            Ok(
                json!({"message":"Skill settings saved. Restart a running messaging gateway to apply changes."}),
            )
        }
        "/api/setup/model" => setup_model(path, &mut body),
        "/api/mcp/list" => mcp_settings_view(path, name(&body)?),
        "/api/mcp/settings" => save_mcp_settings(path, &mut body),
        "/api/secret" => {
            apply_vault(path, &mut body)?;
            Ok(
                json!({"message":"Secret saved in the encrypted vault. Restart any running gateway."}),
            )
        }
        _ => bail!("Unknown settings action."),
    }
}

#[cfg(test)]
mod managed_telegram_tests {
    use super::*;
    #[test]
    fn encrypted_telegram_link_does_not_enable_replies_or_leak_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("private");
        let path = home.join("lauren.toml");
        crate::bootstrap::init_directory(&home).unwrap();
        let pass = "telegram-fixture-vault-passphrase";
        let token = "321:fixture-not-a-real-bot-credential";
        Vault::update(&home.join("secrets.vault"), pass.as_bytes(), |_| Ok(())).unwrap();
        store::update(&path, None, |cfg| {
            cfg.vault = Some(VaultSettings {
                path: "secrets.vault".into(),
            });
            Ok(())
        })
        .unwrap();
        let (rev, _) = store::snapshot(&path).unwrap();
        let reference = "LAUREN_TELEGRAM_LINK_321";
        let link = lauren::config::TelegramLink {
            username: "lauren_fixturebot".into(),
            bot_id: 321,
            owner_user: 42,
            token_env: reference.into(),
        };
        assert!(
            save_managed_telegram(
                &path,
                &rev,
                "personal",
                link.clone(),
                "wrong-fixture-passphrase",
                token
            )
            .is_err()
        );
        assert_eq!(store::snapshot(&path).unwrap().0, rev);
        save_managed_telegram(&path, &rev, "personal", link, pass, token).unwrap();
        let (_, cfg) = store::snapshot(&path).unwrap();
        let p = &cfg.profiles["personal"];
        assert!(!p.has_gateway());
        assert!(p.telegram.is_none());
        assert_eq!(p.telegram_link.as_ref().unwrap().owner_user, 42);
        assert_eq!(Fields::from(p).telegram_key, reference);
        let profile = dispatch("/api/profile", &path, json!({"name":"personal"})).unwrap();
        assert!(!profile.to_string().contains(token));
        assert!(!std::fs::read_to_string(&path).unwrap().contains(token));
        let saved = Vault::read(&home.join("secrets.vault"), pass.as_bytes()).unwrap();
        assert_eq!(saved.get("personal", reference), Some(token));
    }
    #[test]
    fn mcp_settings_keep_credentials_profile_scoped_and_out_of_config() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("private");
        let path = home.join("lauren.toml");
        crate::bootstrap::init_directory(&home).unwrap();
        let pass = "synthetic-mcp-vault-passphrase";
        let token = "synthetic-mcp-bearer-fixture";
        let key = "synthetic-mcp-header-fixture";
        let rev = store::snapshot(&path).unwrap().0;
        let request = |revision: &str, id: &str, passphrase: &str| {
            json!({
                "name":"personal","revision":revision,"id":id,
                "endpoint":"https://mcp.example.test/rpc","tools":["health"],
                "token":token,"headers":[{"name":"X-Api-Key","value":key}],
                "passphrase":passphrase,"confirm":pass,
            })
        };
        assert!(
            dispatch(
                "/api/mcp/settings",
                &path,
                request(&rev, "example", "wrong-passphrase-fixture")
            )
            .is_err()
        );
        assert_eq!(store::snapshot(&path).unwrap().0, rev);
        let saved = dispatch("/api/mcp/settings", &path, request(&rev, "example", pass)).unwrap();
        assert!(dispatch("/api/mcp/settings", &path, request(&rev, "stale", pass)).is_err());
        let listed = dispatch("/api/mcp/list", &path, json!({"name":"personal"})).unwrap();
        assert_eq!(saved["written_revision"], listed["revision"]);
        assert_eq!(saved["servers"], listed["servers"]);
        for data in [saved.to_string(), std::fs::read_to_string(&path).unwrap()] {
            assert!(!data.contains(token));
            assert!(!data.contains(key));
        }
        let server = &listed["servers"][0];
        let token_ref = server["token_env"].as_str().unwrap();
        let key_ref = server["header_env"]["x-api-key"].as_str().unwrap();
        assert_ne!(key_ref, token_ref);
        let vault = Vault::read(&home.join("secrets.vault"), pass.as_bytes()).unwrap();
        assert_eq!(vault.get("personal", token_ref), Some(token));
        assert_eq!(vault.get("personal", key_ref), Some(key));
        assert_eq!(vault.get("other", key_ref), None);
    }
    #[test]
    fn mcp_oauth_grant_is_bound_in_vault_not_exposed_in_config() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("private");
        let path = home.join("lauren.toml");
        crate::bootstrap::init_directory(&home).unwrap();
        let pass = "synthetic-mcp-oauth-passphrase";
        let endpoint = "https://mcp.example.test/rpc";
        let token = "synthetic-oauth-grant";
        let expiry = 2_000_000_000_u64;
        let rev = store::snapshot(&path).unwrap().0;
        let mut request = json!({"name":"personal","id":"oauth","revision":rev,"endpoint":endpoint,
            "tools":["health"],"passphrase":pass,"confirm":pass,"token":token});
        let saved = save_mcp_with_expiry(&path, &mut request, Some(expiry)).unwrap();
        let server = &saved["servers"][0];
        let reference = server["token_env"].as_str().unwrap();
        assert!(reference.starts_with(lauren::config::MCP_OAUTH_CREDENTIAL_PREFIX));
        assert_eq!(server["oauth_expires_unix"], expiry);
        assert!(!saved.to_string().contains(token));
        assert!(!std::fs::read_to_string(&path).unwrap().contains(token));
        let vault = Vault::read(&home.join("secrets.vault"), pass.as_bytes()).unwrap();
        let grant: Value = serde_json::from_str(vault.get("personal", reference).unwrap()).unwrap();
        assert_eq!(
            grant,
            json!({"resource":endpoint,"access_token":token,"expires_unix":expiry})
        );
    }
    #[test]
    fn credential_preview_and_edits_stay_passphrase_gated_and_profile_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("private");
        let path = home.join("lauren.toml");
        crate::bootstrap::init_directory(&home).unwrap();
        store::new_profile(&path, "other", &store::snapshot(&path).unwrap().0).unwrap();
        let pass = "synthetic-credential-vault-passphrase";
        let current = "synthetic-long-personal-credentialAB42";
        let other = "synthetic-long-isolated-credentialCD92";
        let reference = "LAUREN_PREVIEW_TEST_KEY";
        store::update(&path, None, |cfg| {
            cfg.profiles.get_mut("personal").unwrap().api_key_env = Some(reference.into());
            cfg.profiles.get_mut("other").unwrap().api_key_env = Some(reference.into());
            cfg.vault = Some(VaultSettings {
                path: "secrets.vault".into(),
            });
            Ok(())
        })
        .unwrap();
        Vault::update(&home.join("secrets.vault"), pass.as_bytes(), |vault| {
            vault.set("personal", reference, current)?;
            vault.set("other", reference, other)
        })
        .unwrap();

        let rev = store::snapshot(&path).unwrap().0;
        let request = |name, passphrase: Option<&str>| {
            dispatch(
                "/api/credentials",
                &path,
                json!({"name":name,"revision":rev,"passphrase":passphrase}),
            )
        };
        let locked = request("personal", None).unwrap();
        assert_eq!(locked["entries"][0]["status"], "locked");
        assert_eq!(locked["entries"][0]["masked_preview"], CREDENTIAL_MASK);
        assert_eq!(locked["entries"][0]["editable"], false);
        assert!(request("personal", Some("incorrect-fixture-passphrase")).is_err());
        assert!(
            dispatch(
                "/api/credentials",
                &path,
                json!({
                    "name":"personal","revision":rev,"task_unlock":"remember"
                })
            )
            .is_err()
        );
        assert!(
            dispatch(
                "/api/credentials",
                &path,
                json!({
                    "name":"personal","revision":rev,"chat_unlock":"remember","task_unlock":"forget"
                })
            )
            .is_err()
        );

        let verified = request("personal", Some(pass)).unwrap();
        assert_eq!(
            verified["entries"][0]["masked_preview"],
            format!("{CREDENTIAL_MASK}AB42")
        );
        assert_eq!(verified["entries"][0]["kind"], "provider");
        assert_eq!(verified["entries"][0]["editable"], true);
        assert!(!verified.to_string().contains(current));
        assert!(!verified.to_string().contains("CD92"));
        assert_eq!(
            request("other", Some(pass)).unwrap()["entries"][0]["masked_preview"],
            format!("{CREDENTIAL_MASK}CD92")
        );

        let update = |passphrase| {
            dispatch(
                "/api/secret",
                &path,
                json!({
                    "name":"personal","revision":rev,"kind":"provider","secret":"short-key","passphrase":passphrase
                }),
            )
        };
        assert!(update("incorrect-fixture-passphrase").is_err());
        assert_eq!(
            request("personal", Some(pass)).unwrap()["entries"][0]["masked_preview"],
            format!("{CREDENTIAL_MASK}AB42")
        );
        update(pass).unwrap();
        assert_eq!(
            request("personal", Some(pass)).unwrap()["entries"][0]["masked_preview"],
            CREDENTIAL_MASK
        );
        assert_eq!(
            request("other", Some(pass)).unwrap()["entries"][0]["masked_preview"],
            format!("{CREDENTIAL_MASK}CD92")
        );

        let profile = store::snapshot(&path).unwrap().1;
        let env = credential_entry(&profile.profiles["personal"], reference, false, None, true);
        assert_eq!(env["status"], "environment");
        assert_eq!(env["masked_preview"], CREDENTIAL_MASK);
        assert_eq!(env["editable"], false);
        assert_eq!(masked_credential("safe-but-not-enough"), CREDENTIAL_MASK);
        assert_eq!(
            masked_credential("a-very-long-fixture-with-emoji😀1234"),
            CREDENTIAL_MASK
        );
        assert_eq!(
            masked_credential("a-very-long-fixture-with-punctuation!123"),
            CREDENTIAL_MASK
        );
    }
}
