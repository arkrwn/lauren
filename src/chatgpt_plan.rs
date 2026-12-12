//! Personal local Sign in with ChatGPT preview. Not a portal or API-key login.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, Url};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use zeroize::Zeroizing;

const ISSUER: &str = "https://auth.openai.com";
const AUTH: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const RESOURCE: &str = "https://api.openai.com/v1";
const CALLBACK: &str = "/auth/callback";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const HELP: &str = "Use lauren chatgpt-plan connect|models|ask|disconnect PRIVATE_DIR [MODEL].";
const CAP: usize = 65_536;

#[derive(Deserialize)]
struct Grant {
    access_token: String,
    id_token: String,
    scope: String,
    token_type: String,
    expires_in: u64,
}
impl Drop for Grant {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        self.id_token.zeroize();
    }
}
#[derive(Deserialize, Serialize)]
struct Session {
    client_id: String,
    subject: String,
    access_token: String,
    expiry: u64,
}
impl Drop for Session {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
    }
}
fn clock() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("No secure randomness."))?;
    Ok(B64.encode(bytes))
}
fn host_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("No secure randomness."))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut uuid = String::from("urn:uuid:");
    use std::fmt::Write;
    for (i, b) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            uuid.push('-');
        }
        write!(uuid, "{b:02x}")?;
    }
    Ok(uuid)
}
fn valid_host_id(value: &str) -> bool {
    value.strip_prefix("urn:uuid:").is_some_and(|id| {
        id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    })
}
fn client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(120))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}
fn auth_url(
    host: &str,
    redirect: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
    prior: Option<&Session>,
) -> Result<Url> {
    let mut url = Url::parse(AUTH)?;
    let mut q = url.query_pairs_mut();
    q.append_pair(
        "client_id",
        prior.map_or("dynamic_agent_client", |s| s.client_id.as_str()),
    )
    .append_pair("ext_agent_host_id", host)
    .append_pair("response_type", "code")
    .append_pair("redirect_uri", redirect)
    .append_pair("resource", RESOURCE)
    .append_pair("scope", SCOPE)
    .append_pair("state", state)
    .append_pair("nonce", nonce)
    .append_pair("code_challenge_method", "S256")
    .append_pair(
        "code_challenge",
        &B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes())),
    );
    if prior.is_none() {
        q.append_pair("agent_name_hint", "Lauren");
    }
    drop(q);
    Ok(url)
}
fn client_id(s: &str) -> bool {
    s.starts_with("oaiapp_")
        && (8..=256).contains(&s.len())
        && s.bytes()
            .all(|x| x.is_ascii_alphanumeric() || x == b'_' || x == b'-')
}
fn callback(url: &Url, state: &str, prior: Option<&str>) -> Result<Option<(String, String)>> {
    if url.path() != CALLBACK {
        return Ok(None);
    }
    let mut query = BTreeMap::new();
    for (k, v) in url.query_pairs() {
        ensure!(query.insert(k, v).is_none(), "Ambiguous sign-in response.");
    }
    if query.get("state").map(|v| v.as_ref()) != Some(state) {
        return Ok(None);
    }
    ensure!(
        !query.contains_key("error"),
        "ChatGPT sign-in was not authorized."
    );
    let issued = query
        .get("client_id")
        .map(|v| v.as_ref())
        .or(prior)
        .context("Missing issued client ID.")?;
    ensure!(
        client_id(issued) && prior.is_none_or(|id| id == issued),
        "ChatGPT returned a different registration."
    );
    let code = query
        .get("code")
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .context("Missing authorization code.")?;
    Ok(Some((issued.to_owned(), code.to_string())))
}
async fn receive(
    listener: TcpListener,
    base: &Url,
    state: &str,
    prior: Option<&str>,
) -> Result<(String, String)> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let read = async {
            let mut request = Zeroizing::new(vec![0u8; 16_384]);
            let mut used = 0;
            while used < request.len() {
                let n = socket.read(&mut request[used..]).await?;
                if n == 0 {
                    break;
                }
                used += n;
                if request[..used].windows(4).any(|x| x == b"\r\n\r\n") {
                    break;
                }
            }
            let headers = std::str::from_utf8(&request[..used])
                .ok()
                .and_then(|s| s.split_once("\r\n\r\n").map(|(h, _)| h));
            let Some(headers) = headers else {
                return Ok::<_, anyhow::Error>(None);
            };
            let mut lines = headers.split("\r\n");
            let target = lines
                .next()
                .and_then(|s| s.strip_prefix("GET "))
                .and_then(|s| s.strip_suffix(" HTTP/1.1"));
            let expected = base.authority();
            let hosts = lines
                .filter_map(|line| line.split_once(':'))
                .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
                .map(|(_, v)| v.trim())
                .collect::<Vec<_>>();
            if hosts != [expected] {
                return Ok(None);
            }
            let Some(target) = target.filter(|s| s.starts_with("/auth/callback?")) else {
                return Ok(None);
            };
            let Ok(url) = base.join(target) else {
                return Ok(None);
            };
            callback(&url, state, prior)
        };
        let Ok(result) = tokio::time::timeout(Duration::from_secs(2), read).await else {
            continue;
        };
        let (status, message) = match &result {
            Ok(Some(_)) => (
                "200 OK",
                "Sign-in reply received. Return to Lauren to see the result.",
            ),
            _ => (
                "400 Bad Request",
                "No sign-in was completed by this request.",
            ),
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/plain\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
            message.len()
        );
        let _ =
            tokio::time::timeout(Duration::from_secs(1), socket.write_all(reply.as_bytes())).await;
        if let Some(reply) = result? {
            return Ok(reply);
        }
    }
}
fn checked_claims(claims: &Value, client: &str, nonce: &str, now: u64) -> Result<String> {
    ensure!(
        claims["iss"] == ISSUER && claims["aud"] == client && claims["nonce"] == nonce,
        "ChatGPT identity does not match this sign-in."
    );
    ensure!(
        claims["exp"].as_u64().is_some_and(|v| v > now)
            && claims["iat"]
                .as_u64()
                .is_some_and(|v| v <= now.saturating_add(60)),
        "ChatGPT identity token expired or invalid."
    );
    Ok(claims["sub"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .context("Missing ChatGPT account identity.")?
        .to_owned())
}
fn verify_id(token: &str, jwks: &Value, client: &str, nonce: &str, now: u64) -> Result<String> {
    ensure!(token.len() <= 16_384, "ChatGPT identity too large.");
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("Invalid ChatGPT identity token.");
    };
    let header: Value = serde_json::from_slice(&B64.decode(h)?)?;
    ensure!(
        header["alg"] == "RS256" && header["crit"].is_null(),
        "Unsupported identity signature."
    );
    let kid = header["kid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Missing identity key ID.")?;
    let keys = jwks["keys"]
        .as_array()
        .context("Missing ChatGPT signing keys.")?;
    let mut matching = keys.iter().filter(|k| {
        k["kid"] == kid
            && k["kty"] == "RSA"
            && (k["alg"].is_null() || k["alg"] == "RS256")
            && (k["use"].is_null() || k["use"] == "sig")
    });
    let key = matching.next().context("Unknown ChatGPT signing key.")?;
    ensure!(matching.next().is_none(), "Ambiguous ChatGPT signing key.");
    let n = B64.decode(key["n"].as_str().context("Invalid RSA key.")?)?;
    let e = B64.decode(key["e"].as_str().context("Invalid RSA key.")?)?;
    signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            format!("{h}.{p}").as_bytes(),
            &B64.decode(sig)?,
        )
        .map_err(|_| anyhow::anyhow!("Invalid ChatGPT identity signature."))?;
    let claims: Value = serde_json::from_slice(&B64.decode(p)?)?;
    checked_claims(&claims, client, nonce, now)
}
fn check_dir(dir: &Path) -> Result<()> {
    let uid = rustix::process::geteuid().as_raw();
    ensure!(
        dir.is_absolute() && dir.canonicalize()? == dir,
        "Use an existing absolute private directory with no symlinks."
    );
    for (i, path) in dir.ancestors().enumerate() {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_dir()
                && if i == 0 {
                    meta.uid() == uid && meta.mode() & 0o077 == 0
                } else {
                    (meta.uid() == 0 || meta.uid() == uid)
                        && (meta.mode() & 0o022 == 0
                            || meta.uid() == 0 && meta.mode() & 0o1000 != 0)
                },
            "ChatGPT connection directory and its parents must be private or trusted."
        );
    }
    Ok(())
}
fn read_private(path: &Path) -> Result<Option<Zeroizing<String>>> {
    use rustix::fs::{Mode, OFlags, open};
    let f = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let meta = f.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0
            && meta.len() <= CAP as u64,
        "Invalid private connection file."
    );
    let mut out = Zeroizing::new(String::new());
    f.take(CAP as u64 + 1).read_to_string(&mut out)?;
    ensure!(out.len() <= CAP, "Connection file too large.");
    Ok(Some(out))
}
fn persist(dir: &Path, file: &str, text: &str, replace: bool) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(text.as_bytes())?;
    f.as_file().sync_all()?;
    if replace {
        f.persist(dir.join(file))?;
    } else {
        f.persist_noclobber(dir.join(file))?;
    }
    File::open(dir)?.sync_all()?;
    Ok(())
}
fn connection_lock(dir: &Path) -> Result<File> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
    let lock = File::from(open(
        dir.join("connect.lock"),
        OFlags::CREATE | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::RUSR | Mode::WUSR,
    )?);
    let m = lock.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == rustix::process::geteuid().as_raw()
            && m.mode() & 0o077 == 0,
        "Invalid connection lock."
    );
    flock(&lock, FlockOperation::NonBlockingLockExclusive)
        .context("Another connection is in progress.")?;
    Ok(lock)
}
async fn connect(dir: &Path, prior: Option<&Session>) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stderr().is_terminal(),
        "Connect requires a local terminal and browser."
    );
    let _lock = connection_lock(dir)?;
    let latest = load(dir)?;
    let prior = match (prior, latest.as_ref()) {
        (Some(a), Some(b)) if a.client_id == b.client_id && a.subject == b.subject => Some(b),
        (None, None) => None,
        _ => bail!("Connection state changed; run connect again."),
    };
    let host = match read_private(&dir.join("host"))? {
        Some(s) => s.to_string(),
        None => {
            let id = host_id()?;
            persist(dir, "host", &id, false)?;
            id
        }
    };
    ensure!(valid_host_id(&host), "Invalid local ChatGPT host ID.");
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let base = Url::parse(&format!(
        "http://127.0.0.1:{}",
        listener.local_addr()?.port()
    ))?;
    let redirect = base.join(CALLBACK)?;
    let (state, nonce, verifier) = (random()?, random()?, Zeroizing::new(random()?));
    let url = auth_url(&host, redirect.as_str(), &state, &nonce, &verifier, prior)?;
    eprintln!(
        "Open this one-time sign-in link in a browser on this computer. Do not share it.\n{url}"
    );
    let (issued, code) = tokio::time::timeout(
        Duration::from_secs(180),
        receive(listener, &base, &state, prior.map(|s| s.client_id.as_str())),
    )
    .await
    .context("ChatGPT sign-in timed out.")??;
    let code = Zeroizing::new(code);
    let client = client()?;
    let response = client
        .post(TOKEN)
        .timeout(Duration::from_secs(15))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", issued.as_str()),
            ("code", code.as_str()),
            ("code_verifier", verifier.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("resource", RESOURCE),
        ])
        .send()
        .await?;
    let grant: Grant = serde_json::from_value(lauren::provider::setup_json(response).await?)
        .map_err(|_| anyhow::anyhow!("Invalid ChatGPT authorization response."))?;
    ensure!(
        grant.token_type.eq_ignore_ascii_case("Bearer")
            && (1..=3600).contains(&grant.expires_in)
            && !grant.access_token.is_empty()
            && grant.access_token.len() <= 16_384
            && ["resource.invoke", "chatgpt.tokens.use.direct"]
                .iter()
                .all(|scope| grant.scope.split_ascii_whitespace().any(|s| s == *scope)),
        "ChatGPT plan access was not granted."
    );
    let jwks = lauren::provider::setup_json(
        client
            .get(JWKS)
            .timeout(Duration::from_secs(10))
            .send()
            .await?,
    )
    .await?;
    let now = clock()?;
    let subject = verify_id(&grant.id_token, &jwks, &issued, &nonce, now)?;
    ensure!(
        prior.is_none_or(|s| s.subject == subject),
        "A different account signed in. Use its own private directory."
    );
    let session = Session {
        client_id: issued,
        subject,
        access_token: grant.access_token.clone(),
        expiry: now + grant.expires_in,
    };
    persist(
        dir,
        "session.json",
        &Zeroizing::new(serde_json::to_string(&session)?),
        prior.is_some(),
    )?;
    println!("ChatGPT plan connected locally (preview).");
    Ok(())
}
fn load(dir: &Path) -> Result<Option<Session>> {
    read_private(&dir.join("session.json"))?
        .map(|data| serde_json::from_str(&data).context("Invalid saved connection."))
        .transpose()
}
fn model_rows(value: &Value) -> Result<Vec<(&str, &str)>> {
    let rows = value["models"]
        .as_array()
        .context("Expected a ChatGPT plan model catalog, not an API-key catalog.")?;
    ensure!(rows.len() <= 10_000, "ChatGPT plan catalog too large.");
    let valid = |s: &str| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
    Ok(rows
        .iter()
        .filter(|v| v["visibility"] == "list")
        .filter_map(|v| {
            let slug = v["slug"].as_str().filter(|s| valid(s))?;
            let display = v["display_name"]
                .as_str()
                .filter(|s| valid(s))
                .unwrap_or(slug);
            Some((slug, display))
        })
        .collect())
}
async fn catalog(client: &Client, session: &Session) -> Result<Value> {
    ensure!(
        session.expiry > clock()?,
        "ChatGPT plan session expired. Run connect again."
    );
    lauren::provider::setup_json(
        client
            .get(format!("{RESOURCE}/models"))
            .timeout(Duration::from_secs(15))
            .bearer_auth(&session.access_token)
            .send()
            .await?,
    )
    .await
}
fn inference(model: &str, prompt: &str) -> Value {
    json!({"model":model,"input":[{"role":"user","content":prompt}],"stream":true,"store":false})
}
fn consume_event(event: &Value, out: &mut impl Write) -> Result<bool> {
    match event["type"].as_str() {
        Some("response.output_text.delta") => {
            let delta = event["delta"].as_str().context("Invalid ChatGPT output.")?;
            let visible = delta
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect::<String>();
            write!(out, "{visible}")?;
            out.flush()?;
        }
        Some("response.completed") => {
            ensure!(
                event["response"]["status"] == "completed",
                "ChatGPT response did not complete."
            );
            writeln!(out)?;
            return Ok(true);
        }
        Some("error" | "response.failed" | "response.incomplete") => {
            bail!("ChatGPT plan turn did not complete. Check the account usage allowance.")
        }
        _ => {}
    }
    Ok(false)
}
async fn ask(
    client: &Client,
    session: &Session,
    model: &str,
    prompt: &str,
    out: &mut impl Write,
) -> Result<()> {
    ensure!(
        session.expiry > clock()?,
        "ChatGPT plan session expired. Run connect again."
    );
    let mut result = client
        .post(format!("{RESOURCE}/responses"))
        .bearer_auth(&session.access_token)
        .json(&inference(model, prompt))
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        result
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|s| s.starts_with("text/event-stream")),
        "ChatGPT did not return a response stream."
    );
    let mut pending = Vec::new();
    let mut event_data = Vec::new();
    let mut total = 0usize;
    while let Some(chunk) = result.chunk().await? {
        total = total.saturating_add(chunk.len());
        ensure!(total <= 8 * 1024 * 1024, "ChatGPT response too large.");
        pending.extend_from_slice(&chunk);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(data) = line.strip_prefix(b"data:") {
                if !event_data.is_empty() {
                    event_data.push(b'\n');
                }
                event_data.extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
            } else if line.is_empty() && !event_data.is_empty() {
                if consume_event(&serde_json::from_slice(&event_data)?, out)? {
                    return Ok(());
                }
                event_data.clear();
            }
            ensure!(
                event_data.len() <= 1024 * 1024,
                "ChatGPT stream event too large."
            );
        }
        ensure!(
            pending.len() <= 1024 * 1024,
            "ChatGPT stream line too large."
        );
    }
    bail!("ChatGPT stream ended before completion.")
}
pub async fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let action = args.next().context(HELP)?;
    let dir = args.next().context(HELP)?;
    let model = args.next();
    ensure!(
        args.next().is_none() && (action == "ask") == model.is_some(),
        "{HELP}"
    );
    let dir = Path::new(&dir);
    check_dir(dir)?;
    let session = load(dir)?;
    match action.to_str() {
        Some("connect") => connect(dir, session.as_ref()).await,
        Some("disconnect") => {
            let _lock = connection_lock(dir)?;
            if load(dir)?.is_some() {
                fs::remove_file(dir.join("session.json"))?;
                File::open(dir)?.sync_all()?;
            }
            println!(
                "Local connection removed. For account-side revocation, use ChatGPT Settings."
            );
            Ok(())
        }
        Some("models" | "ask") => {
            let session = session.context("Run lauren chatgpt-plan connect first.")?;
            let client = client()?;
            let catalog = catalog(&client, &session).await?;
            let models = model_rows(&catalog)?;
            if let Some(model) = model {
                let model = model.to_str().context("Invalid model ID.")?;
                ensure!(
                    models.iter().any(|(id, _)| *id == model),
                    "Choose a model listed for this ChatGPT plan."
                );
                let mut prompt = Zeroizing::new(String::new());
                io::stdin()
                    .take(CAP as u64 + 1)
                    .read_to_string(&mut prompt)?;
                ensure!(
                    !prompt.trim().is_empty() && prompt.len() <= CAP,
                    "Provide a prompt on stdin (1 to 65536 bytes)."
                );
                ask(&client, &session, model, &prompt, &mut io::stdout().lock()).await
            } else {
                for (id, name) in models {
                    println!("{id}\t{name}");
                }
                Ok(())
            }
        }
        _ => bail!("{HELP}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn official_plan_catalog_and_inference_do_not_use_api_key_shapes() -> Result<()> {
        let value = json!({"models":[{"slug":"fixture","display_name":"Model","visibility":"list"},
            {"slug":"hidden","visibility":"private"},{"slug":"bad\nslug","visibility":"list"}]});
        assert_eq!(model_rows(&value)?, vec![("fixture", "Model")]);
        assert!(model_rows(&json!({"data":[{"id":"fixture"}]})).is_err());
        let request = inference("fixture", "hello");
        assert_eq!(request["store"], false);
        assert_eq!(request["stream"], true);
        let mut out = Vec::new();
        assert!(!consume_event(
            &json!({"type":"response.output_text.delta","delta":"hello"}),
            &mut out
        )?);
        assert!(consume_event(&json!({"type":"response.incomplete"}), &mut out).is_err());
        assert!(consume_event(
            &json!({"type":"response.completed","response":{"status":"completed"}}),
            &mut out
        )?);
        assert_eq!(out, b"hello\n");
        Ok(())
    }
    #[tokio::test]
    async fn actual_loopback_accepts_only_matching_host_and_state() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let base = Url::parse(&format!("http://{addr}"))?;
        let waiter = tokio::spawn(async move { receive(listener, &base, "expected", None).await });
        for (host, state, status) in [
            ("wrong".to_owned(), "expected", "400"),
            (addr.to_string(), "wrong", "400"),
            (addr.to_string(), "expected", "200"),
        ] {
            let mut socket = tokio::net::TcpStream::connect(addr).await?;
            socket.write_all(format!("GET /auth/callback?state={state}&code=test&client_id=oaiapp_fixture HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await?;
            let mut response = String::new();
            socket.read_to_string(&mut response).await?;
            assert!(response.starts_with(&format!("HTTP/1.1 {status}")));
            assert!(!response.contains("oaiapp_fixture"));
        }
        assert_eq!(waiter.await??, ("oaiapp_fixture".into(), "test".into()));
        Ok(())
    }
    #[test]
    fn private_session_is_atomic_and_rejects_world_readable_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().canonicalize()?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        check_dir(&dir)?;
        assert!(valid_host_id(&host_id()?));
        persist(&dir, "session.json", "synthetic", false)?;
        assert_eq!(
            read_private(&dir.join("session.json"))?.unwrap().as_str(),
            "synthetic"
        );
        assert!(persist(&dir, "session.json", "replacement", false).is_err());
        fs::set_permissions(dir.join("session.json"), fs::Permissions::from_mode(0o644))?;
        assert!(read_private(&dir.join("session.json")).is_err());
        Ok(())
    }
    #[test]
    fn binds_loopback_callback_to_one_registration() -> Result<()> {
        let base = Url::parse("http://127.0.0.1:1455")?;
        let auth = auth_url(
            "host",
            base.join(CALLBACK)?.as_str(),
            "state",
            "nonce",
            "verifier",
            None,
        )?;
        let q = auth.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(q["client_id"], "dynamic_agent_client");
        assert_eq!(q["code_challenge_method"], "S256");
        assert!(!auth.as_str().contains("verifier"));
        let callback_url = |query: &str| base.join(&format!("{CALLBACK}?{query}")).unwrap();
        assert!(
            callback(
                &callback_url("state=stale&code=c&client_id=oaiapp_a"),
                "state",
                None
            )?
            .is_none()
        );
        assert!(
            callback(
                &callback_url("state=state&code=c&client_id=oaiapp_b"),
                "state",
                Some("oaiapp_a")
            )
            .is_err()
        );
        assert!(
            callback(
                &callback_url("state=state&state=state&code=c"),
                "state",
                Some("oaiapp_a")
            )
            .is_err()
        );
        assert_eq!(
            callback(
                &callback_url("state=state&code=c&client_id=oaiapp_a"),
                "state",
                None
            )?,
            Some(("oaiapp_a".into(), "c".into()))
        );
        assert!(
            checked_claims(
                &json!({"iss":ISSUER,"aud":"oaiapp_a","nonce":"n","exp":160,"iat":99,"sub":"s"}),
                "oaiapp_b",
                "n",
                100
            )
            .is_err()
        );
        assert!(
            verify_id(
                "eyJhbGciOiJub25lIn0.e30.AA",
                &json!({}),
                "oaiapp_a",
                "n",
                100
            )
            .is_err()
        );
        Ok(())
    }
}
