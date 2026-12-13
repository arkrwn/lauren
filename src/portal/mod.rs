mod access;
mod access_jwt;
mod account_auth;
mod audit;
mod automatic_memory;
mod chat;
mod chat_sync;
pub(crate) mod gateway;
mod jobs;
mod knowledge;
mod knowledge_models;
mod local_pty;
mod mcp_connect;
mod member_tasks;
mod models;
mod note_share;
mod owner_passkey;
mod pairing;
pub(crate) mod private_sql;
pub(crate) mod provider_access;
mod reply_review;
mod schedule_store;
mod settings;
mod skill_learning;
mod team_portal;
mod team_tools;
mod telegram_connect;
mod terminal;
mod tls;
mod usage;
mod webhook;
mod workspace_access;
mod workspace_files;
mod workspace_notes;
mod workspace_portal;
mod workspace_seal;
mod workspace_vault;
use crate::{bootstrap, settings_store};
use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use std::{ffi::OsString, io::Write, net::Ipv4Addr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore},
};

const PORT: u16 = 35148;
// Launch the same process image even if the installed filename has been
// atomically replaced while this portal is still running.
fn managed_executable() -> Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    #[cfg(target_os = "linux")]
    let executable = PathBuf::from(format!("/proc/{}/exe", std::process::id()));
    #[cfg(not(target_os = "linux"))]
    let executable = std::env::current_exe()?.canonicalize()?;
    let meta =
        std::fs::metadata(&executable).context("Cannot inspect the running Lauren executable.")?;
    let owner = rustix::process::geteuid().as_raw();
    ensure!(
        meta.is_file() && (meta.uid() == owner || meta.uid() == 0) && meta.mode() & 0o022 == 0,
        "Lauren's executable must be a trusted regular file, not writable by group or others."
    );
    Ok(executable)
}

struct App {
    path: PathBuf,
    authority: String,
    origin: String,
    auth: Authorization,
    pairing: pairing::Pairing,
    telegram_connect: telegram_connect::Connect,
    gateway: gateway::Gateway,
    webhooks: webhook::Webhooks,
    jobs: jobs::Jobs,
    offer_setup: bool,
    accounts: Option<Arc<PortalAccounts>>,
    terminal: terminal::Terminal,
    audit: Option<Arc<audit::Audit>>,
    vault_checks: Arc<Semaphore>,
    mcp_oauth: std::sync::Mutex<crate::mcp_oauth::Flows>,
    access_jwt: Option<access_jwt::Verifier>,
}
struct LocalAuthorization {
    key: hmac::Key,
    credential: hmac::Tag,
}

enum Authorization {
    Local(Box<LocalAuthorization>),
    AccessProxy,
    NativeAuthProxy,
}

enum Listener {
    Local(TcpListener),
    Access(access::Socket),
}

