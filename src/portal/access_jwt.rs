//! Optional in-process verification of Cloudflare Access JWT assertions.
//!
//! The trusted connector already validates Access tokens. When the operator
//! also passes `--access-team` and `--access-aud`, Lauren checks every
//! `Cf-Access-Jwt-Assertion` itself: RS256 signature against the team's
//! published keys, the application audience tag, the issuer and the token
//! lifetime. Any failure is a rejection; nothing falls back to presence only.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, redirect::Policy as RedirectPolicy};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::RwLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;

const MAX_TOKEN: usize = 16384;
const MAX_CERTS_BODY: usize = 64 * 1024;
const MAX_KEYS: usize = 16;
const LEEWAY_SECS: u64 = 60;
const KEY_MAX_AGE: Duration = Duration::from_secs(60 * 60);
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const TEAM_SUFFIX: &str = ".cloudflareaccess.com";

type Key = RsaPublicKeyComponents<Vec<u8>>;

pub(super) struct Verifier {
    issuer: String,
    audience: String,
    certs: Option<reqwest::Url>,
    client: Client,
    keys: RwLock<KeySet>,
    refresh: Mutex<Option<Instant>>,
}

struct KeySet {
    keys: HashMap<String, Key>,
    fetched: Instant,
}

/// Validates `--access-team`: the bare Access team domain.
pub(super) fn team(value: &str) -> Result<String> {
    let name = value.strip_suffix(TEAM_SUFFIX).unwrap_or_default();
    ensure!(
        (1..=63).contains(&name.len())
            && !name.starts_with('-')
            && !name.ends_with('-')
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "--access-team must be the Access team domain, such as example.cloudflareaccess.com"
    );
    Ok(value.to_owned())
}

/// Validates `--access-aud`: the 64-character Access application AUD tag.
pub(super) fn audience(value: &str) -> Result<String> {
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "--access-aud must be the 64-character Application Audience (AUD) tag"
    );
    Ok(value.to_owned())
}

impl Verifier {
    /// Builds a verifier and loads the team's signing keys. Startup fails when
    /// the keys cannot be fetched, so a wrong team domain shows at once.
    pub async fn connect(team: &str, audience: &str) -> Result<Self> {
        let certs = reqwest::Url::parse(&format!("https://{team}/cdn-cgi/access/certs"))
            .context("invalid Access team domain")?;
        let client = Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(RedirectPolicy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()
            .context("Access key client unavailable")?;
        let keys = fetch(&client, &certs)
            .await
            .context("cannot load Cloudflare Access signing keys for --access-team")?;
        Ok(Self {
            issuer: format!("https://{team}"),
            audience: audience.to_owned(),
            certs: Some(certs),
            client,
            keys: RwLock::new(KeySet {
                keys,
                fetched: Instant::now(),
            }),
            refresh: Mutex::new(Some(Instant::now())),
        })
    }

    /// True only for a token signed by a current team key, issued by the
    /// team, addressed to this application and inside its lifetime.
    pub async fn verify(&self, token: &str) -> bool {
        let Some(parsed) = parse(token) else {
            return false;
        };
        if !self.claims_ok(&parsed.claims, now()) {
            return false;
        }
        let (key, stale) = self.lookup(&parsed.kid);
        let key = match key {
            Some(key) if !stale => Some(key),
            _ => {
                self.refresh().await;
                self.lookup(&parsed.kid).0
            }
        };
        key.is_some_and(|key| signature_ok(&key, &parsed))
    }

    fn lookup(&self, kid: &str) -> (Option<Key>, bool) {
        let Ok(set) = self.keys.read() else {
            return (None, true);
        };
        let key = set.keys.get(kid).map(|k| RsaPublicKeyComponents {
            n: k.n.clone(),
            e: k.e.clone(),
        });
        (key, set.fetched.elapsed() > KEY_MAX_AGE)
    }

    // One refresh at a time, at most once per interval. A failed refresh
    // keeps the previous keys; an unknown key id is still rejected.
    async fn refresh(&self) {
        let Some(certs) = &self.certs else {
            return;
        };
        let mut last = self.refresh.lock().await;
        if last.is_some_and(|at| at.elapsed() < REFRESH_INTERVAL) {
            return;
        }
        *last = Some(Instant::now());
        if let Ok(keys) = fetch(&self.client, certs).await
            && let Ok(mut set) = self.keys.write()
        {
            *set = KeySet {
                keys,
                fetched: Instant::now(),
            };
        }
    }

    fn claims_ok(&self, claims: &Claims, now: u64) -> bool {
        let audience = match &claims.aud {
            Audience::One(aud) => aud == &self.audience,
            Audience::Many(auds) => auds.iter().any(|aud| aud == &self.audience),
        };
        audience
            && claims.iss == self.issuer
            && now < claims.exp.saturating_add(LEEWAY_SECS)
            && claims.nbf.is_none_or(|nbf| nbf <= now + LEEWAY_SECS)
            && claims.iat.is_none_or(|iat| iat <= now + LEEWAY_SECS)
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    #[serde(default)]
    crit: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    aud: Audience,
    iss: String,
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    #[serde(default)]
    iat: Option<u64>,
}

struct Parsed<'a> {
    kid: String,
    signed: &'a [u8],
    signature: Vec<u8>,
    claims: Claims,
}

fn parse(token: &str) -> Option<Parsed<'_>> {
    if token.len() > MAX_TOKEN {
        return None;
    }
    let mut parts = token.split('.');
    let (header, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let header: Header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    if header.alg != "RS256"
        || header.crit.is_some()
        || header.kid.is_empty()
        || header.kid.len() > 128
    {
        return None;
    }
    let claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    Some(Parsed {
        kid: header.kid,
        signed: &token.as_bytes()[..token.len() - signature.len() - 1],
        signature: URL_SAFE_NO_PAD.decode(signature).ok()?,
        claims,
    })
}

fn signature_ok(key: &Key, parsed: &Parsed<'_>) -> bool {
    key.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        parsed.signed,
        &parsed.signature,
    )
    .is_ok()
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default, rename = "use")]
    usage: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
}

