use anyhow::{Context, Result, bail, ensure};
use lauren::config::{McpServer, credential, endpoint};
use reqwest::{Client, Response, header};
use serde::Deserialize;
use serde_json::{Value, json};
use zeroize::Zeroizing;

const VERSION: &str = "2025-06-18";
const MAX_RESPONSE: usize = 64 * 1024;
static AUTHENTICATED_HTTP: std::sync::OnceLock<Result<Client, reqwest::Error>> =
    std::sync::OnceLock::new();

pub(crate) async fn call(
    client: &Client,
    profile: &str,
    server: &McpServer,
    tool: &str,
    arguments: Value,
) -> Result<String> {
    call_with_credentials(client, profile, server, tool, arguments, credential).await
}

pub(crate) async fn call_with_credentials(
    client: &Client,
    profile: &str,
    server: &McpServer,
    tool: &str,
    arguments: Value,
    resolve: impl Fn(&str, &str) -> Result<String> + Send,
) -> Result<String> {
    ensure!(
        server.tools.iter().any(|allowed| allowed == tool),
        "MCP tool is disabled"
    );
    let message = json!({"jsonrpc":"2.0", "id":2, "method":"tools/call",
                         "params":{"name":tool,"arguments":arguments}});
    let (result, secrets) = if let Some(stdio) = &server.stdio {
        server.validate_auth()?;
        let mut named = Vec::new();
        for (key, reference) in &stdio.env {
            let secret = Zeroizing::new(resolve(profile, reference)?);
            ensure!(
                !secret.is_empty()
                    && secret.len() <= 8192
                    && !secret.contains('\0')
                    && !looks_like_oauth_envelope(&secret),
                "Invalid local MCP credential."
            );
            named.push((key.clone(), secret));
        }
        let mut values = named
            .iter()
            .map(|(key, value)| (key.clone(), value.to_string()))
            .collect::<Vec<_>>();
        let session = crate::mcp_stdio::Session::start(&stdio.program, &stdio.args, &values);
        for (_, value) in &mut values {
            use zeroize::Zeroize as _;
            value.zeroize();
        }
        let mut session = session?;
        let init = session.request(initialize_message(VERSION), 1).await?;
        static_version(&init)?;
        session.notify(initialized_message()).await?;
        let result = session.request(message, 2).await?;
        (result, named.into_iter().map(|(_, value)| value).collect())
    } else {
        let connection = Connection::new(
            (!server.legacy_sse).then_some(client),
            profile,
            server,
            resolve,
        )
        .await?;
        let mut secrets = connection.secrets.clone();
        let result = if server.legacy_sse {
            let mut session = connection.legacy().await?;
            secrets.extend(session.query_values().map(Zeroizing::new));
            session.request(message, 2).await?
        } else {
            let (session, version) = connection.initialize().await?;
            if let Some(session) = session.as_ref().and_then(|session| session.to_str().ok())
                && !session.is_empty()
            {
                secrets.push(Zeroizing::new(session.to_owned()));
            }
            let response = connection.post(message, session.as_ref(), version).await?;
            receive(response, 2).await?
        };
        (result, secrets)
    };
    ensure!(result["isError"] != true, "MCP tool returned an error");
    let content = result["content"]
        .as_array()
        .context("MCP tool omitted content")?;
    let output = content
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut secrets = secrets;
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let output = bounded_output(&output, &secrets);
    Ok(if output.is_empty() {
        "MCP tool returned no text.".into()
    } else {
        output
    })
}

fn bounded_output(mut input: &str, secrets: &[Zeroizing<String>]) -> String {
    const LIMIT: usize = 768;
    let mut output = String::with_capacity(input.len().min(LIMIT));
    while output.len() < LIMIT {
        // Secrets are ordered longest first. Match against the original bytes
        // only, never reprocess redaction markers or truncate into a secret.
        if let Some(secret) = secrets
            .iter()
            .find(|secret| input.starts_with(secret.as_str()))
        {
            let marker = "[redacted]";
            if output.len() + marker.len() > LIMIT {
                break;
            }
            output.push_str(marker);
            input = &input[secret.len()..];
            continue;
        }
        let Some(ch) = input.chars().next() else {
            break;
        };
        input = &input[ch.len_utf8()..];
        if ch.is_control() && !matches!(ch, '\n' | '\t') {
            continue;
        }
        if output.len() + ch.len_utf8() > LIMIT {
            break;
        }
        output.push(ch);
    }
    output
}

