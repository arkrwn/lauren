//! List models for the saved route without making an inference request.
use crate::settings_store as store;
use anyhow::{Context, Result, ensure};
use lauren::{
    config::{Provider, secret},
    provider,
    vault::Vault,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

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
    let key = match profile.api_key_env.as_deref() {
        Some(reference) => {
            let value = if let Some(storage) = cfg.vault_path(path) {
                ensure!(
                    !passphrase.is_empty(),
                    "Enter your vault passphrase to list models."
                );
                let vault = Vault::read(&storage, passphrase.as_bytes())
                    .context("Cannot unlock the vault.")?;
                Zeroizing::new(
                    vault
                        .get(&request.name, reference)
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
    Ok(Route { provider, key })
}

pub async fn list(path: PathBuf, request: Lookup) -> Result<Vec<String>> {
    let route = tokio::task::spawn_blocking(move || resolve(&path, request)).await??;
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
