//! Bounded OAuth authorization-code support for owner-approved HTTPS MCP servers.
//! The caller authenticates the owner, checks Vault write authorization, and
//! binds each attempt to that session, profile, server name and current config
//! revision. Never place this binding in a browser URL or request body.

use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url, redirect::Policy as RedirectPolicy};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    net::IpAddr,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_URL: usize = 2048;
const MAX_BODY: usize = 64 * 1024;
pub(crate) const MAX_FLOWS: usize = 16;
pub(crate) const ATTEMPT_LIFETIME: Duration = Duration::from_secs(300);

/// All endpoints come from owner-approved configuration, not from an
/// untrusted metadata document. Metadata must subsequently confirm them.
pub(crate) struct ApprovedEndpoints<'a> {
    pub resource: &'a str,
    pub resource_metadata: &'a str,
    pub issuer: &'a str,
    pub authorization: &'a str,
    pub token: &'a str,
    pub redirect: &'a str,
    pub client_id: &'a str,
}

#[derive(Clone)]
pub(crate) struct Policy {
    resource: String,
    resource_metadata: Url,
    issuer: String,
    issuer_url: Url,
    authorization: Url,
    token: Url,
    redirect: Url,
    client_id: String,
}

#[derive(Deserialize)]
struct ResourceMetadata {
    resource: String,
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Deserialize)]
struct IssuerMetadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

pub(crate) struct Discovery {
    policy: Policy,
    offered_scope: String,
    requires_issuer: bool,
}

fn https_endpoint(raw: &str) -> Result<Url> {
    ensure!(
        !raw.is_empty() && raw.len() <= MAX_URL && raw.bytes().all(|b| b.is_ascii_graphic()),
        "Invalid OAuth endpoint."
    );
    let parsed = Url::parse(raw).map_err(|_| anyhow::anyhow!("Invalid OAuth endpoint."))?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.domain().is_some_and(|d| d.contains('.')
                && !d.ends_with('.')
                && !d.ends_with(".localhost")
                && !d.ends_with(".local"))
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "OAuth endpoints must be approved HTTPS domain URLs without credentials, query or fragment."
    );
    Ok(parsed)
}

impl Policy {
    /// This deliberately supports preregistered *public* clients only. For
    /// separate issuer and resource origins, the operator must approve both.
    pub(crate) fn new(p: ApprovedEndpoints<'_>) -> Result<Self> {
        let resource = https_endpoint(p.resource)?;
        let resource_metadata = https_endpoint(p.resource_metadata)?;
        let issuer_url = https_endpoint(p.issuer)?;
        let authorization = https_endpoint(p.authorization)?;
        let token = https_endpoint(p.token)?;
        let redirect = https_endpoint(p.redirect)?;
        ensure!(
            resource.origin() == resource_metadata.origin()
                && issuer_url.origin() == authorization.origin()
                && issuer_url.origin() == token.origin(),
            "OAuth metadata and credentials must stay on their approved origins."
        );
        ensure!(
            redirect.path() == "/oauth/mcp/callback",
            "Invalid Lauren OAuth callback URL."
        );
        ensure!(
            !p.client_id.is_empty()
                && p.client_id.len() <= 512
                && p.client_id.bytes().all(|c| c.is_ascii_graphic()),
            "Enter a preregistered public OAuth client ID."
        );
        Ok(Self {
            resource: p.resource.into(),
            resource_metadata,
            issuer: p.issuer.into(),
            issuer_url,
            authorization,
            token,
            redirect,
            client_id: p.client_id.into(),
        })
    }

    pub(crate) fn resource(&self) -> &str {
        &self.resource
    }

    /// Returns only derived OAuth 2.0 or OIDC metadata URLs under the
    /// expressly approved issuer origin. Fallback only on 404/410.
    fn issuer_metadata_urls(&self) -> Vec<Url> {
        let path = if self.issuer_url.path() == "/" {
            ""
        } else {
            self.issuer_url.path()
        };
        let paths = [
            format!("/.well-known/oauth-authorization-server{path}"),
            format!("/.well-known/openid-configuration{path}"),
            format!("{path}/.well-known/openid-configuration"),
        ];
        paths
            .into_iter()
            .take(if path.is_empty() { 2 } else { 3 })
            .map(|p| {
                let mut url = self.issuer_url.clone();
                url.set_path(&p);
                url
            })
            .collect()
    }

