//! List models for the saved route without making an inference request.
use crate::settings_store as store;
use anyhow::{Context, Result, ensure};
use lauren::{
    config::{Protocol, Provider, secret},
    provider,
    vault::Vault,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;
static LOOKUPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    name: String,
    revision: String,
    #[serde(default)]
    passphrase: String,
}

struct Route {
    provider: Provider,
    key: Option<Zeroizing<String>>,
}

fn resolve(path: &Path, request: Lookup) -> Result<Route> {
    ensure!(store::name_valid(&request.name), "Select a saved profile.");
    let passphrase = Zeroizing::new(request.passphrase);
    ensure!(passphrase.len() <= 4096, "Vault passphrase is too long.");
    let (revision, cfg) = store::snapshot(path)?;
    if revision != request.revision {
        return Err(store::Stale.into());
    }
    let profile = cfg
        .profiles
        .get(&request.name)
        .context("Unknown profile.")?;
    let provider = cfg
        .providers
        .get(&profile.provider)
        .context("Unknown provider.")?
        .clone();
    let key = route_key(
        path,
        cfg.vault_path(path),
        &request.name,
        profile.api_key_env.as_deref(),
        passphrase,
    )?;
    provider_plan_key(&profile.provider, &provider, key.as_ref())?;
    Ok(Route { provider, key })
}

fn provider_plan_key(
    name: &str,
    provider: &Provider,
    key: Option<&Zeroizing<String>>,
) -> Result<()> {
    lauren::config::validate_minimax_plan_key(name, provider, key.map(|value| value.as_str()))
}

fn route_key(
    path: &Path,
    storage: Option<PathBuf>,
    name: &str,
    reference: Option<&str>,
    passphrase: Zeroizing<String>,
) -> Result<Option<Zeroizing<String>>> {
    let key = match reference {
        Some(reference) => {
            let value = if let Some(storage) = storage {
                let passphrase = if passphrase.is_empty() {
                    super::provider_access::passphrase(path)
                        .context("Enable provider access in Vault to list models.")?
                } else {
                    passphrase
                };
                let vault = Vault::read(&storage, passphrase.as_bytes())
                    .context("Cannot unlock the vault.")?;
                Zeroizing::new(
                    vault
                        .get(name, reference)
                        .context("Save this profile's provider key in Vault first.")?
                        .to_owned(),
                )
            } else {
                Zeroizing::new(
                    secret(reference)
                        .context("Set the configured credential or add it in Vault first.")?,
                )
            };
            Some(value)
        }
        None => None,
    };
    Ok(key)
}

pub async fn list(path: PathBuf, request: Lookup) -> Result<Vec<String>> {
    let _slot = LOOKUPS
        .try_acquire()
        .context("Model lookups are busy. Try again shortly.")?;
    let route = tokio::task::spawn_blocking(move || resolve(&path, request)).await??;
    catalog(route).await
}

