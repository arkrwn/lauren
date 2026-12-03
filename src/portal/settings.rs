use crate::settings_store as store;
use anyhow::{Context, Result, bail, ensure};
use lauren::{
    config::{
        Config, FallbackSettings, Profile, Provider, Slack, SystemOne, Telegram, VaultSettings,
        WhatsApp,
    },
    vault::Vault,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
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
            telegram_key: t.map(|s| s.token_env.clone()).unwrap_or_default(),
            telegram_users: t.map(|s| join(&s.allowed_users)).unwrap_or_default(),
            slack: s.is_some(),
            slack_app: s.map(|s| s.app_token_env.clone()).unwrap_or_default(),
            slack_bot: s.map(|s| s.bot_token_env.clone()).unwrap_or_default(),
            slack_users: s.map(|s| join(&s.allowed_users)).unwrap_or_default(),
            slack_channels: s.map(|s| join(&s.allowed_channels)).unwrap_or_default(),
            whatsapp: w.is_some(),
            whatsapp_number: w.map(|s| s.account.clone()).unwrap_or_default(),
            whatsapp_users: w.map(|s| join(&s.allowed_users)).unwrap_or_default(),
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
                token_env: reference(&telegram_key)?,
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
fn apply_vault(path: &Path, body: &mut Value) -> Result<()> {
    let pass = Zeroizing::new(take_sensitive(body, "passphrase")?);
    let confirm = Zeroizing::new(take_sensitive(body, "confirm").unwrap_or_default());
    let secret = Zeroizing::new(take_sensitive(body, "secret")?);
    let name = name(body)?;
    let kind = field(body, "kind")?;
    let rev = field(body, "revision")?;
    ensure!(
        (12..=4096).contains(&pass.len()),
        "Vault passphrase must be 12–4096 bytes."
    );
    ensure!(secret.len() <= 16_384, "Credential too long.");
    store::update(path, Some(rev), |cfg| {
        let profile = cfg.profiles.get(name).context("Unknown profile.")?;
        let reference = match kind {
            "provider" => profile.api_key_env.as_deref(),
            "telegram" => profile.telegram.as_ref().map(|t| t.token_env.as_str()),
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
        }
        .context("Save the credential reference in this profile first.")?
        .to_owned();
        let storage = if let Some(existing) = cfg.vault_path(path) {
            ensure!(
                existing.is_file(),
                "Configured vault file is missing. Recover it before saving."
            );
            existing
        } else {
            ensure!(
                pass.as_str() == confirm.as_str(),
                "Confirm the new vault passphrase."
            );
            let new = path.with_file_name("secrets.vault");
            ensure!(
                !new.exists(),
                "An unreferenced vault already exists. Check the TOML before proceeding."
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
                        if other == name && key == reference {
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
            vault.set(name, &reference, &secret)
        })
    })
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
pub fn dispatch(route: &str, path: &Path, mut body: Value) -> Result<Value> {
    match route {
        "/api/credentials" => {
            let (revision, cfg) = store::snapshot(path)?;
            if field(&body, "revision")? != revision {
                return Err(store::Stale.into());
            }
            let n = name(&body)?;
            let profile = cfg.profiles.get(n).context("Unknown profile.")?;
            let pass = Zeroizing::new(match body["passphrase"].take() {
                Value::String(s) => s,
                _ => String::new(),
            });
            ensure!(pass.len() <= 4096, "Vault passphrase is too long.");
            let vault_path = cfg.vault_path(path);
            let vault = vault_path
                .as_ref()
                .filter(|_| !pass.is_empty())
                .map(|p| Vault::read(p, pass.as_bytes()).context("Cannot unlock the vault."))
                .transpose()?;
            let locked = vault_path.is_some() && vault.is_none();
            let n = name(&body)?;
            let entries = store::credential_refs(profile)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|reference| -> Result<Value> {
                    let status = if locked {
                        "locked"
                    } else if let Some(vault) = &vault {
                        if vault.get(n, reference).is_some() {
                            "saved"
                        } else {
                            "missing"
                        }
                    } else if store::environment_secret(reference)?.is_some() {
                        "environment"
                    } else {
                        "missing"
                    };
                    Ok(json!({"reference":reference,"status":status}))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(json!({"locked":locked,"entries":entries}))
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
                cfg.profiles
                    .get_mut(&n)
                    .context("Unknown profile.")?
                    .hooks
                    .system_one = settings;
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
            Ok(json!({"revision":revision, "profiles":profile_summary(&cfg)}))
        }
        "/api/profile" => {
            let (revision, cfg) = store::snapshot(path)?;
            let p = cfg.profiles.get(name(&body)?).context("Unknown profile.")?;
            Ok(
                json!({"revision":revision, "settings":Fields::from(p), "providers":cfg.providers,
                "vault":cfg.vault.is_some(),"mcp":p.mcp.keys().collect::<Vec<_>>(),"skills":p.skill_files.keys().chain(p.skills.keys()).collect::<Vec<_>>(),
                "fallback":p.fallback,"system_one":p.hooks.system_one,"builtins":p.builtin_tools,"peers":p.handoff_peers}),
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
        "/api/secret" => {
            apply_vault(path, &mut body)?;
            Ok(
                json!({"message":"Secret saved in the encrypted vault. Restart any running gateway."}),
            )
        }
        _ => bail!("Unknown settings action."),
    }
}
