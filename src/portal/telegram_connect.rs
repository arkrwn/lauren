use super::{Reply, data, error, settings};
use anyhow::{Context, Result, bail, ensure};
use hyper::StatusCode as Code;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

const MANAGER: &str = "LAUREN_TELEGRAM_MANAGER_TOKEN";
const LIFETIME: Duration = Duration::from_secs(300);
const API: &str = "https://api.telegram.org";

#[derive(Default)]
pub struct Connect(Mutex<State>);
#[derive(Default)]
struct State {
    attempt: Option<Attempt>,
    offset: crate::telegram_poll::Cursor,
}
struct Attempt {
    profile: String,
    nonce: String,
    alias: String,
    manager: String,
    until: Instant,
    owner: Option<i64>,
    bot_id: Option<i64>,
    last_poll: Option<Instant>,
}
impl Attempt {
    fn observe(&mut self, update: &Value) {
        if Instant::now() >= self.until || self.bot_id.is_some() {
            return;
        }
        let m = &update["message"];
        let from = m["from"]["id"].as_i64().filter(|i| *i > 0);
        if self.owner.is_none()
            && m["chat"]["type"] == "private"
            && from.is_some()
            && m["chat"]["id"].as_i64() == from
            && m["from"]["is_bot"] == false
            && m["text"].as_str() == Some(format!("/start {}", self.nonce).as_str())
        {
            self.owner = from;
            return;
        }
        let created = &update["managed_bot"];
        let creator = created["user"]["id"].as_i64();
        if self.owner.is_some()
            && creator == self.owner
            && created["user"]["is_bot"] == false
            && created["bot"]["is_bot"] == true
            && created["bot"]["username"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(&self.alias))
        {
            self.bot_id = created["bot"]["id"].as_i64().filter(|i| *i > 0);
        }
    }
    fn status(&self) -> Value {
        if self.bot_id.is_some() {
            json!({"stage":"ready","username":self.alias})
        } else if self.owner.is_some() {
            json!({"stage":"create","url":format!("https://t.me/newbot/{}/{}?name=Lauren",self.manager,self.alias)})
        } else {
            json!({"stage":"start","url":format!("https://t.me/{}?start={}",self.manager,self.nonce)})
        }
    }
}
pub(super) fn username_valid(s: &str) -> bool {
    (5..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && s.get(s.len() - 3..)
            .is_some_and(|s| s.eq_ignore_ascii_case("bot"))
}
fn token_id(s: &str) -> Option<i64> {
    let (id, secret) = s.split_once(':')?;
    if !id.bytes().all(|b| b.is_ascii_digit())
        || !(20..=128).contains(&secret.len())
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    id.parse::<i64>().ok().filter(|x| *x > 0)
}
pub fn available() -> bool {
    std::env::var(MANAGER)
        .ok()
        .map(Zeroizing::new)
        .is_some_and(|s| token_id(&s).is_some())
}
fn nonce() -> Result<String> {
    let mut bytes = [0u8; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Unable to start Telegram pairing."))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
async fn call(token: &str, method: &'static str, body: Value) -> Result<Value> {
    // Fixed origin/methods; do not use a custom transport URL or expose reqwest
    // errors that could contain the URL and its bot credential.
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(7))
        .build()
        .map_err(|_| anyhow::anyhow!("Telegram connection unavailable."))?;
    let mut resp = client
        .post(format!("{API}/bot{token}/{method}"))
        .json(&body)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Telegram connection unavailable."))?;
    ensure!(
        resp.status().is_success(),
        "Telegram manager unavailable. Check the dedicated manager token and that no other service is polling it."
    );
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("Telegram connection unavailable."))?
    {
        ensure!(
            bytes.len() + chunk.len() <= 384 * 1024,
            "Telegram manager response too large."
        );
        bytes.extend_from_slice(&chunk);
    }
    let mut envelope: Value = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Invalid Telegram manager response."))?;
    ensure!(
        envelope["ok"] == true,
        "Telegram did not accept the manager request."
    );
    Ok(envelope["result"].take())
}
impl Connect {
    pub async fn handle(&self, path: &Path, mut body: Value) -> Reply {
        match self.request(path, &mut body).await {
            Ok(v) => data(Code::OK, v),
            Err(e) if e.is::<crate::settings_store::Stale>() => error(
                Code::CONFLICT,
                "The profile changed. Reload before saving the Telegram link.",
            ),
            Err(e) => error(Code::BAD_REQUEST, &e.to_string()),
        }
    }
    async fn request(&self, path: &Path, body: &mut Value) -> Result<Value> {
        let profile = body["name"]
            .as_str()
            .filter(|n| crate::settings_store::name_valid(n))
            .context("Choose a saved profile.")?
            .to_owned();
        let action = body["action"]
            .as_str()
            .context("Choose a Telegram setup action.")?
            .to_owned();
        let mut state = self.0.try_lock().map_err(|_| {
            anyhow::anyhow!("A Telegram setup request is already running. Try again shortly.")
        })?;
        if state
            .attempt
            .as_ref()
            .is_some_and(|a| Instant::now() >= a.until)
        {
            state.attempt = None;
        }
        if action == "cancel" {
            if state.attempt.as_ref().is_some_and(|a| a.profile == profile) {
                state.attempt = None;
            }
            return Ok(json!({"stage":"idle"}));
        }
        let manager = Zeroizing::new(std::env::var(MANAGER).unwrap_or_default());
        ensure!(
            token_id(&manager).is_some(),
            "This server has no Telegram manager configured. Use the manual setup below."
        );
        if action == "begin" {
            if let Some(a) = &state.attempt {
                ensure!(
                    a.profile == profile,
                    "Another profile is connecting Telegram."
                );
                return Ok(a.status());
            }
            let (_, cfg) = crate::settings_store::snapshot(path)?;
            let p = cfg
                .profiles
                .get(&profile)
                .context("Choose a saved profile.")?;
            ensure!(
                p.telegram.is_none() && p.telegram_link.is_none(),
                "This profile already has a Telegram bot."
            );
            ensure!(
                cfg.vault.is_some(),
                "Set up the vault once before connecting Telegram."
            );
            let me = call(&manager, "getMe", json!({})).await?;
            let username = me["username"]
                .as_str()
                .filter(|s| username_valid(s))
                .context("Invalid Telegram manager identity.")?;
            ensure!(
                me["is_bot"] == true && me["id"].as_i64() == token_id(&manager),
                "Invalid Telegram manager identity."
            );
            let secret = nonce()?;
            let alias_nonce = nonce()?;
            let attempt = Attempt {
                profile,
                alias: format!("lauren_{}bot", &alias_nonce[..20]),
                manager: username.to_owned(),
                nonce: secret,
                until: Instant::now() + LIFETIME,
                owner: None,
                bot_id: None,
                last_poll: None,
            };
            let status = attempt.status();
            state.attempt = Some(attempt);
            return Ok(status);
        }
        let State { attempt, offset } = &mut *state;
        let a = attempt
            .as_mut()
            .filter(|a| a.profile == profile)
            .context("Start a new Telegram connection.")?;
        match action.as_str() {
            "poll" => {
                if a.bot_id.is_some()
                    || a.last_poll
                        .is_some_and(|last| last.elapsed() < Duration::from_secs(2))
                {
                    return Ok(a.status());
                }
                a.last_poll = Some(Instant::now());
                let mut request =
                    json!({"timeout":0,"limit":15,"allowed_updates":["message","managed_bot"]});
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|t| t.as_secs());
                let start = offset.for_poll(now);
                if start > 0 {
                    request["offset"] = json!(start);
                }
                let result = call(&manager, "getUpdates", request).await?;
                let updates = result
                    .as_array()
                    .context("Invalid Telegram manager updates.")?;
                // Do not acknowledge any part of a malformed batch.
                let mut ordered = updates
                    .iter()
                    .map(|u| {
                        let id = u["update_id"]
                            .as_i64()
                            .filter(|id| (1..i64::MAX).contains(id))
                            .context("Invalid Telegram manager update ID.")?;
                        Ok((id, u))
                    })
                    .collect::<Result<Vec<_>>>()?;
                ordered.sort_by_key(|(id, _)| *id);
                let mut next = start;
                for (id, update) in ordered {
                    if id >= next {
                        a.observe(update);
                        next = offset.advance(id, now);
                    }
                }
                Ok(a.status())
            }
            "save" => {
                let bot_id = a
                    .bot_id
                    .context("Finish creating your bot in Telegram first.")?;
                let owner_user = a.owner.context("Verify your Telegram account first.")?;
                let revision = body["revision"]
                    .as_str()
                    .context("Reload the profile.")?
                    .to_owned();
                let pass = match body["passphrase"].take() {
                    Value::String(s) if !s.is_empty() => Zeroizing::new(s),
                    Value::String(_) | Value::Null => {
                        lauren::vault::passphrase(false).map_err(|_| {
                            anyhow::anyhow!("Unlock the vault to save your connection.")
                        })?
                    }
                    _ => bail!("Invalid passphrase."),
                };
                ensure!(
                    (12..=4096).contains(&pass.len()),
                    "Unlock the vault to save your connection."
                );
                let Value::String(token) =
                    call(&manager, "getManagedBotToken", json!({"user_id":bot_id})).await?
                else {
                    bail!("Telegram did not return the new bot credential.");
                };
                let token = Zeroizing::new(token);
                ensure!(
                    token_id(&token) == Some(bot_id) && Some(bot_id) != token_id(&manager),
                    "Telegram returned a mismatched bot credential."
                );
                let username = a.alias.clone();
                let file = path.to_owned();
                let saved_username = username.clone();
                let link = lauren::config::TelegramLink {
                    username: saved_username,
                    bot_id,
                    owner_user,
                    token_env: format!("LAUREN_TELEGRAM_LINK_{bot_id}"),
                };
                tokio::task::spawn_blocking(move || {
                    settings::save_managed_telegram(&file, &revision, &profile, link, &pass, &token)
                })
                .await
                .context("Cannot save the Telegram connection.")??;
                *attempt = None;
                Ok(json!({"stage":"linked","username":username}))
            }
            _ => bail!("Unknown Telegram setup action."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn attempt() -> Attempt {
        Attempt {
            profile: "personal".into(),
            nonce: "random-challenge".into(),
            alias: "lauren_testbot".into(),
            manager: "manager_bot".into(),
            until: Instant::now() + LIFETIME,
            owner: None,
            bot_id: None,
            last_poll: None,
        }
    }
    fn start(user: i64, chat: i64, nonce: &str) -> Value {
        json!({"message":{"from":{"id":user,"is_bot":false},"chat":{"id":chat,"type":"private"},"text":format!("/start {nonce}")}})
    }
    fn created(user: i64, name: &str) -> Value {
        json!({"managed_bot":{"user":{"id":user,"is_bot":false},"bot":{"id":321,"is_bot":true,"username":name}}})
    }
    #[test]
    fn links_only_exact_private_start_then_exact_created_bot_for_that_user() {
        let mut a = attempt();
        a.observe(&created(9, "lauren_testbot"));
        a.observe(&start(9, 9, "wrong"));
        a.observe(&start(9, 8, "random-challenge"));
        assert_eq!(a.status()["stage"], "start");
        a.observe(&start(9, 9, "random-challenge"));
        assert_eq!(a.status()["stage"], "create");
        a.observe(&start(8, 8, "random-challenge"));
        a.observe(&created(8, "lauren_testbot"));
        a.observe(&created(9, "someone_else_bot"));
        assert!(a.bot_id.is_none());
        a.observe(&created(9, "lauren_testbot"));
        assert_eq!(a.bot_id, Some(321));
        assert_eq!(a.status()["stage"], "ready");
        assert!(a.status().get("url").is_none());
    }
    #[test]
    fn validates_identifiers_and_expires_a_stale_link() {
        for invalid in ["a/../bot", "a_b?bot", "1abcdefbot", "not_a_name", "é_bot"] {
            assert!(!username_valid(invalid));
        }
        assert_eq!(
            token_id("50:ABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789"),
            Some(50)
        );
        assert_eq!(token_id("50:abc/other_method"), None);
        let mut a = attempt();
        a.until = Instant::now();
        a.observe(&start(9, 9, "random-challenge"));
        assert!(a.owner.is_none());
    }
}