pub async fn serve(mut args: impl Iterator<Item = OsString>, setup: bool) -> Result<()> {
    let mut port = None;
    let mut file = None;
    let (mut access_socket, mut access_origin) = (None, None);
    let (mut access_team, mut access_aud) = (None, None);
    let (mut cert, mut key_file, mut init_cert) = (None, None, false);
    let mut owner_passkeys = false;
    let mut team_accounts = false;
    let mut native_auth_proxy = false;
    let mut private_bearer = false;
    let (mut owner_accounts, mut owner_bootstrap_key, mut owner_totp_key) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--private-bearer") if !private_bearer => private_bearer = true,
            Some("--team-accounts") if !team_accounts => team_accounts = true,
            Some("--native-auth-proxy") if !native_auth_proxy => native_auth_proxy = true,
            Some("--owner-passkeys") if !owner_passkeys => owner_passkeys = true,
            Some("--owner-accounts") if owner_accounts.is_none() => {
                owner_accounts = Some(PathBuf::from(
                    args.next()
                        .context("--owner-accounts needs a private directory")?,
                ));
            }
            Some("--owner-bootstrap-key") if owner_bootstrap_key.is_none() => {
                owner_bootstrap_key = Some(PathBuf::from(
                    args.next()
                        .context("--owner-bootstrap-key needs a private file")?,
                ));
            }
            Some("--owner-totp-key") if owner_totp_key.is_none() => {
                owner_totp_key = Some(PathBuf::from(
                    args.next()
                        .context("--owner-totp-key needs a private file")?,
                ));
            }
            Some("--cert") if cert.is_none() => {
                cert = Some(PathBuf::from(args.next().context("--cert needs a file")?))
            }
            Some("--key") if key_file.is_none() => {
                key_file = Some(PathBuf::from(args.next().context("--key needs a file")?))
            }
            Some("--init-cert") if !init_cert => init_cert = true,
            Some("--access-socket") if access_socket.is_none() => {
                access_socket = Some(PathBuf::from(
                    args.next().context("--access-socket needs a path")?,
                ));
            }
            Some("--access-origin") if access_origin.is_none() => {
                access_origin = Some(
                    args.next()
                        .and_then(|s| s.into_string().ok())
                        .context("--access-origin needs an HTTPS URL")?,
                );
            }
            Some("--access-team") if access_team.is_none() => {
                access_team = Some(access_jwt::team(
                    &args
                        .next()
                        .and_then(|s| s.into_string().ok())
                        .context("--access-team needs the Access team domain")?,
                )?);
            }
            Some("--access-aud") if access_aud.is_none() => {
                access_aud = Some(access_jwt::audience(
                    &args
                        .next()
                        .and_then(|s| s.into_string().ok())
                        .context("--access-aud needs the Access application AUD tag")?,
                )?);
            }
            Some("--port") if port.is_none() => {
                port = Some(
                    args.next()
                        .and_then(|p| p.into_string().ok())
                        .context("--port needs a number")?
                        .parse::<u16>()
                        .context("invalid port")?,
                )
            }
            Some("--config") if file.is_none() => {
                file = Some(PathBuf::from(args.next().context("--config needs a path")?))
            }
            Some(arg) if !arg.starts_with('-') && file.is_none() => file = Some(PathBuf::from(arg)),
            _ => bail!("unknown option; run lauren portal --help"),
        }
    }
    ensure!(
        access_socket.is_some() == access_origin.is_some(),
        "pass both --access-socket and --access-origin"
    );
    ensure!(
        access_team.is_some() == access_aud.is_some(),
        "pass both --access-team and --access-aud"
    );
    ensure!(
        access_team.is_none() || (access_socket.is_some() && !native_auth_proxy),
        "--access-team and --access-aud apply only to the Cloudflare Access socket"
    );
    ensure!(
        access_socket.is_none()
            || (port.is_none() && !init_cert && cert.is_some() && key_file.is_some()),
        "the trusted socket requires --cert and --key; omit --port and --init-cert"
    );
    let access_origin = access_origin
        .map(|origin| {
            let authority = access::authority(&origin)?;
            Ok::<_, anyhow::Error>((authority, origin))
        })
        .transpose()?;
    ensure!(
        !owner_passkeys || (owner_accounts.is_some() && cert.is_some() && key_file.is_some()),
        "Owner passkeys require --owner-accounts and a TLS certificate for the exact origin (localhost in loopback mode)."
    );
    ensure!(
        !native_auth_proxy
            || (access_socket.is_some()
                && team_accounts
                && owner_accounts.is_some()
                && owner_totp_key.is_some()),
        "Native proxy requires private TLS and Lauren team accounts"
    );
    let offer_setup = setup && file.is_none();
    let file = match file {
        Some(file) => file,
        None if setup => {
            let home = bootstrap::home_directory()?;
            if !home.join("lauren.toml").exists() {
                bootstrap::init_directory(&home)?;
            }
            home.join("lauren.toml")
        }
        None => bootstrap::default_settings(),
    };
    let file = settings_store::path(file).context("no settings directory; use lauren setup")?;
    ensure!(
        !private_bearer || (access_socket.is_none() && owner_accounts.is_none() && !team_accounts),
        "--private-bearer is a separate loopback-only testing mode"
    );
    let auto_browser = setup
        && !init_cert
        && !private_bearer
        && access_socket.is_none()
        && owner_accounts.is_none()
        && !team_accounts;
    if auto_browser {
        let (dir, claim, key) = account_auth::prepare_local_browser_accounts(&file)?;
        owner_accounts = Some(dir);
        owner_bootstrap_key = Some(claim);
        owner_totp_key = Some(key);
        team_accounts = true;
    }
    let mut local_claim = None;
    ensure!(
        (owner_bootstrap_key.is_none() && owner_totp_key.is_none()) || owner_accounts.is_some(),
        "Owner keys require --owner-accounts"
    );
    ensure!(
        !team_accounts || (owner_accounts.is_some() && owner_totp_key.is_some()),
        "--team-accounts requires --owner-accounts and --owner-totp-key"
    );
    let mut accounts = if let Some(directory) = owner_accounts {
        let state = file
            .parent()
            .context("Settings directory unavailable.")?
            .canonicalize()?;
        ensure!(
            directory.is_absolute()
                && directory.canonicalize()? == directory
                && !directory.starts_with(state),
            "Owner accounts require a canonical private directory outside Lauren settings and backups."
        );
        let store = account_auth::AccountStore::open(&directory.join("owners.sqlite3"))?;
        if auto_browser && !store.has_owner()? {
            local_claim = owner_bootstrap_key
                .as_deref()
                .map(account_auth::browser_claim)
                .transpose()?;
        }
        let bootstrap = owner_bootstrap_key
            .as_deref()
            .map(account_auth::BootstrapKey::from_file)
            .transpose()?;
        ensure!(
            store.has_owner()? || bootstrap.is_some(),
            "Configure an owner bootstrap key for first enrollment."
        );
        let totp_key = owner_totp_key
            .as_deref()
            .map(account_auth::TotpKey::from_file)
            .transpose()?;
        ensure!(
            !store.totp_enabled()? || totp_key.is_some(),
            "Active TOTP requires the original private --owner-totp-key."
        );
        Some(Arc::new(PortalAccounts {
            store,
            bootstrap,
            totp_key,
            team: team_accounts,
            passkeys: None,
            kdf: Arc::new(Semaphore::new(2)),
        }))
    } else {
        None
    };
    ensure!(
        file.is_file(),
        "no settings file; use lauren setup or provide --config PATH"
    );
    let (cert, key_file) = match (cert, key_file) {
        (Some(cert), Some(key)) if !init_cert => (cert, key),
        (Some(_), Some(_)) => {
            bail!("--init-cert generates a local certificate; omit --cert and --key")
        }
        (None, None) => tls::ensure_local(&file)?,
        _ => bail!("--cert and --key must be supplied together"),
    };
    let identity = tls::load(&cert, &key_file)?;
    if init_cert {
        println!(
            "Certificate: {}
SHA-256: {}",
            cert.display(),
            identity.sha256
        );
        return Ok(());
    }
    let access_jwt = match (access_team, access_aud) {
        (Some(team), Some(aud)) => Some(access_jwt::Verifier::connect(&team, &aud).await?),
        _ => None,
    };
    let (listener, authority, origin, auth, token) =
        if let (Some(socket), Some((authority, origin))) = (access_socket, access_origin) {
            (
                Listener::Access(access::Socket::bind(&socket)?),
                authority,
                origin,
                if native_auth_proxy {
                    Authorization::NativeAuthProxy
                } else {
                    Authorization::AccessProxy
                },
                None,
            )
        } else {
            let port = port.unwrap_or(PORT);
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                .await
                .with_context(|| format!("cannot bind portal to 127.0.0.1:{port}"))?;
            let local = listener.local_addr()?;
            let authority = if owner_passkeys {
                format!("localhost:{}", local.port())
            } else {
                local.to_string()
            };
            let origin = format!("https://{authority}");
            let random = SystemRandom::new();
            let token = zeroize::Zeroizing::new(crate::portal::token(&random)?);
            let key = hmac::Key::generate(hmac::HMAC_SHA256, &random)
                .map_err(|_| anyhow::anyhow!("cannot initialize portal authorization"))?;
            let credential = hmac::sign(&key, token.as_bytes());
            (
                Listener::Local(listener),
                authority,
                origin,
                Authorization::Local(Box::new(LocalAuthorization { key, credential })),
                Some(token),
            )
        };
    if owner_passkeys {
        Arc::get_mut(accounts.as_mut().context("Missing owner accounts.")?)
            .context("Owner accounts already active.")?
            .passkeys = Some(owner_passkey::OwnerPasskeys::new(&origin)?);
    }
    let queued = jobs::Jobs::open(&file).await?;
    let app = Arc::new(App {
        path: file,
        authority,
        origin,
        terminal: terminal::Terminal::from_env(matches!(auth, Authorization::Local(_)))?,
        auth,
        pairing: Default::default(),
        telegram_connect: Default::default(),
        gateway: Default::default(),
        webhooks: Default::default(),
        jobs: queued,
        offer_setup,
        accounts,
        audit: audit::Audit::from_env()?,
        vault_checks: Arc::new(Semaphore::new(2)),
        mcp_oauth: Default::default(),
        access_jwt,
    });
    if app.accounts.is_some() {
        if let Some(code) = local_claim.take() {
            println!("{}/#claim={}", app.origin, code.as_str());
        } else {
            println!("{}/", app.origin);
        }
        eprintln!(
            "Open the Lauren owner sign-in page. Cloudflare Access still applies on the trusted socket."
        );
    } else if let Some(token) = &token {
        println!("{}/#{}", app.origin, token.as_str());
        eprintln!("Open the private URL above. Ctrl+C stops the portal. Do not share the URL.");
    } else {
        println!("{}", app.origin);
        eprintln!("Portal accepts only the trusted Access connector on its private socket.");
    }
    std::io::stdout().flush()?;
    eprintln!(
        "TLS certificate: {}\nSHA-256: {}",
        cert.display(),
        identity.sha256
    );
    drop(token);
    let jobs = Arc::new(Semaphore::new(32));
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let shutdown = async {
        tokio::select! { result = tokio::signal::ctrl_c() => result, _ = term.recv() => Ok(()) }
    };
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            result = &mut shutdown => {
                result?;
                tokio::join!(app.pairing.cancel(), app.gateway.shutdown(), app.webhooks.shutdown());
                return Ok(());
            }
            connection = async {
                match &listener {
                    Listener::Local(listener) => {
                        let (stream, _) = listener.accept().await?;
                        if let Ok(slot) = jobs.clone().try_acquire_owned() {
                            spawn_connection(stream, app.clone(), identity.acceptor.clone(), slot);
                        }
                    }
                    Listener::Access(socket) => {
                        let (stream, _) = socket.listener.accept().await?;
                        if socket.allowed_peer(&stream)
                            && let Ok(slot) = jobs.clone().try_acquire_owned()
                        {
                            spawn_connection(stream, app.clone(), identity.acceptor.clone(), slot);
                        }
                    }
                }
                Ok::<_, std::io::Error>(())
            } => connection?,
        }
    }
}