fn keys_from(body: &[u8]) -> Result<HashMap<String, Key>> {
    let jwks: Jwks = serde_json::from_slice(body).context("Access keys are not valid JSON")?;
    let mut keys = HashMap::new();
    for jwk in jwks.keys.into_iter().take(MAX_KEYS) {
        let (Some(kid), Some(n), Some(e)) = (jwk.kid, jwk.n, jwk.e) else {
            continue;
        };
        if jwk.kty != "RSA"
            || jwk.alg.as_deref().is_some_and(|alg| alg != "RS256")
            || jwk.usage.as_deref().is_some_and(|usage| usage != "sig")
            || kid.is_empty()
            || kid.len() > 128
        {
            continue;
        }
        let (Ok(n), Ok(e)) = (URL_SAFE_NO_PAD.decode(n), URL_SAFE_NO_PAD.decode(e)) else {
            continue;
        };
        keys.insert(kid, RsaPublicKeyComponents { n, e });
    }
    ensure!(!keys.is_empty(), "Access published no usable RS256 keys");
    Ok(keys)
}

async fn fetch(client: &Client, certs: &reqwest::Url) -> Result<HashMap<String, Key>> {
    let mut response = client.get(certs.clone()).send().await?;
    if !response.status().is_success() {
        bail!("Access key endpoint returned {}", response.status());
    }
    ensure!(
        response
            .content_length()
            .is_none_or(|len| len <= MAX_CERTS_BODY as u64),
        "Access key response is too large"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= MAX_CERTS_BODY,
            "Access key response is too large"
        );
        body.extend_from_slice(&chunk);
    }
    keys_from(&body)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{RSA_PKCS1_SHA256, RsaKeyPair},
    };
    use serde_json::json;

    // Synthetic 2048-bit RSA key generated for these tests only.
    const FIXTURE: &[u8] = include_bytes!("testdata/access-jwt-synthetic-rsa.pk8");
    const TEAM: &str = "example.cloudflareaccess.com";
    const AUD: &str = "4714c1358e65fe4b408ad6d432a5f878f08194bdb4752441fd56faefa9b2b6f2";
    const KID: &str = "fixture-key";

    fn pair() -> RsaKeyPair {
        RsaKeyPair::from_pkcs8(FIXTURE).unwrap()
    }

    fn public(pair: &RsaKeyPair) -> Key {
        RsaPublicKeyComponents::<Vec<u8>>::from(pair.public())
    }

    fn verifier(keys: HashMap<String, Key>) -> Verifier {
        Verifier {
            issuer: format!("https://{TEAM}"),
            audience: AUD.to_owned(),
            certs: None,
            client: Client::new(),
            keys: RwLock::new(KeySet {
                keys,
                fetched: Instant::now(),
            }),
            refresh: Mutex::new(None),
        }
    }

    fn sign(header: serde_json::Value, claims: serde_json::Value) -> String {
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let pair = pair();
        let mut signature = vec![0; pair.public().modulus_len()];
        pair.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            input.as_bytes(),
            &mut signature,
        )
        .unwrap();
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    fn header() -> serde_json::Value {
        json!({"alg": "RS256", "kid": KID, "typ": "JWT"})
    }

    fn claims() -> serde_json::Value {
        let now = now();
        json!({
            "aud": [AUD],
            "iss": format!("https://{TEAM}"),
            "email": "owner@example.com",
            "iat": now,
            "nbf": now,
            "exp": now + 600,
            "sub": "fixture",
        })
    }

    fn keys() -> HashMap<String, Key> {
        HashMap::from([(KID.to_owned(), public(&pair()))])
    }

    fn with(mut value: serde_json::Value, key: &str, set: serde_json::Value) -> serde_json::Value {
        value[key] = set;
        value
    }

    #[tokio::test]
    async fn accepts_a_valid_team_token() {
        let v = verifier(keys());
        assert!(v.verify(&sign(header(), claims())).await);
        let single = with(claims(), "aud", json!(AUD));
        assert!(v.verify(&sign(header(), single)).await);
    }

    #[tokio::test]
    async fn rejects_wrong_audience_issuer_and_lifetime() {
        let v = verifier(keys());
        let now = now();
        for claims in [
            with(claims(), "aud", json!(["0".repeat(64)])),
            with(claims(), "aud", json!([])),
            with(claims(), "iss", json!("https://other.cloudflareaccess.com")),
            with(claims(), "exp", json!(now - 120)),
            with(claims(), "nbf", json!(now + 600)),
            with(claims(), "iat", json!(now + 600)),
        ] {
            assert!(!v.verify(&sign(header(), claims)).await);
        }
        let mut missing = claims();
        missing.as_object_mut().unwrap().remove("exp");
        assert!(!v.verify(&sign(header(), missing)).await);
    }

    #[tokio::test]
    async fn rejects_bad_signatures_algorithms_and_unknown_keys() {
        let v = verifier(keys());
        let token = sign(header(), claims());
        let (body, _) = token.rsplit_once('.').unwrap();
        let other = sign(header(), with(claims(), "sub", json!("someone else")));
        let (_, foreign) = other.rsplit_once('.').unwrap();
        assert!(!v.verify(&format!("{body}.{foreign}")).await);
        assert!(!v.verify(&format!("{body}.")).await);
        assert!(!v.verify(&format!("{token}.extra")).await);
        assert!(
            !v.verify(&sign(with(header(), "kid", json!("rotated")), claims()))
                .await
        );
        assert!(
            !v.verify(&sign(with(header(), "crit", json!(["exp"])), claims()))
                .await
        );
        for alg in ["none", "HS256", "RS512", "PS256"] {
            assert!(
                !v.verify(&sign(with(header(), "alg", json!(alg)), claims()))
                    .await
            );
        }
        let unsigned = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode(json!({"alg": "none", "kid": KID}).to_string()),
            URL_SAFE_NO_PAD.encode(claims().to_string())
        );
        assert!(!v.verify(&unsigned).await);
        assert!(!verifier(HashMap::new()).verify(&token).await);
        assert!(!v.verify(&"a".repeat(MAX_TOKEN + 1)).await);
    }

    #[test]
    fn loads_only_usable_rs256_keys() {
        let key = public(&pair());
        let entry = |extra: serde_json::Value| {
            let mut jwk = json!({
                "kty": "RSA",
                "kid": KID,
                "alg": "RS256",
                "use": "sig",
                "n": URL_SAFE_NO_PAD.encode(&key.n),
                "e": URL_SAFE_NO_PAD.encode(&key.e),
            });
            for (k, v) in extra.as_object().unwrap() {
                jwk[k] = v.clone();
            }
            jwk
        };
        let body = json!({"keys": [
            entry(json!({})),
            entry(json!({"kid": "ec", "kty": "EC"})),
            entry(json!({"kid": "enc", "use": "enc"})),
            entry(json!({"kid": "ps", "alg": "PS256"})),
            entry(json!({"kid": "bad", "n": "%%%"})),
        ]});
        let keys = keys_from(body.to_string().as_bytes()).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[KID].n, key.n);
        assert!(keys_from(br#"{"keys": []}"#).is_err());
        assert!(keys_from(b"not json").is_err());
    }

    #[test]
    fn validates_team_and_audience_flags() {
        assert!(team(TEAM).is_ok());
        for bad in [
            "",
            "cloudflareaccess.com",
            ".cloudflareaccess.com",
            "https://example.cloudflareaccess.com",
            "Example.cloudflareaccess.com",
            "a.b.cloudflareaccess.com",
            "-x.cloudflareaccess.com",
            "example.cloudflareaccess.com.evil.test",
            "example.com",
        ] {
            assert!(team(bad).is_err(), "{bad}");
        }
        assert!(audience(AUD).is_ok());
        for bad in ["", &AUD[1..], &AUD.to_uppercase(), &format!("{AUD}0")] {
            assert!(audience(bad).is_err(), "{bad}");
        }
    }
}
