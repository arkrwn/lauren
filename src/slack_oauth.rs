//! Building blocks for optional distributed Slack installs. Nothing here opens
//! a callback, receives events, changes a profile, or authorizes a channel.
use crate::config::profile_name_valid;
use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Deserializer, de::IgnoredAny};
use std::{
    collections::{HashMap, hash_map::Entry},
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

const AUTHORIZE: &str = "https://slack.com/oauth/v2/authorize";
const EXCHANGE: &str = "https://slack.com/api/oauth.v2.access";
const CALLBACK: &str = "/slack/oauth/callback";
const BOT_SCOPES: [&str; 3] = ["app_mentions:read", "chat:write", "im:history"];
const TTL: u64 = 300;
const MAX_PENDING: usize = 32;
const MAX_RESPONSE: usize = 16 * 1024;

/// An ephemeral, bounded state store for one operator-configured Slack app.
/// The portal must supply its authenticated owner/session binding. Restarting
/// the process intentionally invalidates every outstanding authorization.
pub struct SlackOAuth {
    client_id: String,
    app_id: String,
    redirect: Url,
    pending: HashMap<[u8; 32], Attempt>,
}

struct Attempt {
    owner: [u8; 32],
    profile: String,
    started: u64,
    expires: u64,
}

/// A single verified callback. Cannot be cloned or logged via Debug.
pub struct AuthorizedCode {
    attempt: Attempt,
    client_id: String,
    app_id: String,
    redirect: Url,
    code: Zeroizing<String>,
}

/// Workspace and bot reported by Slack. The credential is not accessible until
/// the same owner explicitly picks this exact workspace for the same profile.
pub struct PendingInstall {
    attempt: Attempt,
    app_id: String,
    team_id: String,
    bot_user_id: String,
    bot_token: Secret,
}

/// Credential handoff to a future vault writer. This is not an enabled route.
pub struct BoundInstall {
    pub profile: String,
    pub app_id: String,
    pub team_id: String,
    pub bot_user_id: String,
    pub bot_token: Zeroizing<String>,
}

struct Secret(Zeroizing<String>);

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(de).map(|value| Self(Zeroizing::new(value)))
    }
}

#[derive(Deserialize)]
struct Team {
    id: String,
}

#[derive(Deserialize)]
struct AuthedUser {
    access_token: Option<Secret>,
    refresh_token: Option<Secret>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    ok: bool,
    app_id: String,
    team: Team,
    bot_user_id: String,
    token_type: String,
    scope: String,
    access_token: Secret,
    is_enterprise_install: bool,
    enterprise: Option<IgnoredAny>,
    incoming_webhook: Option<IgnoredAny>,
    refresh_token: Option<Secret>,
    expires_in: Option<IgnoredAny>,
    authed_user: Option<AuthedUser>,
}

fn fingerprint(value: &str) -> [u8; 32] {
    digest(&SHA256, value.as_bytes())
        .as_ref()
        .try_into()
        .unwrap()
}