/// Browsing a public catalog does not need a saved credential. Private
/// providers without a usable key return only the models already in settings.
pub(super) async fn chat_list(path: PathBuf, request: ChatCatalog) -> Result<serde_json::Value> {
    use serde_json::json;
    let _slot = LOOKUPS
        .try_acquire()
        .context("Model lookups are busy. Try again shortly.")?;
    let Catalog { route, saved, kind } =
        tokio::task::spawn_blocking(move || resolve_chat_catalog(&path, request)).await??;
    let result = match route {
        Some(route) => catalog(route).await.ok(),
        None => None,
    };
    Ok(match result {
        Some(mut models) => {
            models.extend(saved);
            models.sort_unstable();
            models.dedup();
            json!({"models":models,"source":if kind == "public" {"public"} else {"provider"}})
        }
        None => json!({"models":saved,"source": if kind == "unconfigured" {kind} else {"saved"}}),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChatCatalog {
    name: String,
    revision: String,
    provider: Option<String>,
}

struct Catalog {
    route: Option<Route>,
    saved: Vec<String>,
    kind: &'static str,
}

fn public_catalog(provider: &Provider) -> Option<Provider> {
    if provider.protocol != Protocol::OpenaiCompatible
        || !matches!(
            provider.base_url.as_str(),
            "https://openrouter.ai/api/v1" | "https://openrouter.ai/api/v1/"
        )
    {
        return None;
    }
    Some(Provider {
        protocol: Protocol::OpenaiCompatible,
        base_url: "https://openrouter.ai/api/v1".into(),
    })
}

fn chat_route_reference<'a>(
    profile: &'a lauren::config::Profile,
    provider_name: &str,
) -> Option<Option<&'a str>> {
    if profile.provider == provider_name {
        return Some(profile.api_key_env.as_deref());
    }
    let mut references = profile
        .fallback
        .iter()
        .flat_map(|f| &f.models)
        .filter(|m| m.provider == provider_name)
        .map(|m| m.api_key_env.as_deref());
    let first = references.next()?;
    // Different accounts on the same provider may see different catalogs.
    // Do not guess which credential to use when the route is ambiguous.
    references.all(|other| other == first).then_some(first)
}

fn resolve_chat_catalog(path: &Path, request: ChatCatalog) -> Result<Catalog> {
    ensure!(store::name_valid(&request.name), "Select a saved profile.");
    let (revision, cfg) = store::snapshot(path)?;
    if revision != request.revision {
        return Err(store::Stale.into());
    }
    let profile = cfg
        .profiles
        .get(&request.name)
        .context("Unknown profile.")?;
    let provider_name = request.provider.as_deref().unwrap_or(&profile.provider);
    let provider = cfg
        .providers
        .get(provider_name)
        .context("Unknown provider.")?;
    let mut saved = Vec::new();
    if provider_name == profile.provider {
        saved.push(profile.model.clone());
    }
    for fallback in profile
        .fallback
        .iter()
        .flat_map(|fallback| &fallback.models)
    {
        if fallback.provider == provider_name && !saved.contains(&fallback.model) {
            saved.push(fallback.model.clone());
        }
    }
    if let Some(provider) = public_catalog(provider)
        .or_else(|| lauren::provider_catalog::opencode_catalog(provider).map(|_| provider.clone()))
    {
        return Ok(Catalog {
            route: Some(Route {
                provider,
                key: None,
            }),
            saved,
            kind: "public",
        });
    }
    let reference = chat_route_reference(profile, provider_name).or_else(|| {
        (provider.protocol == Protocol::OpenaiCompatible
            && provider.base_url == "http://127.0.0.1:11434/v1")
            .then_some(None)
    });
    let Some(reference) = reference else {
        return Ok(Catalog {
            route: None,
            saved,
            kind: "unconfigured",
        });
    };
    let route = route_key(
        path,
        cfg.vault_path(path),
        &request.name,
        reference,
        Zeroizing::new(String::new()),
    )
    .ok()
    .filter(|key| provider_plan_key(provider_name, provider, key.as_ref()).is_ok())
    .map(|key| Route {
        provider: provider.clone(),
        key,
    });
    Ok(Catalog {
        route,
        saved,
        kind: "provider",
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    name: String,
    revision: String,
    provider: String,
    #[serde(default)]
    secret: String,
}
pub async fn preview(path: PathBuf, request: Preview) -> Result<Vec<String>> {
    let key = Zeroizing::new(request.secret);
    ensure!(
        key.len() <= 16_384 && !key.chars().any(char::is_control),
        "Invalid API key."
    );
    let route = tokio::task::spawn_blocking(move || -> Result<_> {
        let (revision, cfg) = store::snapshot(&path)?;
        if revision != request.revision {
            return Err(store::Stale.into());
        }
        ensure!(
            cfg.profiles.contains_key(&request.name),
            "Choose a profile."
        );
        let provider = match cfg.providers.get(&request.provider) {
            Some(value) => value.clone(),
            None => super::settings::preset_provider(&request.provider)?,
        };
        lauren::config::validate_minimax_plan_key(&request.provider, &provider, Some(&key))?;
        let local =
            request.provider == "ollama" && provider.base_url == "http://127.0.0.1:11434/v1";
        let public = lauren::provider_catalog::opencode_catalog(&provider).is_some()
            || lauren::provider_catalog::interactive_only(&provider);
        ensure!(
            !key.is_empty() || local || public,
            "Enter a key to discover models in setup, or enter the model ID manually."
        );
        Ok(Route {
            provider,
            key: (!key.is_empty()).then_some(key),
        })
    })
    .await??;
    catalog(route).await
}

async fn catalog(route: Route) -> Result<Vec<String>> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .build()?;
    tokio::time::timeout(
        Duration::from_secs(9),
        provider::list_models(&client, &route.provider, route.key.as_ref().map(|k| k.as_str())),
    )
    .await
    .context("The provider catalog timed out. You can still enter a model ID manually.")?
    .context("Could not list models for the saved provider. Check the endpoint and credential, or enter a model ID manually.")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BillingRequest {
    name: String,
    revision: String,
}

fn billing_endpoint(base: &str) -> Option<(&'static str, &'static str)> {
    let url = reqwest::Url::parse(base).ok()?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match (url.host_str()?, url.path().trim_end_matches('/')) {
        ("openrouter.ai", "/api/v1") => Some(("openrouter", "https://openrouter.ai/api/v1/key")),
        ("opencode.ai", "/inference/go/openai/v1") => {
            Some(("opencode-go", "https://opencode.ai/inference/go/v1/usage"))
        }
        ("api.deepseek.com", "" | "/v1") => {
            Some(("deepseek", "https://api.deepseek.com/user/balance"))
        }
        _ => None,
    }
}

fn billing_values(service: &str, data: &serde_json::Value) -> serde_json::Value {
    use serde_json::{Value, json};
    if service == "opencode-go" {
        let meters = ["rolling", "weekly", "monthly"]
            .into_iter()
            .filter_map(|window| {
                let entry = &data["usage"][window];
                let used = entry["percent"].as_u64().filter(|n| *n <= 100)?;
                Some(json!({"window":window,"used":used}))
            })
            .collect::<Vec<_>>();
        return json!({"supported":true,"available":!meters.is_empty(),"provider":service,"meters":meters});
    }
    if service == "openrouter" {
        let spend = |key: &str| {
            data["data"][key]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
        };
        if spend("usage").is_none() && spend("usage_daily").is_none() {
            return json!({"supported":true,"available":false,"provider":service});
        }
        return json!({"supported":true,"available":true,"provider":service,"currency":"USD",
            "total":spend("usage"),"today":spend("usage_daily"),"week":spend("usage_weekly"),
            "month":spend("usage_monthly"),"limit_remaining":spend("limit_remaining")});
    }
    let balances = data["balance_infos"]
        .as_array()
        .into_iter()
        .flatten()
        .take(8)
        .filter_map(|row| {
            let currency = row["currency"]
                .as_str()
                .filter(|v| v.len() == 3 && v.bytes().all(|c| c.is_ascii_uppercase()))?;
            let amount = row["total_balance"]
                .as_str()
                .and_then(|v| v.parse::<f64>().ok())
                .or_else(|| row["total_balance"].as_f64())
                .filter(|n| n.is_finite())?;
            Some(json!({"currency":currency,"total":amount}))
        })
        .collect::<Vec<Value>>();
    json!({"supported":true,"available":!balances.is_empty(),"provider":service,"balances":balances})
}

pub(super) async fn billing(path: PathBuf, request: BillingRequest) -> Result<serde_json::Value> {
    use serde_json::json;
    let _slot = LOOKUPS
        .try_acquire()
        .context("Provider lookups are busy. Try again shortly.")?;
    let info = tokio::task::spawn_blocking(move || -> Result<_> {
        let (revision, cfg) = store::snapshot(&path)?;
        if revision != request.revision {
            return Err(store::Stale.into());
        }
        let profile = cfg
            .profiles
            .get(&request.name)
            .context("Unknown profile.")?;
        let provider = cfg
            .providers
            .get(&profile.provider)
            .context("Unknown provider.")?;
        let Some((service, endpoint)) = billing_endpoint(&provider.base_url) else {
            return Ok(None);
        };
        let key = resolve(
            &path,
            Lookup {
                name: request.name,
                revision,
                passphrase: String::new(),
            },
        )?
        .key
        .context("The saved provider needs a key for balance or spend.")?;
        Ok(Some((service, endpoint, key)))
    })
    .await??;
    let Some((service, url, key)) = info else {
        return Ok(json!({"supported":false}));
    };
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .build()?;
    let response = http
        .get(url)
        .bearer_auth(key.as_str())
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Provider usage endpoint unavailable."))?;
    let data = provider::setup_json(response)
        .await
        .map_err(|_| anyhow::anyhow!("Provider did not return usage for this key."))?;
    Ok(billing_values(service, &data))
}

#[cfg(test)]
mod billing_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn provider_catalog_only_uses_an_unambiguous_profile_binding() -> Result<()> {
        let mut profile: lauren::config::Profile = toml::from_str(
            r#"
            provider = "primary"
            model = "first"
            api_key_env = "PRIMARY_KEY"
            [[fallback.models]]
            provider = "secondary"
            model = "fallback"
            api_key_env = "SECONDARY_KEY"
        "#,
        )?;
        assert_eq!(
            chat_route_reference(&profile, "primary"),
            Some(Some("PRIMARY_KEY"))
        );
        assert_eq!(
            chat_route_reference(&profile, "secondary"),
            Some(Some("SECONDARY_KEY"))
        );
        assert_eq!(chat_route_reference(&profile, "unbound"), None);
        let routes = &mut profile.fallback.as_mut().unwrap().models;
        let mut another = routes[0].clone();
        another.api_key_env = Some("OTHER_ACCOUNT".into());
        routes.push(another);
        assert_eq!(chat_route_reference(&profile, "secondary"), None);
        Ok(())
    }
    #[test]
    fn chat_public_catalog_only_matches_exact_openrouter_endpoint() {
        let provider = |base: &str| Provider {
            protocol: Protocol::OpenaiCompatible,
            base_url: base.into(),
        };
        assert!(public_catalog(&provider("https://openrouter.ai/api/v1/")).is_some());
        for base in [
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai.example/api/v1",
            "https://user@openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1?token=not-allowed",
            "https://openrouter.ai:8443/api/v1",
            "https://api.deepseek.com/v1",
        ] {
            assert!(public_catalog(&provider(base)).is_none());
        }
        assert!(
            serde_json::from_value::<ChatCatalog>(
                json!({"name":"fixture","revision":"fixture","passphrase":"should-not-be-accepted"})
            )
            .is_err()
        );
    }
    #[test]
    fn go_usage_is_quota_not_spend() {
        let result = billing_values(
            "opencode-go",
            &serde_json::json!({
                "usage":{"rolling":{"percent":30}, "weekly":{"percent":100}, "monthly":{"percent":101}}
            }),
        );
        assert_eq!(
            result["meters"],
            serde_json::json!([{"window":"rolling","used":30},{"window":"weekly","used":100}])
        );
        assert!(result.get("currency").is_none());
    }

    #[test]
    fn billing_sends_credentials_only_to_exact_supported_origins() {
        for url in [
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai.example/api/v1",
            "https://user@openrouter.ai/api/v1",
            "https://api.deepseek.com:8443/v1",
            "https://openrouter.ai/api/v1?other=yes",
        ] {
            assert!(billing_endpoint(url).is_none());
        }
        assert_eq!(
            billing_endpoint("https://api.deepseek.com/v1").unwrap().0,
            "deepseek"
        );
        assert_eq!(
            billing_endpoint("https://openrouter.ai/api/v1/").unwrap().0,
            "openrouter"
        );
        let value = billing_values(
            "openrouter",
            &json!({"data":{"usage":2.01,"usage_daily":0.15,"key":"do-not-return"}}),
        );
        assert_eq!(value["today"], 0.15);
        assert!(!value.to_string().contains("do-not-return"));
        let value = billing_values(
            "deepseek",
            &json!({"balance_infos":[{"currency":"USD","total_balance":"3.80"}]}),
        );
        assert_eq!(value["balances"][0]["total"], 3.8);
    }
}