    pub(crate) async fn discover(&self) -> Result<Discovery> {
        let resource: ResourceMetadata = get_metadata(&self.resource_metadata)
            .await?
            .context("The approved MCP resource metadata is unavailable.")?;
        for endpoint in self.issuer_metadata_urls() {
            if let Some(issuer) = get_metadata(&endpoint).await? {
                return self.validate_metadata(&resource, &issuer);
            }
        }
        anyhow::bail!("The approved OAuth issuer metadata is unavailable.")
    }

    fn validate_metadata(
        &self,
        resource: &ResourceMetadata,
        issuer: &IssuerMetadata,
    ) -> Result<Discovery> {
        ensure!(
            resource.resource == self.resource
                && !resource.authorization_servers.is_empty()
                && resource.authorization_servers.len() <= 32
                && resource
                    .authorization_servers
                    .iter()
                    .any(|s| s == &self.issuer)
                && issuer.issuer == self.issuer,
            "OAuth metadata does not match the approved resource and issuer."
        );
        ensure!(
            issuer.authorization_endpoint == self.authorization.as_str()
                && issuer.token_endpoint == self.token.as_str(),
            "OAuth metadata changed the approved authorization or token endpoint."
        );
        ensure!(
            issuer
                .code_challenge_methods_supported
                .iter()
                .any(|c| c == "S256"),
            "The OAuth server must support PKCE S256."
        );
        ensure!(
            issuer
                .token_endpoint_auth_methods_supported
                .as_ref()
                .is_none_or(|methods| methods.iter().any(|m| m == "none")),
            "This connection requires a preregistered public OAuth client."
        );
        ensure!(
            resource.scopes_supported.len() <= 64,
            "Too many OAuth scopes."
        );
        let offered_scope = resource.scopes_supported.join(" ");
        validate_scope(&offered_scope)?;
        Ok(Discovery {
            policy: self.clone(),
            offered_scope,
            requires_issuer: issuer.authorization_response_iss_parameter_supported,
        })
    }
}

fn public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v) => !matches!(
            v.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0 | 168, ..]
                | [192, 88, 99, _]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
                && a != 0x2002
                && a != 0x3fff
        }
    }
}

/// Use this for authenticated requests to the exact resource after verifying
/// that it matches the resource stored with the OAuth grant. It does not
/// carry defaults or secrets and cannot follow redirects.
pub(crate) async fn resource_client(resource: &str) -> Result<Client> {
    pinned_client(&https_endpoint(resource)?).await
}

async fn pinned_client(url: &Url) -> Result<Client> {
    let domain = url
        .domain()
        .context("OAuth endpoint must use a host name.")?;
    let port = url.port_or_known_default().context("Invalid OAuth port.")?;
    let addresses = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((domain, port)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("OAuth host lookup timed out."))?
    .map_err(|_| anyhow::anyhow!("OAuth host lookup failed."))?
    .take(17)
    .collect::<Vec<_>>();
    ensure!(
        (1..=16).contains(&addresses.len()) && addresses.iter().all(|a| public_address(a.ip())),
        "OAuth discovery and token exchange require public HTTPS addresses."
    );
    Client::builder()
        .no_proxy()
        .redirect(RedirectPolicy::none())
        .resolve_to_addrs(domain, &addresses)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| anyhow::anyhow!("OAuth HTTPS client unavailable."))
}

async fn decode<T: DeserializeOwned>(mut response: reqwest::Response) -> Result<T> {
    ensure!(
        response.status().is_success(),
        "OAuth endpoint rejected the request."
    );
    let mut data = Zeroizing::new(Vec::new());
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("OAuth response interrupted."))?
    {
        ensure!(
            data.len() + chunk.len() <= MAX_BODY,
            "OAuth response is too large."
        );
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("OAuth returned invalid JSON."))
}

async fn get_metadata<T: DeserializeOwned>(url: &Url) -> Result<Option<T>> {
    let response = pinned_client(url)
        .await?
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("OAuth metadata request failed."))?;
    if matches!(
        response.status(),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE
    ) {
        return Ok(None);
    }
    Ok(Some(decode(response).await?))
}