/// Test only MCP transport/auth/negotiation. This cannot call an MCP tool.
pub(crate) async fn test_connection(
    profile: &str,
    server: &McpServer,
    resolve: impl Fn(&str, &str) -> Result<String> + Send,
) -> Result<()> {
    ensure!(
        server.stdio.is_none(),
        "Local MCP servers cannot be started by browser connection tests."
    );
    let connection = Connection::new(None, profile, server, resolve).await?;
    if server.legacy_sse {
        connection.legacy().await?;
    } else {
        connection.initialize().await?;
    }
    Ok(())
}

struct Connection {
    client: Client,
    url: reqwest::Url,
    headers: header::HeaderMap,
    secrets: Vec<Zeroizing<String>>,
    oauth_expires_unix: Option<u64>,
}

impl Connection {
    async fn new(
        client: Option<&Client>,
        profile: &str,
        server: &McpServer,
        resolve: impl Fn(&str, &str) -> Result<String> + Send,
    ) -> Result<Self> {
        let url = endpoint(&server.endpoint)?;
        server.validate_auth()?;
        check_oauth_expiry(server.oauth_expires_unix)?;
        let mut headers = header::HeaderMap::new();
        let mut secrets = Vec::new();
        if let Some(reference) = &server.token_env {
            let saved = Zeroizing::new(resolve(profile, reference)?);
            let secret = if let Some(expiry) = server.oauth_expires_unix {
                // OAuth tokens never leave Lauren if the exact MCP destination
                // or expiry was changed independently of the encrypted grant.
                oauth_bearer(&saved, server, expiry)?
            } else {
                ensure!(
                    !looks_like_oauth_envelope(&saved),
                    "MCP OAuth credentials need OAuth setup"
                );
                saved
            };
            ensure!(
                !secret.is_empty()
                    && secret.len() <= 8192 - "Bearer ".len()
                    && !secret.chars().any(char::is_whitespace),
                "invalid MCP token"
            );
            let bearer = Zeroizing::new(format!("Bearer {}", secret.as_str()));
            let value = credential_header(&bearer)?;
            headers.insert(header::AUTHORIZATION, value);
            secrets.push(secret);
        }
        for (name, reference) in &server.header_env {
            let name = header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow::anyhow!("invalid MCP header name"))?;
            let secret = Zeroizing::new(resolve(profile, reference)?);
            ensure!(
                !looks_like_oauth_envelope(&secret),
                "MCP OAuth credentials cannot be used in custom headers"
            );
            headers.insert(name, credential_header(&secret)?);
            secrets.push(secret);
        }
        // Auth and browser-initiated requests use a pinned URL with no redirects or
        // ambient environment proxy. Only a trusted daemon's anonymous call may use
        // its existing HTTP client.
        let client = if server.oauth_expires_unix.is_some() {
            crate::mcp_oauth::resource_client(&server.endpoint).await?
        } else {
            match (client, headers.is_empty()) {
                (Some(client), true) => client.clone(),
                _ => AUTHENTICATED_HTTP
                    .get_or_init(|| {
                        Client::builder()
                            .no_proxy()
                            .redirect(reqwest::redirect::Policy::none())
                            .build()
                    })
                    .as_ref()
                    .map_err(|_| anyhow::anyhow!("MCP client initialization failed"))?
                    .clone(),
            }
        };
        secrets.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
        Ok(Self {
            client,
            url,
            headers,
            secrets,
            oauth_expires_unix: server.oauth_expires_unix,
        })
    }

    async fn post(
        &self,
        message: Value,
        session: Option<&header::HeaderValue>,
        version: &str,
    ) -> Result<Response> {
        check_oauth_expiry(self.oauth_expires_unix)?;
        let mut request = self
            .client
            .post(self.url.clone())
            .timeout(std::time::Duration::from_secs(15))
            .headers(self.headers.clone())
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", version)
            .json(&message);
        if let Some(session) = session {
            request = request.header("MCP-Session-Id", session);
        }
        let response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("MCP request failed"))?;
        ensure!(
            response.status().is_success(),
            "MCP server rejected request"
        );
        Ok(response)
    }

    async fn initialize(&self) -> Result<(Option<header::HeaderValue>, &'static str)> {
        let initialized = self
            .post(initialize_message(VERSION), None, VERSION)
            .await?;
        let session = initialized.headers().get("MCP-Session-Id").cloned();
        let init = receive(initialized, 1).await?;
        let version = static_version(&init)?;
        self.post(initialized_message(), session.as_ref(), version)
            .await?;
        Ok((session, version))
    }

    async fn legacy(&self) -> Result<crate::mcp_legacy::Session> {
        const LEGACY: &str = "2024-11-05";
        let mut session =
            crate::mcp_legacy::Session::connect(&self.client, &self.url, &self.headers).await?;
        let init = session.request(initialize_message(LEGACY), 1).await?;
        ensure!(
            init["protocolVersion"].as_str() == Some(LEGACY),
            "Unsupported legacy MCP protocol version."
        );
        session.notify(initialized_message()).await?;
        Ok(session)
    }
}