fn id(value: &str, prefix: char) -> bool {
    value.len() >= 2
        && value.len() <= 32
        && value.strip_prefix(prefix).is_some_and(|suffix| {
            suffix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

fn opaque_ascii(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn owner_binding(owner: &str, profile: &str) -> Result<[u8; 32]> {
    ensure!(
        (16..=512).contains(&owner.len()) && profile_name_valid(profile),
        "Invalid Slack install owner or profile."
    );
    Ok(fingerprint(owner))
}

impl Attempt {
    fn current(&self, now: u64) -> bool {
        (self.started..self.expires).contains(&now)
    }

    fn matches(&self, owner: &str, profile: &str, now: u64) -> Result<bool> {
        Ok(self.current(now)
            && self.profile == profile
            && self.owner == owner_binding(owner, profile)?)
    }
}

impl SlackOAuth {
    /// `callback_origin` is the separate ingress from trusted operator configuration, never
    /// from a request, a forwarded header, or the Slack callback parameters.
    pub fn new(callback_origin: &str, client_id: &str, app_id: &str) -> Result<Self> {
        fn numeric(value: &str) -> bool {
            (1..=24).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
        }
        ensure!(
            client_id
                .split_once('.')
                .is_some_and(|(a, b)| numeric(a) && numeric(b))
                && id(app_id, 'A'),
            "Invalid Slack application identity."
        );
        let mut redirect =
            Url::parse(callback_origin).map_err(|_| anyhow!("Invalid Slack callback origin."))?;
        ensure!(
            callback_origin
                .strip_prefix("https://")
                .is_some_and(|rest| {
                    let authority = rest.strip_suffix('/').unwrap_or(rest);
                    !authority.is_empty()
                        && authority
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
                })
                && redirect.scheme() == "https"
                && redirect.domain().is_some_and(|host| host.contains('.'))
                && redirect.username().is_empty()
                && redirect.password().is_none()
                && redirect.path() == "/"
                && redirect.query().is_none()
                && redirect.fragment().is_none(),
            "Slack callback requires a trusted HTTPS callback origin."
        );
        redirect.set_path(CALLBACK);
        Ok(Self {
            client_id: client_id.to_owned(),
            app_id: app_id.to_owned(),
            redirect,
            pending: HashMap::new(),
        })
    }

    /// After existing portal ownership verification, create the Slack consent link.
    /// Treat the returned URL as ephemeral; never persist or log it.
    pub fn begin(&mut self, owner: &str, profile: &str, now: u64) -> Result<Url> {
        let owner = owner_binding(owner, profile)?;
        self.pending.retain(|_, attempt| attempt.current(now));
        ensure!(
            self.pending.len() < MAX_PENDING,
            "Too many pending Slack installs."
        );
        let expires = now
            .checked_add(TTL)
            .ok_or_else(|| anyhow!("Invalid Slack install clock."))?;
        let mut nonce = Zeroizing::new([0u8; 32]);
        SystemRandom::new()
            .fill(nonce.as_mut())
            .map_err(|_| anyhow!("Could not start Slack installation."))?;
        let state = Zeroizing::new(URL_SAFE_NO_PAD.encode(nonce.as_ref()));
        let Entry::Vacant(slot) = self.pending.entry(fingerprint(&state)) else {
            return Err(anyhow!("Could not start Slack installation."));
        };
        slot.insert(Attempt {
            owner,
            profile: profile.to_owned(),
            started: now,
            expires,
        });
        let mut url = Url::parse(AUTHORIZE)?;
        url.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("scope", &BOT_SCOPES.join(","))
            .append_pair("redirect_uri", self.redirect.as_str())
            .append_pair("state", &state);
        Ok(url)
    }

    /// Consume the callback state once, only for the exact owner and profile.
    /// This never fetches a token or uses untrusted callback URL parameters.
    pub fn consume(
        &mut self,
        owner: &str,
        profile: &str,
        state: &str,
        code: &str,
        now: u64,
    ) -> Result<AuthorizedCode> {
        ensure!(
            state.len() == 43
                && state
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                && opaque_ascii(code, 512),
            "Invalid Slack authorization callback."
        );
        let key = fingerprint(state);
        let attempt = self
            .pending
            .get(&key)
            .ok_or_else(|| anyhow!("Slack authorization expired or does not match."))?;
        ensure!(
            attempt.matches(owner, profile, now)?,
            "Slack authorization expired or does not match."
        );
        Ok(AuthorizedCode {
            attempt: self
                .pending
                .remove(&key)
                .expect("checked while exclusively borrowed"),
            client_id: self.client_id.clone(),
            app_id: self.app_id.clone(),
            redirect: self.redirect.clone(),
            code: Zeroizing::new(code.to_owned()),
        })
    }
}

impl AuthorizedCode {
    /// Exchange only with Slack's fixed HTTPS endpoint. An eventual caller must
    /// supply an operator-held secret, never one read from a profile or browser.
    pub async fn exchange(self, client_secret: &str, now: u64) -> Result<PendingInstall> {
        ensure!(
            self.attempt.current(now) && opaque_ascii(client_secret, 256),
            "Slack installation is no longer authorized."
        );
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| anyhow!("Could not prepare the Slack exchange."))?;
        let request = self.exchange_request(&client, client_secret)?;
        let mut response = client
            .execute(request)
            .await
            .map_err(|_| anyhow!("Slack exchange was unavailable."))?;
        ensure!(
            response.status().is_success(),
            "Slack rejected the authorization exchange."
        );
        let mut raw = Zeroizing::new(Vec::new());
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("Slack exchange was interrupted."))?
        {
            ensure!(
                chunk.len() <= MAX_RESPONSE - raw.len(),
                "Slack installation response was too large."
            );
            raw.extend_from_slice(&chunk);
            // The retained copy is zeroized; shared HTTP-library buffers cannot
            // always be erased in place and must never be logged.
            if let Ok(mut bytes) = chunk.try_into_mut() {
                bytes.as_mut().zeroize();
            }
        }
        self.validate_exchange(&raw)
    }

    fn exchange_request(&self, client: &reqwest::Client, secret: &str) -> Result<reqwest::Request> {
        client
            .post(EXCHANGE)
            .basic_auth(&self.client_id, Some(secret))
            .form(&[
                ("code", self.code.as_str()),
                ("redirect_uri", self.redirect.as_str()),
            ])
            .build()
            .map_err(|_| anyhow!("Could not prepare the Slack exchange."))
    }

    fn validate_exchange(self, body: &[u8]) -> Result<PendingInstall> {
        ensure!(
            body.len() <= MAX_RESPONSE,
            "Slack installation response was too large."
        );
        let install: TokenResponse = serde_json::from_slice(body)
            .map_err(|_| anyhow!("Slack did not return a supported bot installation."))?;
        let mut scopes: Vec<_> = install.scope.split(',').collect();
        scopes.sort_unstable();
        let no_user_token = install.authed_user.as_ref().is_none_or(|user| {
            user.access_token.is_none()
                && user.refresh_token.is_none()
                && user.scope.as_deref().unwrap_or("").is_empty()
        });
        ensure!(
            install.ok
                && install.app_id == self.app_id
                && !install.is_enterprise_install
                && install.enterprise.is_none()
                && id(&install.team.id, 'T')
                && id(&install.bot_user_id, 'U')
                && install.token_type == "bot"
                && scopes == BOT_SCOPES
                && install.access_token.0.starts_with("xoxb-")
                && install.access_token.0.len() > 5
                && opaque_ascii(&install.access_token.0, 512)
                && install.refresh_token.is_none()
                && install.expires_in.is_none()
                && install.incoming_webhook.is_none()
                && no_user_token,
            "Slack installation has an unexpected identity or permissions."
        );
        Ok(PendingInstall {
            attempt: self.attempt,
            app_id: self.app_id,
            team_id: install.team.id,
            bot_user_id: install.bot_user_id,
            bot_token: install.access_token,
        })
    }
}

impl PendingInstall {
    pub fn workspace_id(&self) -> &str {
        &self.team_id
    }

    /// Explicit confirmation of the precise workspace; no permission is implied
    /// for members, channels, Slack Connect, or automation.
    pub fn confirm(
        self,
        owner: &str,
        profile: &str,
        team_id: &str,
        now: u64,
    ) -> Result<BoundInstall> {
        ensure!(
            self.attempt.matches(owner, profile, now)? && self.team_id == team_id,
            "Slack workspace confirmation does not match the pending installation."
        );
        Ok(BoundInstall {
            profile: self.attempt.profile,
            app_id: self.app_id,
            team_id: self.team_id,
            bot_user_id: self.bot_user_id,
            bot_token: self.bot_token.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const OWNER: &str = "opaque-authorized-owner-session";
    const OTHER_OWNER: &str = "different-authorized-session";
    const PROFILE: &str = "personal";
    const ORIGIN: &str = "https://slack-connect.example.test";
    const BOT_TOKEN: &str = "xoxb-synthetic-install-fixture";

    fn oauth() -> SlackOAuth {
        SlackOAuth::new(ORIGIN, "1234.5678", "A123").unwrap()
    }

    fn consent(oauth: &mut SlackOAuth, now: u64) -> Zeroizing<String> {
        let url = oauth.begin(OWNER, PROFILE, now).unwrap();
        url.query_pairs()
            .find(|(name, _)| name == "state")
            .map(|(_, value)| Zeroizing::new(value.into_owned()))
            .unwrap()
    }

    fn authorized() -> AuthorizedCode {
        let mut oauth = oauth();
        let state = consent(&mut oauth, 100);
        oauth
            .consume(OWNER, PROFILE, &state, "synthetic.code", 110)
            .unwrap()
    }

    fn installed() -> Value {
        json!({
            "ok":true, "app_id":"A123", "team":{"id":"TAB1","name":"Fixture team"},
            "bot_user_id":"UBOT1", "token_type":"bot", "scope":"im:history,chat:write,app_mentions:read",
            "is_enterprise_install":false, "enterprise":null,
            "authed_user":{"id":"UADMIN"}, "access_token":BOT_TOKEN
        })
    }

    #[test]
    fn authorization_has_fixed_destinations_and_minimal_bot_only_permissions() {
        let mut oauth = oauth();
        let url = oauth.begin(OWNER, PROFILE, 100).unwrap();
        assert_eq!(url.host_str(), Some("slack.com"));
        assert_eq!(url.path(), "/oauth/v2/authorize");
        let params: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params.len(), 4);
        assert_eq!(params["client_id"], "1234.5678");
        assert_eq!(params["scope"], BOT_SCOPES.join(","));
        assert_eq!(
            params["redirect_uri"],
            format!("{ORIGIN}/slack/oauth/callback")
        );
        assert!(!url.to_string().contains(OWNER));
        assert_eq!(
            URL_SAFE_NO_PAD
                .decode(params["state"].as_bytes())
                .unwrap()
                .len(),
            32
        );
        for invalid in [
            "http://slack-connect.example.test",
            "https://user@slack-connect.example.test",
            "https://@slack-connect.example.test",
            "https://slack-connect.example.test/not-a-root",
            "https://slack-connect.example.test/not-a-root/..",
            "https://slack-connect.example.test?next=elsewhere",
            "https://slack-connect.example.test/#fragment",
            "https:///slack-connect.example.test",
            "https://127.0.0.1",
        ] {
            assert!(
                SlackOAuth::new(invalid, "1234.5678", "A123").is_err(),
                "{invalid}"
            );
        }
        assert!(SlackOAuth::new(ORIGIN, "pk.invalid", "A123").is_err());
        assert!(SlackOAuth::new(ORIGIN, "1234.5678", "T123").is_err());
    }

    #[test]
    fn state_is_single_use_exact_owner_exact_profile_and_expiring() {
        let mut oauth = oauth();
        let state = consent(&mut oauth, 100);
        assert!(
            oauth
                .consume(OTHER_OWNER, PROFILE, &state, "code1", 110)
                .is_err()
        );
        assert!(oauth.consume(OWNER, "work", &state, "code1", 110).is_err());
        assert!(
            oauth
                .consume(OWNER, "Personal", &state, "code1", 110)
                .is_err()
        );
        assert!(
            oauth
                .consume(OWNER, PROFILE, &state, "bad code", 110)
                .is_err()
        );
        assert!(oauth.consume(OWNER, PROFILE, &state, "code1", 99).is_err());
        assert!(oauth.consume(OWNER, PROFILE, &state, "code1", 399).is_ok());
        assert!(oauth.consume(OWNER, PROFILE, &state, "code1", 399).is_err());
        let expired = consent(&mut oauth, 500);
        assert!(
            oauth
                .consume(OWNER, PROFILE, &expired, "code1", 800)
                .is_err()
        );
        assert!(
            self::oauth()
                .consume(OWNER, PROFILE, &expired, "code1", 550)
                .is_err()
        );
    }

    #[test]
    fn pending_count_is_bounded_and_expired_attempts_free_capacity() {
        let mut oauth = oauth();
        for _ in 0..MAX_PENDING {
            oauth.begin(OWNER, PROFILE, 100).unwrap();
        }
        assert!(oauth.begin(OWNER, PROFILE, 399).is_err());
        assert!(oauth.begin(OWNER, PROFILE, 400).is_ok());
        assert_eq!(oauth.pending.len(), 1);
    }

    #[test]
    fn outgoing_exchange_is_pinned_and_uses_the_same_registered_callback() {
        let auth = authorized();
        let req = auth
            .exchange_request(&reqwest::Client::new(), "fixture-only-secret")
            .unwrap();
        assert_eq!(req.method(), reqwest::Method::POST);
        assert_eq!(req.url().as_str(), EXCHANGE);
        let basic = &req.headers()[reqwest::header::AUTHORIZATION];
        assert!(basic.is_sensitive());
        let raw = req.body().unwrap().as_bytes().unwrap();
        let mut params = Url::parse("https://example.test/").unwrap();
        params.set_query(Some(std::str::from_utf8(raw).unwrap()));
        let params: HashMap<_, _> = params.query_pairs().collect();
        assert_eq!(params.len(), 2);
        assert_eq!(params["code"], "synthetic.code");
        assert_eq!(
            params["redirect_uri"],
            format!("{ORIGIN}/slack/oauth/callback")
        );
        assert!(!String::from_utf8_lossy(raw).contains("fixture-only-secret"));
    }

    #[test]
    fn only_the_same_owner_can_confirm_the_exact_reported_workspace() {
        let bytes = serde_json::to_vec(&installed()).unwrap();
        for (owner, profile, workspace, now) in [
            (OTHER_OWNER, PROFILE, "TAB1", 120),
            (OWNER, "work", "TAB1", 120),
            (OWNER, PROFILE, "TOTHER", 120),
            (OWNER, PROFILE, "TAB1", 400),
        ] {
            let pending = authorized().validate_exchange(&bytes).unwrap();
            assert_eq!(pending.workspace_id(), "TAB1");
            assert!(pending.confirm(owner, profile, workspace, now).is_err());
        }
        let bound = authorized()
            .validate_exchange(&bytes)
            .unwrap()
            .confirm(OWNER, PROFILE, "TAB1", 120)
            .unwrap();
        assert_eq!(bound.profile, PROFILE);
        assert_eq!(bound.app_id, "A123");
        assert_eq!(bound.team_id, "TAB1");
        assert_eq!(bound.bot_user_id, "UBOT1");
        assert_eq!(bound.bot_token.as_str(), BOT_TOKEN);
    }

    #[test]
    fn wrong_identity_or_unrequested_grants_never_yield_a_connection() {
        for (field, replacement) in [
            ("ok", json!(false)),
            ("app_id", json!("A999")),
            ("team", json!({"id":"E123"})),
            ("is_enterprise_install", json!(true)),
            ("enterprise", json!({"id":"E123"})),
            ("token_type", json!("user")),
            ("access_token", json!("xoxp-synthetic")),
            ("bot_user_id", json!("B123")),
            (
                "scope",
                json!("app_mentions:read,chat:write,im:history,channels:join"),
            ),
            ("scope", json!("chat:write")),
            ("incoming_webhook", json!({"url":"https://example.test/"})),
            ("refresh_token", json!("rotating-fixture")),
            ("expires_in", json!(3600)),
            ("authed_user", json!({"access_token":"xoxp-synthetic"})),
            ("authed_user", json!({"scope":"channels:read"})),
        ] {
            let mut value = installed();
            value[field] = replacement;
            let result = authorized().validate_exchange(&serde_json::to_vec(&value).unwrap());
            assert!(result.is_err(), "{field}");
            assert!(!result.err().unwrap().to_string().contains(BOT_TOKEN));
        }
        assert!(
            authorized()
                .validate_exchange(&vec![0; MAX_RESPONSE + 1])
                .is_err()
        );
        assert!(authorized().validate_exchange(b"not JSON").is_err());
    }
}