fn sha(s: &str) -> [u8; 32] {
    digest::digest(&digest::SHA256, s.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256 digest")
}

fn random_url_token() -> Result<Zeroizing<String>> {
    let mut buf = Zeroizing::new([0u8; 32]);
    SystemRandom::new()
        .fill(buf.as_mut())
        .map_err(|_| anyhow::anyhow!("Cannot generate OAuth state."))?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(buf.as_ref())))
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(sha(verifier))
}

fn validate_scope(s: &str) -> Result<()> {
    ensure!(
        s.len() <= 2048
            && s.bytes()
                .all(|b| matches!(b, b' ' | b'!' | b'#'..=b'[' | b']'..=b'~')),
        "Invalid OAuth scopes."
    );
    Ok(())
}

struct Attempt {
    discovery: Discovery,
    binding: [u8; 32],
    verifier: Zeroizing<String>,
    expires: Instant,
}

#[derive(Default)]
pub(crate) struct Flows {
    pending: BTreeMap<[u8; 32], Attempt>,
}

pub(crate) struct Callback<'a> {
    pub state: &'a str,
    pub code: &'a str,
    pub issuer: Option<&'a str>,
}

pub(crate) struct Exchange {
    attempt: Attempt,
    code: Zeroizing<String>,
}

impl Flows {
    fn purge(&mut self, now: Instant) {
        self.pending.retain(|_, attempt| attempt.expires > now);
    }

    pub(crate) fn begin(
        &mut self,
        discovery: Discovery,
        owner_binding: &str,
        challenged_scope: Option<&str>,
    ) -> Result<Url> {
        ensure!(
            !owner_binding.is_empty() && owner_binding.len() <= 4096,
            "Invalid OAuth session binding."
        );
        let now = Instant::now();
        self.purge(now);
        let binding = sha(owner_binding);
        ensure!(
            self.pending.len() < MAX_FLOWS && !self.pending.values().any(|a| a.binding == binding),
            "Another authorization is already pending. Retry after it expires."
        );
        let scope = challenged_scope.unwrap_or(&discovery.offered_scope);
        validate_scope(scope)?;
        let state = random_url_token()?;
        let verifier = random_url_token()?;
        let p = &discovery.policy;
        let mut url = p.authorization.clone();
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("client_id", &p.client_id)
                .append_pair("redirect_uri", p.redirect.as_str())
                .append_pair("resource", &p.resource)
                .append_pair("state", &state)
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &challenge(&verifier));
            if !scope.is_empty() {
                query.append_pair("scope", scope);
            }
        }
        self.pending.insert(
            sha(&state),
            Attempt {
                discovery,
                binding,
                verifier,
                expires: now + ATTEMPT_LIFETIME,
            },
        );
        Ok(url)
    }

    /// Remove a rejected or cancelled attempt after authenticating the same
    /// owner session. A different session cannot invalidate the real attempt.
    pub(crate) fn cancel(&mut self, owner_binding: &str, state: &str) -> bool {
        self.purge(Instant::now());
        if state.len() != 43 || owner_binding.is_empty() || owner_binding.len() > 4096 {
            return false;
        }
        let id = sha(state);
        let binding = sha(owner_binding);
        self.pending.get(&id).is_some_and(|a| a.binding == binding)
            && self.pending.remove(&id).is_some()
    }

    pub(crate) fn consume(
        &mut self,
        owner_binding: &str,
        callback: Callback<'_>,
    ) -> Result<Exchange> {
        let now = Instant::now();
        self.purge(now);
        ensure!(
            callback.state.len() == 43 && !owner_binding.is_empty() && owner_binding.len() <= 4096,
            "Invalid or expired OAuth attempt."
        );
        let id = sha(callback.state);
        let binding = sha(owner_binding);
        ensure!(
            self.pending.get(&id).is_some_and(|a| a.binding == binding),
            "Invalid or expired OAuth attempt."
        );
        let attempt = self.pending.remove(&id).context("OAuth attempt missing.")?;
        ensure!(
            callback
                .issuer
                .map_or(!attempt.discovery.requires_issuer, |i| i
                    == attempt.discovery.policy.issuer),
            "OAuth returned an unexpected issuer."
        );
        ensure!(
            !callback.code.is_empty()
                && callback.code.len() <= 4096
                && callback.code.bytes().all(|b| b.is_ascii_graphic()),
            "OAuth returned an invalid authorization code."
        );
        Ok(Exchange {
            attempt,
            code: Zeroizing::new(callback.code.to_owned()),
        })
    }
}