fn spawn_connection<S>(
    stream: S,
    app: Arc<App>,
    acceptor: tokio_rustls::TlsAcceptor,
    slot: OwnedSemaphorePermit,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let proxy = matches!(
        app.auth,
        Authorization::AccessProxy | Authorization::NativeAuthProxy
    );
    tokio::spawn(async move {
        let _slot = slot;
        let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream)).await
        else {
            return;
        };
        let service = service_fn(move |request| {
            let app = app.clone();
            async move { Ok::<_, std::convert::Infallible>(app.handle(request).await) }
        });
        let mut server = http1::Builder::new();
        server
            .keep_alive(false)
            .timer(TokioTimer::new())
            .header_read_timeout(Duration::from_secs(5))
            .max_headers(if proxy { 64 } else { 32 })
            .max_buf_size(32768);
        let _ = tokio::time::timeout(
            Duration::from_secs(80),
            server
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades(),
        )
        .await;
    });
}
fn token(random: &SystemRandom) -> Result<String> {
    let mut bytes = zeroize::Zeroizing::new([0u8; 32]);
    random
        .fill(&mut *bytes)
        .map_err(|_| anyhow::anyhow!("random generator unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
type Reply = Response<UnsyncBoxBody<Bytes, std::convert::Infallible>>;
fn respond(code: StatusCode, mime: &'static str, content: impl Into<Bytes>) -> Reply {
    response_headers(code, mime)
        .body(Full::new(content.into()).boxed_unsync())
        .expect("static response headers")
}
fn response_headers(code: StatusCode, mime: &'static str) -> hyper::http::response::Builder {
    Response::builder().status(code)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("X-Frame-Options", "DENY")
        .header("Referrer-Policy", "no-referrer")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
}
fn streaming_reply(path: PathBuf, turn: chat::Turn) -> Reply {
    use tokio::sync::mpsc;
    let (sender, receiver) = mpsc::channel::<Bytes>(256);
    tokio::spawn(async move {
        let events = sender.clone();
        let mut review = turn.format_review();
        let result = tokio::select! {
            result = chat::run(path, turn, Some(|event: chat::StreamEvent<'_>| {
                let event = match event {
                    chat::StreamEvent::Delta(content) => {
                        if let Some(review) = &mut review {
                            review.observe(content);
                        }
                        json!({"delta":content})
                    }
                    chat::StreamEvent::Decision(state) =>
                        json!({"activity":{"id":"decision-check","state":state}}),
                };
                events.try_send(Bytes::from(format!("{event}\n")))
                    .map_err(|_| anyhow::anyhow!("Browser stream cannot keep up."))?;
                Ok(())
            })) => result,
            _ = sender.closed() => return,
        };
        let event = match result {
            Ok(result) => {
                let mut done = json!({"done":true,"usage":result.usage,"memory_sources":result.memory_sources,"note_sources":result.note_sources});
                if let Some(review) = review {
                    done["review"] = review.finish();
                }
                done
            }
            Err(error) => json!({"error":error.to_string()}),
        };
        let _ = sender.send(Bytes::from(format!("{event}\n"))).await;
    });
    let stream = futures_util::stream::unfold(receiver, |mut rx| async move {
        rx.recv().await.map(|next| (Ok(Frame::data(next)), rx))
    });
    response_headers(StatusCode::OK, "application/x-ndjson; charset=utf-8")
        .body(StreamBody::new(stream).boxed_unsync())
        .expect("static response headers")
}
fn data(code: StatusCode, v: Value) -> Reply {
    respond(code, "application/json", v.to_string())
}
fn error(code: StatusCode, message: &str) -> Reply {
    data(code, json!({"error":message}))
}
impl App {
    /// Points a chat turn that asks for notes at the profile workspace, the
    /// same folder and exclusions File Explorer uses.
    fn chat_notes(&self, turn: &mut chat::Turn) -> Option<Reply> {
        if !turn.wants_notes() {
            return None;
        }
        let Some(accounts) = &self.accounts else {
            return Some(error(
                StatusCode::NOT_FOUND,
                "Notes in Chat need owner accounts and File Explorer.",
            ));
        };
        match workspace_portal::files_root(accounts, &self.path, turn.notes_profile()) {
            Ok(Ok((root, protected))) => {
                turn.set_notes_root(root, protected);
                None
            }
            Ok(Err(reply)) => Some(reply),
            Err(_) => Some(error(StatusCode::SERVICE_UNAVAILABLE, "Notes unavailable.")),
        }
    }
    // The owner terminal's WebSocket. It is only offered on the native
    // loopback portal with the audit spool active, to the exact origin, and
    // never through a forwarding proxy.
    async fn terminal_stream(&self, req: Request<Incoming>) -> Reply {
        let header = |key| req.headers().get(key).and_then(|v| v.to_str().ok());
        let forwarded = [
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-forwarded-proto",
            "cf-connecting-ip",
        ]
        .iter()
        .any(|name| req.headers().contains_key(*name));
        let Some(accounts) = &self.accounts else {
            return error(StatusCode::NOT_FOUND, "Private terminal unavailable.");
        };
        if !matches!(self.auth, Authorization::Local(_)) || self.audit.is_none() || forwarded {
            return error(StatusCode::NOT_FOUND, "Private terminal unavailable.");
        }
        if header("origin") != Some(&*self.origin) {
            return error(StatusCode::FORBIDDEN, "Use the signed-in Lauren page.");
        }
        let session = account_cookie(req.headers()).map(zeroize::Zeroizing::new);
        self.terminal
            .stream(Arc::clone(accounts), session, req)
            .await
    }

    async fn handle(&self, req: Request<Incoming>) -> Reply {
        let Some(sink) = &self.audit else {
            return self.handle_request(req, None).await;
        };
        let Some(action) = audit::classify(req.uri().path()) else {
            return self.handle_request(req, None).await;
        };
        if req.method() != hyper::Method::POST {
            return self.handle_request(req, None).await;
        }
        let Ok(mut event) = sink.event(action) else {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Security audit is unavailable.",
            );
        };
        let response = self.handle_request(req, Some(&mut event)).await;
        let status = response.status();
        if !status.is_success() || event.success {
            // Never change the outcome of a mutation that has already run.
            // Missing results are detectable from the committed attempt records.
            sink.record(&event, "result", Some(status.as_u16())).await;
        }
        response
    }

    async fn handle_request(
        &self,
        req: Request<Incoming>,
        event: Option<&mut audit::Event>,
    ) -> Reply {
        let header = |key| req.headers().get(key).and_then(|v| v.to_str().ok());
        let proxy = matches!(self.auth, Authorization::AccessProxy);
        if header("host") != Some(&*self.authority) || req.uri().authority().is_some() {
            return error(
                StatusCode::FORBIDDEN,
                if proxy {
                    "Open the configured HTTPS URL and sign in through Cloudflare Access."
                } else {
                    "Open the private 127.0.0.1 URL printed by Lauren."
                },
            );
        }
        // Access returns the browser here after deleting its session cookie.
        // Serve only a fixed public sign-in link, not the application or any
        // API. No query input is reflected or used to choose a destination.
        if proxy
            && req.method() == hyper::Method::GET
            && req.uri().path() == "/"
            && req.uri().query() == Some("__cf_access_message=logged_out")
        {
            return respond(
                StatusCode::OK,
                "text/html; charset=utf-8",
                r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Signed out · Lauren</title><h1>Signed out</h1><p><a href="/">Sign in to Lauren</a></p></html>"#,
            );
        }
        if req.method() == hyper::Method::GET
            && req.uri().path() == "/oauth/mcp/callback"
            && self.accounts.is_some()
        {
            // An inert document loads first; codes never appear in rendered HTML.
            // SameSite=Strict still applies to the subsequent authenticated POST.
            return respond(
                StatusCode::OK,
                "text/html; charset=utf-8",
                include_str!("mcp-callback.html"),
            );
        }
        if req.uri().query().is_some() {
            return error(StatusCode::FORBIDDEN, "This URL is not available.");
        }
        if proxy && !access::has_assertion(header("cf-access-jwt-assertion")) {
            return error(StatusCode::FORBIDDEN, "Sign in through Cloudflare Access.");
        }
        if proxy && let Some(verifier) = &self.access_jwt {
            let assertion = header("cf-access-jwt-assertion")
                .unwrap_or_default()
                .to_owned();
            if !verifier.verify(&assertion).await {
                return error(StatusCode::FORBIDDEN, "Sign in through Cloudflare Access.");
            }
        }
        if req.method() == hyper::Method::GET
            && req.uri().path() == "/api/workspace/terminal/stream"
        {
            return self.terminal_stream(req).await;
        }
        if req.method() == hyper::Method::GET {
            let path = req.uri().path();
            // Read-only note links. The token is the whole secret, so only a
            // well formed one reaches the share list.
            if let Some(token) = path.strip_prefix("/s/") {
                return match &self.accounts {
                    Some(_) if note_share::token_valid(token) => note_share::shared_reply(
                        StatusCode::OK,
                        "text/html; charset=utf-8",
                        include_str!("share.html").to_owned(),
                    ),
                    _ => error(StatusCode::NOT_FOUND, "Not found"),
                };
            }
            if let Some(token) = path.strip_prefix("/api/share/") {
                return match &self.accounts {
                    Some(accounts) if note_share::token_valid(token) => {
                        note_share::read(Arc::clone(accounts), self.path.clone(), token.to_owned())
                            .await
                    }
                    _ => error(
                        StatusCode::NOT_FOUND,
                        "This link has expired or was removed.",
                    ),
                };
            }
            return match path {
                "/" | "/login" | "/register" => {
                    let root = match (proxy, self.accounts.is_some()) {
                        (true, true) => {
                            r#"<html lang="en" data-access-proxy="true" data-owner-accounts="true">"#
                        }
                        (true, false) => r#"<html lang="en" data-access-proxy="true">"#,
                        (false, true) => r#"<html lang="en" data-owner-accounts="true">"#,
                        (false, false) => r#"<html lang="en">"#,
                    };
                    respond(
                        StatusCode::OK,
                        "text/html; charset=utf-8",
                        include_str!("index.html").replacen(r#"<html lang="en">"#, root, 1),
                    )
                }
                "/style.css" => respond(
                    StatusCode::OK,
                    "text/css; charset=utf-8",
                    include_str!("style.css"),
                ),
                "/voice-ui.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("voice-ui.js"),
                ),
                "/voice-worklet.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("voice-worklet.js"),
                ),
                "/chat-markdown.js" => respond(
                    StatusCode::OK,
                    "application/javascript; charset=utf-8",
                    include_str!("chat-markdown.js"),
                ),
                "/command-palette.js" => respond(
                    StatusCode::OK,
                    "application/javascript; charset=utf-8",
                    include_str!("command-palette.js"),
                ),
                "/chat-workspace.js" => respond(
                    StatusCode::OK,
                    "application/javascript; charset=utf-8",
                    include_str!("chat-workspace.js"),
                ),
                "/chat-archive.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("chat-archive.js"),
                ),
                "/mcp-callback.js" if self.accounts.is_some() => respond(
                    StatusCode::OK,
                    "application/javascript; charset=utf-8",
                    include_str!("mcp-callback.js"),
                ),
                "/workspace-files.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("workspace-files.js"),
                ),
                "/workspace-notes.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("workspace-notes.js"),
                ),
                "/vendor/xterm.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("vendor/xterm/xterm.js"),
                ),
                "/vendor/xterm-fit.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("vendor/xterm/addon-fit.js"),
                ),
                "/vendor/xterm.css" => respond(
                    StatusCode::OK,
                    "text/css; charset=utf-8",
                    include_str!("vendor/xterm/xterm.css"),
                ),
                "/terminal-style-shim.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("terminal-style-shim.js"),
                ),
                "/workspace-vault.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("workspace-vault.js"),
                ),
                "/owner-terminal.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("owner-terminal.js"),
                ),
                "/member-tasks.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("member-tasks.js"),
                ),
                "/task-workspace.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("task_workspace.js"),
                ),
                "/share.js" if self.accounts.is_some() => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("share.js"),
                ),
                "/app.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    concat!(
                        include_str!("app/01-core.js"),
                        include_str!("app/02-mcp.js"),
                        include_str!("app/03-profile.js"),
                        include_str!("app/04-models.js"),
                        include_str!("app/05-channels.js"),
                        include_str!("app/06-chat.js"),
                        include_str!("app/07-tasks.js"),
                        include_str!("app/08-memory.js"),
                        include_str!("app/09-operations.js"),
                        include_str!("app/10-accounts.js"),
                        include_str!("app/11-inspector.js"),
                    ),
                ),
                _ => error(StatusCode::NOT_FOUND, "Not found"),
            };
        }
        let authorized = match &self.auth {
            Authorization::AccessProxy => true,
            Authorization::NativeAuthProxy => self.accounts.as_ref().is_some_and(|a| a.team),
            Authorization::Local(local) => {
                self.accounts.is_some()
                    || header("authorization")
                        .and_then(|h| h.strip_prefix("Bearer "))
                        .is_some_and(|t| {
                            t.len() == 64
                                && hmac::verify(&local.key, t.as_bytes(), local.credential.as_ref())
                                    .is_ok()
                        })
            }
        };
        if req.method() != hyper::Method::POST
            || header("origin") != Some(&*self.origin)
            || !authorized
        {
            return error(
                StatusCode::FORBIDDEN,
                if proxy {
                    "Use the signed-in Lauren page to send requests."
                } else {
                    "Reopen the private URL printed by Lauren."
                },
            );
        }
        if header("content-type") != Some("application/json") {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON is required.");
        }
        let route = req.uri().path().to_owned();
        let terminal_route = route.starts_with("/api/workspace/terminal/");
        if terminal_route
            && (!matches!(self.auth, Authorization::Local(_))
                || self.audit.is_none()
                || [
                    "forwarded",
                    "x-forwarded-for",
                    "x-forwarded-host",
                    "x-forwarded-proto",
                    "cf-connecting-ip",
                ]
                .iter()
                .any(|name| req.headers().contains_key(*name)))
        {
            return error(StatusCode::NOT_FOUND, "Private terminal unavailable.");
        }
        let account_route = matches!(
            route.as_str(),
            "/api/account/status"
                | "/api/account/login"
                | "/api/account/register"
                | "/api/account/logout"
                | "/api/account/password"
                | "/api/account/totp/begin"
                | "/api/account/totp/confirm"
                | "/api/account/totp/disable"
                | "/api/account/passkey/register/begin"
                | "/api/account/passkey/register/finish"
                | "/api/account/passkey/activate"
                | "/api/account/passkey/login/begin"
                | "/api/account/passkey/login/finish"
                | "/api/account/passkey/remove"
                | "/api/team/admin"
                | "/api/team/enroll"
                | "/api/team/workspace"
                | "/api/workspace/notes"
                | "/api/workspace/files"
                | "/api/workspace/share"
                | "/api/workspace/tasks"
        ) || terminal_route;
        let passkey_route = route.starts_with("/api/account/passkey/");
        let passkey_attempt = passkey_route
            .then(|| named_cookie(req.headers(), PASSKEY_COOKIE))
            .flatten()
            .and_then(|token| hex32(&token));
        let session = match self.accounts {
            Some(_) => account_cookie(req.headers()).map(zeroize::Zeroizing::new),
            None => None,
        };
        if let Some(accounts) = &self.accounts
            && !account_route
        {
            let accounts = Arc::clone(accounts);
            let accepted = if let Some(session) = session.clone() {
                tokio::task::spawn_blocking(move || accounts.store.authenticate(&session))
                    .await
                    .unwrap_or_else(|_| anyhow::bail!("Owner sessions unavailable."))
            } else {
                Ok(false)
            };
            match accepted {
                Ok(true) => (),
                Ok(false) => {
                    return data(
                        StatusCode::UNAUTHORIZED,
                        json!({"error":"Sign in to Lauren.","code":"owner_session_required"}),
                    );
                }
                Err(_) => {
                    return error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Owner sessions unavailable.",
                    );
                }
            }
        }
        let voice_upload = route == "/api/voice/transcribe";
        // File uploads and large edits get a bigger body only from a signed-in
        // owner or member, so an anonymous client still gets the small limit.
        let files_body = route == "/api/workspace/files"
            && match (&self.accounts, session.clone()) {
                (Some(accounts), Some(session)) => {
                    let accounts = Arc::clone(accounts);
                    tokio::task::spawn_blocking(move || accounts.store.audit_actor(&session))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .flatten()
                        .is_some_and(|(kind, _)| matches!(kind, "owner_account" | "member"))
                }
                _ => false,
            };
        let Ok(Ok(body)) = tokio::time::timeout(
            Duration::from_secs(if files_body {
                30
            } else if voice_upload {
                8
            } else {
                4
            }),
            Limited::new(
                req.into_body(),
                if voice_upload {
                    3_000_000
                } else if files_body {
                    workspace_portal::FILES_REQUEST_LIMIT
                } else if route == "/api/chat/sync" && self.accounts.is_some() {
                    chat_sync::REQUEST_LIMIT
                } else if matches!(route.as_str(), "/api/chat" | "/api/chat/stream") {
                    chat::CHAT_REQUEST_LIMIT
                } else if route == "/api/workspace/notes" {
                    420_000
                } else if route == "/api/workspace/tasks" {
                    30_000
                } else if route == "/api/knowledge" {
                    550_000
                } else if passkey_route {
                    65536
                } else if account_route {
                    8192
                } else {
                    65536
                },
            )
            .collect(),
        )
        .await
        else {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request too large or too slow.",
            );
        };
        let Ok(body) = serde_json::from_slice::<Value>(&body.to_bytes()) else {
            return error(StatusCode::BAD_REQUEST, "Invalid request.");
        };
        if let (Some(sink), Some(event)) = (&self.audit, event) {
            event.read_body(sink, &body);
            let mut audit_claim = false;
            if let Some(accounts) = &self.accounts {
                event.actor_kind = "unauthenticated";
                if let Some(cookie) = session.clone() {
                    let accounts = Arc::clone(accounts);
                    let actor =
                        tokio::task::spawn_blocking(move || accounts.store.audit_actor(&cookie))
                            .await;
                    match actor {
                        Ok(Ok(Some((kind, username)))) => {
                            event.actor_kind = kind;
                            event.principal = sink.principal(&username);
                        }
                        Ok(Ok(None)) => (),
                        _ if event.required => {
                            return error(
                                StatusCode::SERVICE_UNAVAILABLE,
                                "Security audit identity unavailable.",
                            );
                        }
                        _ => (),
                    }
                }
                if event.action == "owner.claim"
                    && accounts.bootstrap.as_ref().is_some_and(|key| {
                        body.get("setup_code")
                            .and_then(Value::as_str)
                            .is_some_and(|code| key.accepts(code))
                    })
                {
                    let accounts = Arc::clone(accounts);
                    audit_claim =
                        match tokio::task::spawn_blocking(move || accounts.store.has_owner()).await
                        {
                            Ok(Ok(has_owner)) => !has_owner,
                            _ => {
                                return error(
                                    StatusCode::SERVICE_UNAVAILABLE,
                                    "Owner enrollment unavailable.",
                                );
                            }
                        };
                }
            } else {
                event.actor_kind = "legacy_portal";
            }
            // Route handlers still authorize independently; do not grant a
            // principal anything here. This admits only plausible mutations
            // to the reserved durable audit lane.
            let protected_write = if !account_route {
                true // Existing owner/bearer + origin gates above already passed.
            } else {
                match route.as_str() {
                    "/api/account/register" => audit_claim,
                    "/api/team/admin" => event.actor_kind == "owner_account",
                    "/api/team/enroll" => matches!(
                        (event.actor_kind, event.action),
                        ("member_password_setup", "member.password.rotate")
                            | ("member_mfa_setup", "member.mfa.confirm")
                    ),
                    _ => event.actor_kind == "owner_account",
                }
            };
            if event.required && protected_write {
                if route == "/api/team/enroll" && !sink.admit_enrollment(event.principal.as_deref())
                {
                    return error(
                        StatusCode::TOO_MANY_REQUESTS,
                        "Wait before trying account enrollment again.",
                    );
                }
                if !sink.record(event, "attempt", None).await {
                    return error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "No change was made because the security audit spool is unavailable.",
                    );
                }
                event.attempted = true;
            }
        }
        if account_route {
            return match &self.accounts {
                Some(accounts) if terminal_route => {
                    self.terminal
                        .handle(Arc::clone(accounts), &route, session, body)
                        .await
                }
                Some(accounts) if route == "/api/workspace/files" => {
                    workspace_portal::files(Arc::clone(accounts), self.path.clone(), session, body)
                        .await
                }
                Some(accounts) if route == "/api/workspace/share" => {
                    note_share::handle(Arc::clone(accounts), self.path.clone(), session, body).await
                }
                Some(accounts) if route == "/api/workspace/tasks" => {
                    member_tasks::handle(Arc::clone(accounts), self.path.clone(), session, body)
                        .await
                }
                Some(accounts) if route == "/api/workspace/notes" => {
                    workspace_portal::notes(Arc::clone(accounts), self.path.clone(), session, body)
                        .await
                }
                Some(accounts) if route.starts_with("/api/team/") && accounts.team => {
                    team_portal::handle(
                        Arc::clone(accounts),
                        self.path.clone(),
                        &route,
                        session,
                        body,
                    )
                    .await
                }
                Some(_) if route.starts_with("/api/team/") => {
                    error(StatusCode::NOT_FOUND, "Team accounts unavailable.")
                }
                Some(accounts) if passkey_route => {
                    passkey_api(Arc::clone(accounts), &route, session, passkey_attempt, body).await
                }
                Some(accounts) => owner_api(Arc::clone(accounts), &route, session, body).await,
                None => error(StatusCode::NOT_FOUND, "Owner accounts are not enabled."),
            };
        }
        if route == "/api/usage" {
            let Some(name) = body["name"].as_str().map(str::to_owned) else {
                return error(StatusCode::BAD_REQUEST, "Choose a profile.");
            };
            let path = self.path.clone();
            return match tokio::task::spawn_blocking(move || usage::summary(&path, &name)).await {
                Ok(Ok(totals)) => data(StatusCode::OK, json!(totals)),
                _ => error(StatusCode::SERVICE_UNAVAILABLE, "Usage unavailable."),
            };
        }
        if matches!(&*route, "/api/voice/transcribe" | "/api/voice/speak") {
            use crate::voice::{PortalSpeechReply, portal_speech};
            return match portal_speech(self.path.clone(), voice_upload, body).await {
                Ok(PortalSpeechReply::Transcript(text)) => {
                    data(StatusCode::OK, json!({"text":text}))
                }
                Ok(PortalSpeechReply::Audio(bytes)) => respond(StatusCode::OK, "audio/wav", bytes),
                Err(error_value) if error_value.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &error_value.to_string())
                }
                Err(error_value) => error(StatusCode::BAD_REQUEST, &error_value.to_string()),
            };
        }
        if route == "/api/chat/sync" {
            if self.accounts.is_none() {
                return error(
                    StatusCode::NOT_FOUND,
                    "Owner accounts are required for server chat storage.",
                );
            }
            let path = self.path.clone();
            return match tokio::task::spawn_blocking(move || chat_sync::dispatch(&path, body)).await
            {
                Ok(Ok(result)) => data(StatusCode::OK, result),
                Ok(Err(failure)) => {
                    use chat_sync::Rejected;
                    match failure.downcast_ref::<Rejected>() {
                        Some(rejected) => {
                            let (code, detail) = match rejected {
                                Rejected::Missing => (StatusCode::NOT_FOUND, "chat_sync_missing"),
                                Rejected::Conflict => (StatusCode::CONFLICT, "chat_sync_conflict"),
                                Rejected::Full => (StatusCode::CONFLICT, "chat_sync_full"),
                                Rejected::Invalid => (StatusCode::BAD_REQUEST, "chat_sync_invalid"),
                            };
                            data(code, json!({"error":rejected.to_string(),"code":detail}))
                        }
                        None => error(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "Server chat storage is unavailable.",
                        ),
                    }
                }
                Err(_) => error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Server chat storage is unavailable.",
                ),
            };
        }
        if route == "/api/chat/whatsapp-activity" {
            let Some(name) = body["name"].as_str().map(str::to_owned) else {
                return error(StatusCode::BAD_REQUEST, "Choose a profile.");
            };
            let path = self.path.clone();
            return match tokio::task::spawn_blocking(move || {
                crate::whatsapp::recent_activity(&path, &name)
            })
            .await
            {
                Ok(Ok(activity)) => data(StatusCode::OK, json!(activity)),
                _ => error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "WhatsApp activity unavailable.",
                ),
            };
        }
        if route == "/api/skills/learning" {
            let path = self.path.clone();
            return match tokio::task::spawn_blocking(move || skill_learning::dispatch(&path, body))
                .await
            {
                Ok(Ok(result)) => data(StatusCode::OK, result),
                Ok(Err(e)) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Ok(Err(e)) => error(StatusCode::BAD_REQUEST, &e.to_string()),
                Err(_) => error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Skill learning unavailable.",
                ),
            };
        }
        if route == "/api/chat/stream" {
            return match serde_json::from_value(body) {
                Ok(mut turn) => match self.chat_notes(&mut turn) {
                    Some(reply) => reply,
                    None => streaming_reply(self.path.clone(), turn),
                },
                Err(_) => error(StatusCode::BAD_REQUEST, "Invalid chat request."),
            };
        }
        if matches!(
            route.as_str(),
            "/api/chat"
                | "/api/gateway"
                | "/api/chat/jobs"
                | "/api/chat/jobs/start"
                | "/api/chat/jobs/schedule"
                | "/api/chat/jobs/plan"
                | "/api/chat/jobs/cancel"
                | "/api/chat/handoffs"
                | "/api/chat/prepared"
                | "/api/chat/prepared/review"
        ) {
            let result = if route == "/api/chat" {
                match serde_json::from_value::<chat::Turn>(body) {
                    Ok(mut turn) => {
                        if let Some(reply) = self.chat_notes(&mut turn) {
                            return reply;
                        }
                        chat::answer(self.path.clone(), turn)
                            .await
                            .map(|reply| json!({"reply":reply}))
                    }
                    Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid chat request."),
                }
            } else {
                match route.as_str() {
                    "/api/chat/jobs" => {
                        let path = self.path.clone();
                        let ledger = self.jobs.clone();
                        tokio::task::spawn_blocking(move || ledger.list(&path, body))
                            .await
                            .map_err(anyhow::Error::from)
                            .and_then(|result| result)
                    }
                    "/api/chat/jobs/start" => self.jobs.start(self.path.clone(), body).await,
                    "/api/chat/jobs/schedule" => self.jobs.schedule(self.path.clone(), body).await,
                    "/api/chat/jobs/plan" => self.jobs.plan(self.path.clone(), body).await,
                    "/api/chat/jobs/cancel" => self.jobs.cancel(self.path.clone(), body).await,
                    "/api/chat/prepared" | "/api/chat/prepared/review" => {
                        let path = self.path.clone();
                        let ledger = self.jobs.clone();
                        let review = route.ends_with("/review");
                        tokio::task::spawn_blocking(move || {
                            if review {
                                ledger.review(&path, body)
                            } else {
                                ledger.prepared(&path, body)
                            }
                        })
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result)
                    }
                    "/api/chat/handoffs" => {
                        let path = self.path.clone();
                        tokio::task::spawn_blocking(move || jobs::handoffs(&path, body))
                            .await
                            .unwrap_or_else(|_| {
                                Err(anyhow::anyhow!("Handoff metadata unavailable."))
                            })
                    }
                    _ => self.gateway.handle(&self.path, body).await,
                }
            };
            return match result {
                Ok(result) => data(StatusCode::OK, result),
                Err(e) if route == "/api/gateway" && e.is::<gateway::VaultRequired>() => data(
                    StatusCode::BAD_REQUEST,
                    json!({"error":e.to_string(),"code":"gateway_vault_required"}),
                ),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        if route == "/api/setup/models" {
            let Ok(request) = serde_json::from_value(body) else {
                return error(StatusCode::BAD_REQUEST, "Invalid model catalog request.");
            };
            return match models::preview(self.path.clone(), request).await {
                Ok(models) => data(StatusCode::OK, json!({"models":models})),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        if route == "/api/chat/billing" {
            let Ok(request) = serde_json::from_value(body) else {
                return error(StatusCode::BAD_REQUEST, "Invalid provider usage request.");
            };
            return match models::billing(self.path.clone(), request).await {
                Ok(usage) => data(StatusCode::OK, usage),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        if route == "/api/chat/models" {
            let Ok(request) = serde_json::from_value(body) else {
                return error(StatusCode::BAD_REQUEST, "Invalid model catalog request.");
            };
            return match models::chat_list(self.path.clone(), request).await {
                Ok(catalog) => data(StatusCode::OK, catalog),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        if route == "/api/models" {
            let Ok(request) = serde_json::from_value(body) else {
                return error(StatusCode::BAD_REQUEST, "Invalid model catalog request.");
            };
            return match models::list(self.path.clone(), request).await {
                Ok(models) => data(StatusCode::OK, json!({"models": models})),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        if route == "/api/webhook/settings" {
            return self.webhooks.handle(&self.path, body).await;
        }
        if route == "/api/telegram/connect" {
            return self.telegram_connect.handle(&self.path, body).await;
        }
        if matches!(&*route, "/api/pair" | "/api/qr" | "/api/cancel") {
            return self.pairing.handle(&route, &self.path, &body).await;
        }
        let file = self.path.clone();
        let offer_setup = self.offer_setup && route == "/api/profiles";
        let vault_check = if matches!(
            route.as_str(),
            "/api/credentials"
                | "/api/secret"
                | "/api/setup/model"
                | "/api/mcp/settings"
                | "/api/mcp/test"
                | "/api/mcp/oauth/begin"
                | "/api/mcp/oauth/finish"
        ) {
            match self.vault_checks.clone().try_acquire_owned() {
                Ok(permit) => Some(permit),
                Err(_) => {
                    return error(
                        StatusCode::TOO_MANY_REQUESTS,
                        "Vault is busy. Try again shortly.",
                    );
                }
            }
        } else {
            None
        };
        if matches!(
            route.as_str(),
            "/api/mcp/oauth/begin" | "/api/mcp/oauth/finish"
        ) {
            let _vault_check = vault_check;
            let Some(session) = session else {
                return error(
                    StatusCode::UNAUTHORIZED,
                    "An owner account is required for OAuth.",
                );
            };
            return match mcp_connect::handle(
                &self.mcp_oauth,
                &self.path,
                &self.origin,
                &route,
                &session,
                body,
            )
            .await
            {
                Ok(value) => data(StatusCode::OK, value),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        if route == "/api/mcp/test" {
            let _vault_check = vault_check;
            return match settings::test_mcp_connection(file, body).await {
                Ok(value) => data(StatusCode::OK, value),
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            };
        }
        match tokio::task::spawn_blocking(move || {
            let _vault_check = vault_check;
            settings::dispatch(&route, &file, body)
        })
        .await
        {
            Ok(result) => match result {
                Ok(mut v) => {
                    if offer_setup {
                        // The installer already seeds this exact configuration before setup.
                        // Compare the current revision, so a configured profile is not interrupted.
                        let starter =
                            settings_store::revision(include_str!("../../starter/lauren.toml"));
                        v["offer_setup"] = json!(v["revision"].as_str() == Some(&starter));
                    }
                    data(StatusCode::OK, v)
                }
                Err(e) if e.is::<settings_store::Stale>() => {
                    error(StatusCode::CONFLICT, &e.to_string())
                }
                Err(e) => error(StatusCode::BAD_REQUEST, &e.to_string()),
            },
            Err(_) => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Settings operation failed.",
            ),
        }
    }
}

struct PortalAccounts {
    team: bool,
    store: account_auth::AccountStore,
    bootstrap: Option<account_auth::BootstrapKey>,
    totp_key: Option<account_auth::TotpKey>,
    passkeys: Option<owner_passkey::OwnerPasskeys>,
    kdf: Arc<Semaphore>,
}

const SESSION_COOKIE: &str = "__Host-LaurenSession";
const PASSKEY_COOKIE: &str = "__Host-LaurenPasskeyAttempt";

fn account_cookie(headers: &hyper::HeaderMap) -> Option<String> {
    named_cookie(headers, SESSION_COOKIE)
}
fn named_cookie(headers: &hyper::HeaderMap, wanted: &str) -> Option<String> {
    let mut value = None;
    for header in headers.get_all("cookie").iter() {
        for pair in header.to_str().ok()?.split(';') {
            if let Some((name, token)) = pair.trim().split_once('=')
                && name == wanted
            {
                if value.is_some()
                    || token.len() != 64
                    || !token
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return None;
                }
                value = Some(token.to_owned());
            }
        }
    }
    value
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerCredentials {
    username: String,
    password: String,
    #[serde(default)]
    setup_code: String,
    #[serde(default)]
    code: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountChange {
    current: String,
    #[serde(default)]
    new_password: String,
    #[serde(default)]
    code: String,
}

fn account_response(session: Option<&str>) -> Reply {
    let (value, age) = match session {
        Some(session) => (session, account_auth::SESSION_MAX_AGE_SECS),
        None => ("", 0),
    };
    let mut response = data(StatusCode::OK, json!({"authenticated":session.is_some()}));
    let cookie = format!(
        "{SESSION_COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={age}"
    );
    response.headers_mut().insert(
        hyper::header::SET_COOKIE,
        cookie.parse().expect("opaque cookie"),
    );
    response
}

async fn owner_api(
    accounts: Arc<PortalAccounts>,
    route: &str,
    session: Option<zeroize::Zeroizing<String>>,
    body: Value,
) -> Reply {
    if route == "/api/account/status" {
        return match tokio::task::spawn_blocking(move || -> Result<_> {
            let authenticated = match session.as_ref() {
                Some(token) => accounts.store.authenticate(token)?,
                None => false,
            };
            if accounts.team
                && !authenticated
                && let Some(token) = session.as_ref()
                && let Some(member) = accounts.store.member(token)?
            {
                return Ok(json!({"authenticated":true,"team":true,"member":member}));
            }
            let mut info = json!({"authenticated":authenticated,"team":accounts.team,
                "registration_open": accounts.bootstrap.is_some() && !accounts.store.has_owner()?});
            if authenticated {
                info["password_changed_at"] = json!(accounts.store.password_changed_at()?);
            }
            if accounts.passkeys.is_some() {
                info["passkey_available"] = json!(true);
                if let Some(token) = session.as_ref()
                    && authenticated
                {
                    let keys = accounts
                        .store
                        .passkey_account(token)?
                        .map(|account| account.records())
                        .transpose()?
                        .unwrap_or_default();
                    info["passkey_enabled"] = json!(!keys.is_empty());
                    info["passkeys"] = json!(
                        keys.iter()
                            .map(owner_passkey::StoredPasskey::public_id)
                            .collect::<Vec<_>>()
                    );
                }
            }
            if accounts.totp_key.is_some() {
                info["totp_available"] = json!(true);
                if authenticated {
                    let enabled = accounts.store.totp_enabled()?;
                    info["totp_enabled"] = json!(enabled);
                }
            }
            Ok(info)
        })
        .await
        {
            Ok(Ok(info)) => data(StatusCode::OK, info),
            _ => error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Owner sessions unavailable.",
            ),
        };
    }
    if route == "/api/account/logout" {
        return match tokio::task::spawn_blocking(move || {
            session.map_or(Ok(()), |token| {
                accounts.store.logout(&token)?;
                if accounts.team {
                    accounts.store.member_logout(&token)?;
                }
                Ok::<_, anyhow::Error>(())
            })
        })
        .await
        {
            Ok(Ok(())) => account_response(None),
            _ => error(StatusCode::SERVICE_UNAVAILABLE, "Could not sign out."),
        };
    }
    if matches!(
        route,
        "/api/account/password"
            | "/api/account/totp/begin"
            | "/api/account/totp/confirm"
            | "/api/account/totp/disable"
    ) {
        let Some(session) = session else {
            return data(
                StatusCode::UNAUTHORIZED,
                json!({"error":"Sign in to Lauren.","code":"owner_session_required"}),
            );
        };
        let Ok(input) = serde_json::from_value::<AccountChange>(body) else {
            return error(StatusCode::BAD_REQUEST, "Invalid account request.");
        };
        let current = zeroize::Zeroizing::new(input.current);
        let new_password = zeroize::Zeroizing::new(input.new_password);
        let code = zeroize::Zeroizing::new(input.code);
        let Ok(permit) = Arc::clone(&accounts.kdf).try_acquire_owned() else {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "Wait for the current account operation.",
            );
        };
        let action = route.to_owned();
        return match tokio::task::spawn_blocking(move || -> Result<_> {
            let _permit = permit;
            if !accounts.store.authenticate(&session)? {
                return Ok(None);
            }
            let proof = accounts
                .totp_key
                .as_ref()
                .map(|key| account_auth::MfaProof { key, code: &code });
            match action.as_str() {
                "/api/account/password" => Ok(accounts
                    .store
                    .change_password(&session, &current, &new_password, proof)?
                    .map(|token| account_response(Some(&zeroize::Zeroizing::new(token))))),
                "/api/account/totp/begin" => {
                    let Some(key) = &accounts.totp_key else {
                        return Ok(None);
                    };
                    Ok(accounts
                        .store
                        .begin_totp(&session, &current, key)?
                        .map(|seed| data(StatusCode::OK, totp_setup_response(seed.as_str()))))
                }
                "/api/account/totp/confirm" | "/api/account/totp/disable" => {
                    let Some(proof) = proof else {
                        return Ok(None);
                    };
                    let token = if action.ends_with("/confirm") {
                        accounts.store.confirm_totp(&session, &current, proof)?
                    } else {
                        accounts.store.disable_totp(&session, &current, proof)?
                    };
                    Ok(token.map(|token| account_response(Some(&zeroize::Zeroizing::new(token)))))
                }
                _ => unreachable!(),
            }
        })
        .await
        {
            Ok(Ok(Some(reply))) => reply,
            Ok(Ok(None)) => error(
                StatusCode::UNAUTHORIZED,
                "Account change rejected. Check the current password, authenticator code, and session.",
            ),
            _ => error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Owner account unavailable.",
            ),
        };
    }
    let register = route == "/api/account/register";
    let Ok(fields) = serde_json::from_value::<OwnerCredentials>(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid account request.");
    };
    let password = zeroize::Zeroizing::new(fields.password);
    let setup = zeroize::Zeroizing::new(fields.setup_code);
    let code = zeroize::Zeroizing::new(fields.code);
    let Ok(permit) = Arc::clone(&accounts.kdf).try_acquire_owned() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Wait for the current sign-in attempt.",
        );
    };
    use account_auth::PasswordLogin;
    match tokio::task::spawn_blocking(move || -> Result<PasswordLogin> {
        let _permit = permit;
        if register && code.is_empty() {
            let Some(key) = &accounts.bootstrap else {
                return Ok(PasswordLogin::Rejected);
            };
            if let Some(token) =
                accounts
                    .store
                    .register(key, &setup, &fields.username, &password)?
            {
                accounts.store.logout(&zeroize::Zeroizing::new(token))?;
                Ok(PasswordLogin::Registered)
            } else {
                Ok(PasswordLogin::Rejected)
            }
        } else if !register && setup.is_empty() {
            if accounts.team && !accounts.store.owner_name_matches(&fields.username)? {
                let Some(key) = &accounts.totp_key else {
                    return Ok(PasswordLogin::Rejected);
                };
                return accounts.store.member_browser_login(
                    &fields.username,
                    &password,
                    &code,
                    key,
                    true,
                );
            }
            let proof = if code.is_empty() {
                None
            } else {
                accounts
                    .totp_key
                    .as_ref()
                    .map(|key| account_auth::MfaProof { key, code: &code })
            };
            accounts.store.browser_password_login(
                &fields.username,
                &password,
                proof,
                accounts.passkeys.is_some(),
                true,
            )
        } else {
            Ok(PasswordLogin::Rejected)
        }
    })
    .await
    {
        Ok(Ok(PasswordLogin::Session(token))) => {
            account_response(Some(&zeroize::Zeroizing::new(token)))
        }
        Ok(Ok(PasswordLogin::Registered)) => data(
            StatusCode::OK,
            json!({"registered":true,"authenticated":false}),
        ),
        Ok(Ok(PasswordLogin::Factor { totp, passkey })) => data(
            StatusCode::OK,
            json!({"authenticated":false,"mfa_required":true,"methods":{"totp":totp,"passkey":passkey}}),
        ),
        Ok(Ok(PasswordLogin::Rejected)) => error(
            StatusCode::UNAUTHORIZED,
            if register {
                "Registration did not complete. Check the setup code and fields."
            } else {
                "Could not sign in. Check your credentials or contact the server operator."
            },
        ),
        _ => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Owner account unavailable.",
        ),
    }
}
fn totp_setup_response(secret: &str) -> Value {
    let uri = zeroize::Zeroizing::new(format!(
        "otpauth://totp/Lauren:Workspace?secret={secret}&issuer=Lauren&digits=6&period=30&algorithm=SHA1"
    ));
    let qr = qrcodegen::QrCode::encode_text(&uri, qrcodegen::QrCodeEcc::Medium)
        .ok()
        .map(|q| {
            (0..q.size())
                .map(|y| {
                    (0..q.size())
                        .map(|x| if q.get_module(x, y) { '1' } else { '0' })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        });
    json!({"secret":secret,"qr":qr,"digits":6,"period":30,"algorithm":"SHA1"})
}

fn hex32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut raw = [0; 32];
    for (i, b) in raw.iter_mut().enumerate() {
        *b = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(raw)
}
fn encoded_token(raw: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut value = String::with_capacity(64);
    for b in raw {
        let _ = write!(value, "{b:02x}");
    }
    value
}
fn passkey_cookie(response: &mut Reply, challenge: Option<&[u8; 32]>) {
    let value = challenge.map(encoded_token).unwrap_or_default();
    let age = if challenge.is_some() { 120 } else { 0 };
    let header = format!(
        "{PASSKEY_COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={age}"
    );
    response.headers_mut().append(
        hyper::header::SET_COOKIE,
        header.parse().expect("opaque attempt cookie"),
    );
}
fn passkey_digest(raw: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, raw)
        .as_ref()
        .try_into()
        .expect("SHA-256 length")
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PasskeyFinish {
    attempt: String,
    #[serde(default)]
    enrollment: String,
    credential: Value,
}

async fn passkey_api(
    accounts: Arc<PortalAccounts>,
    route: &str,
    session: Option<zeroize::Zeroizing<String>>,
    cookie: Option<[u8; 32]>,
    body: Value,
) -> Reply {
    use owner_passkey::Binding;
    use webauthn_rs::prelude::Uuid;

    if accounts.passkeys.is_none() {
        return error(StatusCode::NOT_FOUND, "Passkeys are not configured.");
    }
    let route = route.to_owned();
    let Ok(permit) = Arc::clone(&accounts.kdf).try_acquire_owned() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Wait for the current account operation.",
        );
    };
    let result = tokio::task::spawn_blocking(move || -> Result<Reply> {
        let _permit = permit;
        let engine = accounts
            .passkeys
            .as_ref()
            .context("Passkeys are unavailable.")?;
        match route.as_str() {
            "/api/account/passkey/login/begin" => {
                let primary: OwnerCredentials = serde_json::from_value(body)?;
                let password = zeroize::Zeroizing::new(primary.password);
                ensure!(
                    primary.setup_code.is_empty()
                        && primary.code.is_empty()
                        && matches!(
                            accounts.store.browser_password_login(
                                &primary.username,
                                &password,
                                None,
                                true,
                                false
                            )?,
                            account_auth::PasswordLogin::Factor { passkey: true, .. }
                        ),
                    "Passkey sign-in was rejected."
                );
                let (challenge, _) = accounts
                    .store
                    .begin_passkey_sign_in()?
                    .context("No passkey is available.")?;
                let options = engine.start_sign_in(Binding::SignIn(passkey_digest(&challenge)))?;
                let mut reply = data(StatusCode::OK, serde_json::to_value(options)?);
                passkey_cookie(&mut reply, Some(&challenge));
                Ok(reply)
            }
            "/api/account/passkey/login/finish" => {
                let challenge = cookie.context("Passkey attempt expired.")?;
                let command: PasskeyFinish = serde_json::from_value(body)?;
                ensure!(command.enrollment.is_empty(), "Invalid sign-in request.");
                let acct = accounts
                    .store
                    .passkey_sign_in_account(challenge)?
                    .context("Passkey attempt expired.")?;
                let owner = Uuid::from_bytes(acct.owner_handle);
                let records = acct.records()?;
                let verified = engine.finish_sign_in(
                    &command.attempt,
                    Binding::SignIn(passkey_digest(&challenge)),
                    owner,
                    &serde_json::from_value(command.credential)?,
                    |id| Ok(records.into_iter().find(|key| id == key.credential_id())),
                )?;
                let updated = serde_json::to_vec(&verified)?;
                let token = zeroize::Zeroizing::new(
                    accounts
                        .store
                        .commit_passkey_sign_in(challenge, &updated)?
                        .context("Passkey attempt expired.")?,
                );
                let mut reply = account_response(Some(&token));
                passkey_cookie(&mut reply, None);
                Ok(reply)
            }
            _ => {
                let session = session.context("Sign in first.")?;
                ensure!(accounts.store.authenticate(&session)?, "Sign in first.");
                let enrollment_binding = |nonce: &[u8; 32]| {
                    let context = [session.as_bytes(), nonce.as_slice()].concat();
                    Binding::Enrollment(passkey_digest(&context))
                };
                match route.as_str() {
                    "/api/account/passkey/register/begin" | "/api/account/passkey/remove" => {
                        let mut body = body;
                        let key_id = body.as_object_mut().and_then(|o| o.remove("key_id"));
                        let key_id = key_id
                            .as_ref()
                            .map(|id| id.as_str().context("Invalid passkey ID."))
                            .transpose()?;
                        ensure!(
                            key_id
                                .is_none_or(|id| route.ends_with("/remove") && hex32(id).is_some()),
                            "Invalid passkey ID."
                        );
                        let command: AccountChange = serde_json::from_value(body)?;
                        let current = zeroize::Zeroizing::new(command.current);
                        ensure!(command.new_password.is_empty(), "Invalid passkey request.");
                        let code = zeroize::Zeroizing::new(command.code);
                        let proof = accounts
                            .totp_key
                            .as_ref()
                            .map(|key| account_auth::MfaProof { key, code: &code });
                        if route.ends_with("/remove") {
                            let token = zeroize::Zeroizing::new(
                                accounts
                                    .store
                                    .remove_passkey_by_id(&session, &current, proof, key_id)?
                                    .context("Passkey removal was rejected.")?,
                            );
                            return Ok(account_response(Some(&token)));
                        }
                        let (enrollment, acct) = accounts
                            .store
                            .begin_passkey_enrollment(&session, &current, proof)?
                            .context("Re-authenticate to enroll the passkey.")?;
                        let prior = acct.records()?;
                        let options = engine.start_registration(
                            enrollment_binding(&enrollment),
                            Uuid::from_bytes(acct.owner_handle),
                            "Lauren Owner",
                            &prior,
                        )?;
                        let mut value = serde_json::to_value(options)?;
                        value["enrollment"] = json!(encoded_token(&enrollment));
                        Ok(data(StatusCode::OK, value))
                    }
                    "/api/account/passkey/register/finish" | "/api/account/passkey/activate" => {
                        let command: PasskeyFinish = serde_json::from_value(body)?;
                        let enrollment =
                            hex32(&command.enrollment).context("Invalid passkey enrollment.")?;
                        let binding = enrollment_binding(&enrollment);
                        if route.ends_with("/finish") {
                            let options = engine.finish_registration(
                                &command.attempt,
                                binding,
                                &serde_json::from_value(command.credential)?,
                            )?;
                            let mut value = serde_json::to_value(options)?;
                            value["enrollment"] = json!(encoded_token(&enrollment));
                            return Ok(data(StatusCode::OK, value));
                        }
                        let verified = engine.finish_activation(
                            &command.attempt,
                            binding,
                            &serde_json::from_value(command.credential)?,
                        )?;
                        let token = zeroize::Zeroizing::new(
                            accounts
                                .store
                                .commit_passkey_enrollment(
                                    &session,
                                    enrollment,
                                    &serde_json::to_vec(&verified)?,
                                )?
                                .context("Passkey enrollment expired.")?,
                        );
                        Ok(account_response(Some(&token)))
                    }
                    _ => anyhow::bail!("Unknown passkey route."),
                }
            }
        }
    })
    .await;
    match result {
        Ok(Ok(response)) => response,
        Ok(Err(_)) => error(
            StatusCode::UNAUTHORIZED,
            "Passkey request did not complete. Start again or use your password.",
        ),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "Passkeys are unavailable."),
    }
}
