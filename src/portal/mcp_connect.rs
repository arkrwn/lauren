use crate::{
    mcp_oauth::{ApprovedEndpoints, Callback, Flows, Policy},
    settings_store as store,
};
use anyhow::{Context, Result, ensure};
use lauren::{config::endpoint, vault::Vault};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    name: String,
    revision: String,
    id: String,
    endpoint: String,
    tools: Vec<String>,
}

impl Draft {
    fn validate(&self, path: &Path) -> Result<bool> {
        fn identifier(s: &str) -> bool {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        }
        ensure!(
            store::name_valid(&self.name) && identifier(&self.id),
            "Invalid MCP profile or ID."
        );
        ensure!(
            (1..=64).contains(&self.tools.len())
                && self.tools.iter().all(|tool| identifier(tool))
                && self.tools.iter().collect::<BTreeSet<_>>().len() == self.tools.len(),
            "Enter one to 64 distinct MCP tools."
        );
        let url = endpoint(&self.endpoint)?;
        ensure!(
            url.scheme() == "https" && self.endpoint.len() <= 2048,
            "Use HTTPS for OAuth MCP."
        );
        let (revision, cfg) = store::snapshot(path)?;
        if self.revision != revision {
            return Err(store::Stale.into());
        }
        let p = cfg.profiles.get(&self.name).context("Unknown profile.")?;
        if let Some(old) = p.mcp.get(&self.id) {
            ensure!(
                old.oauth_expires_unix.is_some()
                    && old.endpoint == url.as_str()
                    && old.tools == self.tools,
                "Reconnecting requires the original OAuth server URL and tool list."
            );
        } else {
            ensure!(
                p.mcp.len() < 8,
                "This profile already has eight MCP servers."
            );
        }
        Ok(cfg.vault.is_some())
    }

    fn binding(&self, session: &str) -> Result<Zeroizing<String>> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let text = serde_json::to_string(self)?;
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, session.as_bytes());
        Ok(Zeroizing::new(
            URL_SAFE_NO_PAD.encode(ring::hmac::sign(&key, text.as_bytes()).as_ref()),
        ))
    }
}

fn field<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key]
        .as_str()
        .with_context(|| format!("{key} is required."))
}

fn secret(body: &mut Value, key: &str) -> Result<Zeroizing<String>> {
    match body[key].take() {
        Value::Null => Ok(Zeroizing::new(String::new())),
        Value::String(value) => Ok(Zeroizing::new(value)),
        _ => anyhow::bail!("Invalid OAuth form."),
    }
}

pub(super) async fn handle(
    flows: &Mutex<Flows>,
    path: &Path,
    origin: &str,
    route: &str,
    session: &str,
    mut body: Value,
) -> Result<Value> {
    let raw = json!({
        "name": field(&body,"name")?, "revision": field(&body,"revision")?, "id": field(&body,"id")?,
        "endpoint": field(&body,"endpoint")?, "tools":body["tools"],
    });
    let draft: Draft = serde_json::from_value(raw).context("Invalid MCP connection details.")?;
    let vault_configured = draft.validate(path)?;
    let binding = draft.binding(session)?;
    if route.ends_with("/begin") {
        let callback_url = format!("{origin}/oauth/mcp/callback");
        let policy = Policy::new(ApprovedEndpoints {
            resource: &draft.endpoint,
            resource_metadata: field(&body, "resource_metadata")?,
            issuer: field(&body, "issuer")?,
            authorization: field(&body, "authorization")?,
            token: field(&body, "token_endpoint")?,
            redirect: &callback_url,
            client_id: field(&body, "client_id")?,
        })?;
        ensure!(
            policy.resource() == draft.endpoint,
            "OAuth resource changed."
        );
        let discovery = tokio::time::timeout(std::time::Duration::from_secs(16), policy.discover())
            .await
            .context("OAuth discovery timed out.")??;
        let scope = body["scope"].as_str().unwrap_or("");
        let authorize = flows
            .lock()
            .map_err(|_| anyhow::anyhow!("OAuth state unavailable."))?
            .begin(discovery, &binding, Some(scope))?;
        let state = authorize
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .context("OAuth state unavailable.")?;
        return Ok(
            json!({"authorize_url":authorize.as_str(),"state":state,"callback_url":callback_url,"vault_configured":vault_configured}),
        );
    }

    let state = secret(&mut body, "state")?;
    if body["cancel"] == true {
        flows
            .lock()
            .map_err(|_| anyhow::anyhow!("OAuth state unavailable."))?
            .cancel(&binding, &state);
        return Ok(json!({"cancelled":true}));
    }
    let code = secret(&mut body, "code")?;
    let passphrase = secret(&mut body, "passphrase")?;
    let confirm = secret(&mut body, "confirm")?;
    ensure!(
        (12..=4096).contains(&passphrase.len()),
        "Enter your Vault passphrase."
    );
    if vault_configured {
        let path = path.to_owned();
        let pass = passphrase.clone();
        let rev = draft.revision.clone();
        tokio::task::spawn_blocking(move || {
            let (revision, cfg) = store::snapshot(&path)?;
            if revision != rev {
                return Err(store::Stale.into());
            }
            let vault_path = cfg.vault_path(&path).context("Vault disappeared.")?;
            Vault::read(&vault_path, pass.as_bytes()).context("Could not unlock Vault.")?;
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("Could not verify Vault.")??;
    } else {
        ensure!(
            passphrase.as_str() == confirm.as_str(),
            "Confirm the new Vault passphrase."
        );
    }
    let exchange = flows
        .lock()
        .map_err(|_| anyhow::anyhow!("OAuth state unavailable."))?
        .consume(
            &binding,
            Callback {
                state: &state,
                code: &code,
                issuer: body["iss"].as_str(),
            },
        )?;
    let grant = exchange.redeem().await?;
    ensure!(grant.resource == draft.endpoint, "OAuth resource changed.");
    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .checked_add(grant.expires_in)
        .context("Invalid OAuth expiry.")?;
    let path = path.to_owned();
    let mut save = serde_json::to_value(draft)?;
    save["token"] = Value::String(grant.access_token.to_string());
    save["passphrase"] = Value::String(passphrase.to_string());
    save["confirm"] = Value::String(confirm.to_string());
    tokio::task::spawn_blocking(move || {
        super::settings::save_mcp_with_expiry(&path, &mut save, Some(expiry))
    })
    .await
    .context("Could not save MCP authorization.")??;
    Ok(json!({"saved":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_oauth_binding_uses_owner_session_profile_revision_and_entire_draft() {
        let mut draft = Draft {
            name: "personal".into(),
            revision: "first".into(),
            id: "example".into(),
            endpoint: "https://mcp.example.test/rpc".into(),
            tools: vec!["health".into()],
        };
        let bind = draft.binding("owner-session-a").unwrap();
        assert_eq!(
            bind.as_str(),
            draft.binding("owner-session-a").unwrap().as_str()
        );
        assert_ne!(
            bind.as_str(),
            draft.binding("owner-session-b").unwrap().as_str()
        );
        draft.tools.push("read".to_owned());
        assert_ne!(
            bind.as_str(),
            draft.binding("owner-session-a").unwrap().as_str()
        );
        draft.tools.pop();
        draft.revision = "second".into();
        assert_ne!(
            bind.as_str(),
            draft.binding("owner-session-a").unwrap().as_str()
        );
        draft.revision = "first".into();
        draft.name = "shared".into();
        assert_ne!(
            bind.as_str(),
            draft.binding("owner-session-a").unwrap().as_str()
        );
    }
}