/// Only return to the privileged Vault writer, never serialize to the client.
pub(crate) struct Grant {
    pub resource: String,
    pub access_token: Zeroizing<String>,
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    token_type: String,
    expires_in: u64,
    #[serde(deserialize_with = "secret")]
    access_token: Zeroizing<String>,
}

fn secret<'de, D: serde::Deserializer<'de>>(
    ds: D,
) -> std::result::Result<Zeroizing<String>, D::Error> {
    String::deserialize(ds).map(Zeroizing::new)
}

impl Exchange {
    fn form(&self) -> [(&str, &str); 6] {
        let p = &self.attempt.discovery.policy;
        [
            ("grant_type", "authorization_code"),
            ("client_id", &p.client_id),
            ("code", self.code.as_str()),
            ("redirect_uri", p.redirect.as_str()),
            ("resource", &p.resource),
            ("code_verifier", self.attempt.verifier.as_str()),
        ]
    }

    pub(crate) async fn redeem(self) -> Result<Grant> {
        ensure!(
            self.attempt.expires > Instant::now(),
            "OAuth authorization has expired."
        );
        let policy = &self.attempt.discovery.policy;
        let response = pinned_client(&policy.token)
            .await?
            .post(policy.token.clone())
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&self.form())
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("OAuth token exchange failed."))?;
        let token: TokenResponse = decode(response).await?;
        ensure!(
            token.token_type.eq_ignore_ascii_case("Bearer")
                && (1..=86_400).contains(&token.expires_in)
                && !token.access_token.is_empty()
                && token.access_token.len() <= 16_384
                && token.access_token.bytes().all(|b| b.is_ascii_graphic()),
            "OAuth returned an unsupported bearer credential."
        );
        Ok(Grant {
            resource: policy.resource.clone(),
            access_token: token.access_token,
            expires_in: token.expires_in,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ApprovedEndpoints<'static> {
        ApprovedEndpoints {
            resource: "https://mcp.example.com/api",
            resource_metadata: "https://mcp.example.com/.well-known/oauth-protected-resource/api",
            issuer: "https://auth.example.com/tenant",
            authorization: "https://auth.example.com/authorize",
            token: "https://auth.example.com/token",
            redirect: "https://lauren.example.com/oauth/mcp/callback",
            client_id: "fixture-lauren-id",
        }
    }

    #[test]
    fn only_exact_approved_https_destinations() {
        assert!(Policy::new(config()).is_ok());
        let mut p = config();
        p.resource_metadata = "https://other.example.com/protected";
        assert!(Policy::new(p).is_err());
        let mut p = config();
        p.token = "https://other.example.com/token";
        assert!(Policy::new(p).is_err());
        let mut p = config();
        p.issuer = "https://127.0.0.1/";
        assert!(Policy::new(p).is_err());
    }

    fn metadata() -> (ResourceMetadata, IssuerMetadata) {
        (
            serde_json::from_value(serde_json::json!({
                "resource": config().resource,
                "authorization_servers": [config().issuer],
                "scopes_supported": ["tools:read"]
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "issuer": config().issuer,
                "authorization_endpoint": config().authorization,
                "token_endpoint": config().token,
                "code_challenge_methods_supported": ["S256"],
                "authorization_response_iss_parameter_supported": true
            }))
            .unwrap(),
        )
    }

    #[test]
    fn metadata_cannot_switch_resource_issuer_or_endpoints() {
        let p = Policy::new(config()).unwrap();
        let (mut resource, mut issuer) = metadata();
        assert!(p.validate_metadata(&resource, &issuer).is_ok());
        issuer.token_endpoint = "https://auth.example.com/unapproved-token".into();
        assert!(p.validate_metadata(&resource, &issuer).is_err());
        let (_, issuer) = metadata();
        resource.resource = "https://mcp.example.com/other".into();
        assert!(p.validate_metadata(&resource, &issuer).is_err());
        let (resource, mut issuer) = metadata();
        issuer.code_challenge_methods_supported.clear();
        assert!(p.validate_metadata(&resource, &issuer).is_err());
    }

    #[test]
    fn browser_code_is_bound_to_owner_issuer_resource_scope_and_one_use_state() {
        let p = Policy::new(config()).unwrap();
        let (resource, issuer) = metadata();
        let discovery = p.validate_metadata(&resource, &issuer).unwrap();
        let mut flows = Flows::default();
        let url = flows
            .begin(discovery, "owner-session-and-config-revision", None)
            .unwrap();
        let params = url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(params.get("code_challenge_method").unwrap(), "S256");
        assert_eq!(params.get("resource").unwrap(), config().resource);
        assert_eq!(params.get("scope").unwrap(), "tools:read");
        let state = params.get("state").unwrap();
        let response = || Callback {
            state,
            code: "synthetic-code",
            issuer: Some(config().issuer),
        };
        assert!(
            flows
                .consume("different-owner-or-revision", response())
                .is_err()
        );
        let auth = flows
            .consume("owner-session-and-config-revision", response())
            .unwrap();
        let form = auth.form();
        let fields = form.iter().copied().collect::<BTreeMap<_, _>>();
        assert_eq!(fields["resource"], config().resource);
        assert_eq!(fields["redirect_uri"], config().redirect);
        assert_eq!(fields["code"], "synthetic-code");
        assert_eq!(
            params.get("code_challenge").unwrap(),
            &challenge(fields["code_verifier"])
        );
        assert!(
            flows
                .consume("owner-session-and-config-revision", response())
                .is_err()
        );
    }

    #[test]
    fn authorization_state_expires_and_cancellation_requires_same_owner() {
        let p = Policy::new(config()).unwrap();
        let (resource, issuer) = metadata();
        let mut flows = Flows::default();
        let url = flows
            .begin(
                p.validate_metadata(&resource, &issuer).unwrap(),
                "owner",
                None,
            )
            .unwrap();
        let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
        assert!(!flows.cancel("other", &state));
        assert!(flows.cancel("owner", &state));
        assert!(!flows.cancel("owner", &state));
        let url = flows
            .begin(
                p.validate_metadata(&resource, &issuer).unwrap(),
                "owner",
                None,
            )
            .unwrap();
        let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
        flows.pending.get_mut(&sha(&state)).unwrap().expires = Instant::now();
        assert!(
            flows
                .consume(
                    "owner",
                    Callback {
                        state: &state,
                        code: "synthetic",
                        issuer: Some(config().issuer)
                    }
                )
                .is_err()
        );
        assert!(flows.pending.is_empty());
    }

    #[test]
    fn issuer_metadata_negotiates_exact_origin_and_standard_order() {
        let p = Policy::new(config()).unwrap();
        let urls = p
            .issuer_metadata_urls()
            .into_iter()
            .map(|u| u.to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            urls,
            [
                "https://auth.example.com/.well-known/oauth-authorization-server/tenant",
                "https://auth.example.com/.well-known/openid-configuration/tenant",
                "https://auth.example.com/tenant/.well-known/openid-configuration"
            ]
        );
    }

    #[test]
    fn dns_answers_must_be_public_and_not_mapped_local_addresses() {
        for addr in [
            "127.0.0.1",
            "10.20.30.40",
            "100.64.1.1",
            "169.254.169.254",
            "192.168.1.3",
            "203.0.113.5",
            "::1",
            "::ffff:127.0.0.1",
            "2001:db8::1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(!public_address(addr.parse().unwrap()));
        }
        for addr in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_address(addr.parse().unwrap()));
        }
    }

    #[test]
    fn issuer_missing_or_mismatched_cannot_send_code_for_exchange() {
        let p = Policy::new(config()).unwrap();
        let (resource, issuer) = metadata();
        let mut flows = Flows::default();
        for received in [None, Some("https://auth.example.com/wrong")] {
            let url = flows
                .begin(
                    p.validate_metadata(&resource, &issuer).unwrap(),
                    "owner",
                    None,
                )
                .unwrap();
            let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
            assert!(
                flows
                    .consume(
                        "owner",
                        Callback {
                            state: &state,
                            code: "synthetic",
                            issuer: received
                        }
                    )
                    .is_err()
            );
        }
    }
}