fn initialize_message(version: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":version,"capabilities":{},
            "clientInfo":{"name":"lauren","version":env!("CARGO_PKG_VERSION")}}})
}

fn initialized_message() -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/initialized"})
}

fn static_version(init: &Value) -> Result<&'static str> {
    Ok(match init["protocolVersion"].as_str() {
        Some("2025-03-26") => "2025-03-26",
        Some("2025-06-18") => "2025-06-18",
        Some("2025-11-25") => "2025-11-25",
        Some(_) => bail!("unsupported MCP protocol version"),
        None => bail!("MCP server omitted its protocol version"),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OAuthBearerEnvelope {
    resource: String,
    expires_unix: u64,
    #[serde(deserialize_with = "zeroized_string")]
    access_token: Zeroizing<String>,
}

fn zeroized_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

fn looks_like_oauth_envelope(saved: &str) -> bool {
    saved.starts_with('{')
        && saved.len() <= 32 * 1024
        && serde_json::from_str::<OAuthBearerEnvelope>(saved).is_ok()
}

fn oauth_bearer(saved: &str, server: &McpServer, expiry: u64) -> Result<Zeroizing<String>> {
    ensure!(saved.len() <= 32 * 1024, "invalid stored MCP OAuth grant");
    let grant: OAuthBearerEnvelope = serde_json::from_str(saved)
        .map_err(|_| anyhow::anyhow!("invalid stored MCP OAuth grant"))?;
    ensure!(
        grant.resource == server.endpoint && grant.expires_unix == expiry,
        "MCP OAuth grant does not match this server. Reconnect in Settings."
    );
    Ok(grant.access_token)
}

fn check_oauth_expiry(expiry: Option<u64>) -> Result<()> {
    if let Some(expiry) = expiry {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context("Invalid system clock")?
            .as_secs();
        ensure!(
            now < expiry,
            "MCP OAuth authorization expired. Reconnect in Settings."
        );
    }
    Ok(())
}

fn credential_header(secret: &str) -> Result<header::HeaderValue> {
    ensure!(
        !secret.is_empty() && secret == secret.trim() && secret.len() <= 8192,
        "invalid MCP credential header"
    );
    let mut value = header::HeaderValue::from_str(secret)
        .map_err(|_| anyhow::anyhow!("invalid MCP credential header"))?;
    value.set_sensitive(true);
    Ok(value)
}

async fn receive(mut response: Response, id: u64) -> Result<Value> {
    let sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let mut raw = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("MCP response interrupted"))?
    {
        ensure!(
            raw.len() + chunk.len() <= MAX_RESPONSE,
            "MCP response too large"
        );
        raw.extend_from_slice(&chunk);
        if sse {
            while let Some(end) = [
                raw.windows(2)
                    .position(|part| part == b"\n\n")
                    .map(|i| (i, 2)),
                raw.windows(4)
                    .position(|part| part == b"\r\n\r\n")
                    .map(|i| (i, 4)),
            ]
            .into_iter()
            .flatten()
            .min()
            {
                let event = raw.drain(..end.0 + end.1).collect::<Vec<_>>();
                let text = std::str::from_utf8(&event)
                    .map_err(|_| anyhow::anyhow!("invalid MCP event"))?;
                let data = text
                    .lines()
                    .filter_map(|line| line.strip_prefix("data:"))
                    .map(|line| line.strip_prefix(' ').unwrap_or(line))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !data.is_empty() {
                    let value: Value = serde_json::from_str(&data)
                        .map_err(|_| anyhow::anyhow!("invalid MCP event"))?;
                    if value["id"] == id {
                        return outcome(value, id);
                    }
                }
            }
        }
    }
    if sse {
        bail!("MCP stream ended before its reply");
    }
    outcome(
        serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid MCP reply"))?,
        id,
    )
}

fn outcome(value: Value, id: u64) -> Result<Value> {
    ensure!(
        value["jsonrpc"] == "2.0"
            && value["id"] == id
            && value["error"].is_null()
            && value["result"].is_object(),
        "invalid or failed MCP reply"
    );
    Ok(value["result"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn mcp_stdio_profile_call_runs_reviewed_tool_and_redacts_credential() {
        let folder = tempfile::tempdir().unwrap();
        let fixture = folder.path().join("stdio-fixture");
        std::fs::write(&fixture,r#"
IFS= read -r init || exit 1
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
IFS= read -r notification || exit 1
IFS= read -r tool || exit 1
case "$tool" in *health*) ;; *) exit 1 ;; esac
printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"private %s"}]}}\n' "$FIXTURE_KEY"
"#).unwrap();
        let server: McpServer = serde_json::from_value(json!({
            "tools":["health"],"stdio":{
                "program":"/bin/sh","args":[fixture],
                "env":{"FIXTURE_KEY":"MCP_TEST_REFERENCE"},
            }
        }))
        .unwrap();
        let client = Client::new();
        let output = call_with_credentials(
            &client,
            "test",
            &server,
            "health",
            json!({}),
            |profile, reference| {
                assert_eq!((profile, reference), ("test", "MCP_TEST_REFERENCE"));
                Ok("synthetic-local-secret".into())
            },
        )
        .await
        .unwrap();
        assert_eq!(output, "private [redacted]");
        assert!(
            test_connection("test", &server, |_, _| panic!(
                "browser must not load local credentials"
            ))
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn negotiates_session_and_reads_one_result_from_sse() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = McpServer {
            endpoint: format!("http://{}/mcp", listener.local_addr().unwrap()),
            token_env: Some("MCP_TEST_BEARER".into()),
            oauth_expires_unix: None,
            stdio: None,
            legacy_sse: false,
            header_env: [("X-Api-Key".into(), "MCP_TEST_API_KEY".into())].into(),
            tools: vec!["find".into()],
        };
        let fixture = async {
            for method in ["initialize", "notifications/initialized", "tools/call"] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(socket);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("POST /mcp "));
                let mut size = 0;
                let mut session = false;
                let mut authorization = false;
                let mut api_key = false;
                loop {
                    line.clear();
                    stream.read_line(&mut line).await.unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let (key, value) = line.split_once(':').unwrap();
                    if key.eq_ignore_ascii_case("content-length") {
                        size = value.trim().parse().unwrap();
                    }
                    if key.eq_ignore_ascii_case("authorization") {
                        authorization = value.trim() == "Bearer fixture-bearer";
                    }
                    if key.eq_ignore_ascii_case("x-api-key") {
                        api_key = value.trim() == "fixture-api-key";
                    }
                    if key.eq_ignore_ascii_case("mcp-session-id") {
                        session = value.trim() == "fixture-session";
                    }
                }
                assert_eq!(session, method != "initialize");
                assert!(authorization && api_key);
                let mut input = vec![0; size];
                stream.read_exact(&mut input).await.unwrap();
                let input: Value = serde_json::from_slice(&input).unwrap();
                assert_eq!(input["method"], method);
                let (status, headers, body) = match method {
                    "initialize" => ("200 OK", "Content-Type: application/json\r\nMCP-Session-Id: fixture-session\r\n",
                        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":VERSION,"capabilities":{"tools":{}}}}).to_string()),
                    "notifications/initialized" => ("202 Accepted", "", String::new()),
                    _ => {
                        assert_eq!(input["params"], json!({"name":"find","arguments":{"q":"fixture"}}));
                        ("200 OK", "Content-Type: text/event-stream\r\n",
                         format!("event: message\r\ndata: {}\r\n\r\n",
                            json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"fixture result fixture-api-key fixture-bearer"}]}})))
                    }
                };
                stream.write_all(format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        };
        let client = Client::builder().no_proxy().build().unwrap();
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(
                call_with_credentials(
                    &client,
                    "fixture",
                    &server,
                    "find",
                    json!({"q":"fixture"}),
                    |profile, reference| {
                        assert_eq!(profile, "fixture");
                        match reference {
                            "MCP_TEST_BEARER" => Ok("fixture-bearer".into()),
                            "MCP_TEST_API_KEY" => Ok("fixture-api-key".into()),
                            _ => bail!("unexpected fixture credential"),
                        }
                    }
                ),
                fixture
            )
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap(), "fixture result [redacted] [redacted]");
    }
    #[test]
    fn output_is_bounded_even_for_repeated_matching_short_credentials() {
        let secrets = vec![Zeroizing::new("d".into()); 16];
        let output = bounded_output(&"d".repeat(64 * 1024), &secrets);
        assert_eq!(output, "[redacted]".repeat(76));
        let output = bounded_output(
            &format!("{}fixture-credential", "a".repeat(767)),
            &[Zeroizing::new("fixture-credential".into())],
        );
        assert_eq!(output, "a".repeat(767));
    }

    #[test]
    fn header_policy_and_backwards_compatible_config() {
        let mut server: McpServer = toml::from_str(
            r#"endpoint = "https://mcp.example.test/"
token_env = "MCP_TOKEN"
tools = ["find"]"#,
        )
        .unwrap();
        assert!(server.header_env.is_empty());
        assert!(!toml::to_string(&server).unwrap().contains("header_env"));
        for header in [
            "Host",
            "Cookie",
            "Connection",
            "Transfer-Encoding",
            "Forwarded",
            "X-Forwarded-Host",
            "X_Forwarded_Host",
            "X-Original-URL",
            "mcp-session-id",
            "mcp-protocol-version",
            "Accept",
            "Content-Type",
            "Proxy-Authorization",
            "bad name",
            "bad\r\nname",
        ] {
            assert!(lauren::config::validate_mcp_header(header).is_err());
        }
        server
            .header_env
            .insert("Authorization".into(), "MCP_AUTH".into());
        assert!(server.validate_auth().is_err());
        server.token_env = None;
        assert!(server.validate_auth().is_ok());
        server
            .header_env
            .insert("authorization".into(), "MCP_DUP".into());
        assert!(server.validate_auth().is_err());
        server.header_env.remove("Authorization");
        server
            .header_env
            .insert("X-Api-Key".into(), "not-a-reference".into());
        assert!(server.validate_auth().is_err());
        assert!(credential_header("not\r\na header").is_err());
        assert!(credential_header("   ").is_err());
    }

    #[tokio::test]
    async fn expired_oauth_stops_before_credential_resolution() {
        let server = McpServer {
            endpoint: "http://127.0.0.1:1/mcp".into(),
            token_env: Some("LAUREN_MCP_OAUTH_FIXTURE".into()),
            oauth_expires_unix: Some(1),
            stdio: None,
            legacy_sse: false,
            header_env: Default::default(),
            tools: vec!["find".into()],
        };
        let result = test_connection("fixture", &server, |_, _| {
            panic!("expired OAuth token should not be resolved")
        })
        .await
        .unwrap_err();
        assert!(result.to_string().contains("authorization expired"));
    }

    #[tokio::test]
    async fn oauth_grant_is_bound_to_exact_url_before_network() {
        let server = McpServer {
            endpoint: "https://mcp.example.test/new-path".into(),
            token_env: Some("LAUREN_MCP_OAUTH_FIXTURE".into()),
            oauth_expires_unix: Some(4_102_444_800),
            stdio: None,
            legacy_sse: false,
            header_env: Default::default(),
            tools: vec!["find".into()],
        };
        let grant = json!({
            "resource":"https://mcp.example.test/prior-path",
            "expires_unix":4_102_444_800_u64,
            "access_token":"fake-fixture-oauth-token",
        })
        .to_string();
        let result = test_connection("fixture", &server, |_, _| Ok(grant.clone()))
            .await
            .unwrap_err()
            .to_string();
        assert!(result.contains("grant does not match"));
        assert!(!result.contains("fake-fixture"));
        let grant = grant.replace("prior-path", "new-path");
        let token = oauth_bearer(&grant, &server, 4_102_444_800).unwrap();
        assert_eq!(token.as_str(), "fake-fixture-oauth-token");
        assert!(oauth_bearer(&grant, &server, 4_102_444_801).is_err());
        assert!(looks_like_oauth_envelope(&grant));
        let mut stripped = server;
        let oauth_ref = stripped.token_env.clone().unwrap();
        stripped.oauth_expires_unix = None;
        assert!(stripped.validate_auth().is_err());
        stripped.token_env = None;
        stripped.header_env.insert("x-api-key".into(), oauth_ref);
        assert!(stripped.validate_auth().is_err());
    }

    #[tokio::test]
    async fn connection_test_negotiates_without_invoking_a_tool() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = McpServer {
            endpoint: format!("http://{}/mcp", listener.local_addr().unwrap()),
            token_env: None,
            oauth_expires_unix: None,
            stdio: None,
            legacy_sse: false,
            header_env: Default::default(),
            tools: vec!["find".into()],
        };
        let fixture = async {
            for expected in ["initialize", "notifications/initialized"] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(socket);
                let mut size = 0;
                loop {
                    let mut line = String::new();
                    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':')
                        && key.eq_ignore_ascii_case("content-length")
                    {
                        size = value.trim().parse::<usize>().unwrap();
                    }
                }
                let mut input = vec![0; size];
                stream.read_exact(&mut input).await.unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&input).unwrap()["method"],
                    expected
                );
                let response = if expected == "initialize" {
                    let body = json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":VERSION}})
                        .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                };
                stream.write_all(response.as_bytes()).await.unwrap();
            }
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(200), listener.accept())
                    .await
                    .is_err()
            );
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(
                test_connection("fixture", &server, |_, _| panic!(
                    "anonymous connection requested a secret"
                )),
                fixture
            )
        })
        .await
        .unwrap();
        result.unwrap();
    }

    #[tokio::test]
    async fn authenticated_request_does_not_follow_redirect() {
        let from = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to_addr = to.local_addr().unwrap();
        let server = McpServer {
            endpoint: format!("http://{}/mcp", from.local_addr().unwrap()),
            token_env: None,
            oauth_expires_unix: None,
            stdio: None,
            legacy_sse: false,
            header_env: [("x-api-key".into(), "MCP_TEST_KEY".into())].into(),
            tools: vec!["find".into()],
        };
        let fixture = async {
            let (socket, _) = from.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let mut saw_key = false;
            loop {
                let mut line = String::new();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    saw_key |=
                        name.eq_ignore_ascii_case("x-api-key") && value.trim() == "fixture-key";
                }
            }
            assert!(saw_key);
            stream.write_all(format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{to_addr}/mcp\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ).as_bytes()).await.unwrap();
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(250), to.accept())
                    .await
                    .is_err()
            );
        };
        let client = Client::new();
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(
                call_with_credentials(&client, "fixture", &server, "find", json!({}), |_, _| Ok(
                    "fixture-key".into()
                )),
                fixture
            )
        })
        .await
        .unwrap();
        assert_eq!(
            result.unwrap_err().to_string(),
            "MCP server rejected request"
        );
    }
}
