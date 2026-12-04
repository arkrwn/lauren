mod access;
mod account_auth;
mod automatic_memory;
mod chat;
pub(crate) mod gateway;
mod jobs;
mod knowledge;
mod knowledge_models;
mod models;
mod pairing;
pub(crate) mod private_sql;
mod provider_access;
mod schedule_store;
mod settings;
mod telegram_connect;
mod tls;
mod usage;
mod webhook;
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
}
enum Authorization {
    Local {
        key: hmac::Key,
        credential: hmac::Tag,
    },
    AccessProxy,
}

enum Listener {
    Local(TcpListener),
    Access(access::Socket),
}

pub async fn serve(mut args: impl Iterator<Item = OsString>, setup: bool) -> Result<()> {
    let mut port = None;
    let mut file = None;
    let (mut access_socket, mut access_origin) = (None, None);
    let (mut cert, mut key_file, mut init_cert) = (None, None, false);
    let (mut owner_accounts, mut owner_bootstrap_key) = (None, None);
    while let Some(arg) = args.next() {
        match arg.to_str() {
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
        owner_bootstrap_key.is_none() || owner_accounts.is_some(),
        "--owner-bootstrap-key requires --owner-accounts"
    );
    let accounts = if let Some(directory) = owner_accounts {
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
        let bootstrap = owner_bootstrap_key
            .as_deref()
            .map(account_auth::BootstrapKey::from_file)
            .transpose()?;
        ensure!(
            store.has_owner()? || bootstrap.is_some(),
            "Configure an owner bootstrap key for first enrollment."
        );
        Some(Arc::new(PortalAccounts {
            store,
            bootstrap,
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
    let (listener, authority, origin, auth, token) =
        if let (Some(socket), Some((authority, origin))) = (access_socket, access_origin) {
            (
                Listener::Access(access::Socket::bind(&socket)?),
                authority,
                origin,
                Authorization::AccessProxy,
                None,
            )
        } else {
            let port = port.unwrap_or(PORT);
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                .await
                .with_context(|| format!("cannot bind portal to 127.0.0.1:{port}"))?;
            let authority = listener.local_addr()?.to_string();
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
                Authorization::Local { key, credential },
                Some(token),
            )
        };
    let queued = jobs::Jobs::open(&file).await?;
    let app = Arc::new(App {
        path: file,
        authority,
        origin,
        auth,
        pairing: Default::default(),
        telegram_connect: Default::default(),
        gateway: Default::default(),
        webhooks: Default::default(),
        jobs: queued,
        offer_setup,
        accounts,
    });
    if app.accounts.is_some() {
        println!("{}/", app.origin);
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
    let proxy = matches!(app.auth, Authorization::AccessProxy);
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
            server.serve_connection(TokioIo::new(stream), service),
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
        let result = tokio::select! {
            result = chat::run(path, turn, Some(move |content: &str| {
                events.try_send(Bytes::from(format!("{}\n", json!({"delta":content}))))
                    .map_err(|_| anyhow::anyhow!("Browser stream cannot keep up."))?;
                Ok(())
            })) => result,
            _ = sender.closed() => return,
        };
        let event = match result {
            Ok(result) => json!({"done":true,"usage":result.usage}),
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
    async fn handle(&self, req: Request<Incoming>) -> Reply {
        let header = |key| req.headers().get(key).and_then(|v| v.to_str().ok());
        if header("host") != Some(&*self.authority)
            || req.uri().authority().is_some()
            || req.uri().query().is_some()
        {
            return error(
                StatusCode::FORBIDDEN,
                "Open the private 127.0.0.1 URL printed by Lauren.",
            );
        }
        let proxy = matches!(self.auth, Authorization::AccessProxy);
        if proxy && !access::has_assertion(header("cf-access-jwt-assertion")) {
            return error(StatusCode::FORBIDDEN, "Sign in through Cloudflare Access.");
        }
        if req.method() == hyper::Method::GET {
            return match req.uri().path() {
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
                "/chat-archive.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("chat-archive.js"),
                ),
                "/app.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("app.js"),
                ),
                _ => error(StatusCode::NOT_FOUND, "Not found"),
            };
        }
        let authorized = match &self.auth {
            Authorization::AccessProxy => true,
            Authorization::Local { key, credential } => {
                self.accounts.is_some()
                    || header("authorization")
                        .and_then(|h| h.strip_prefix("Bearer "))
                        .is_some_and(|t| {
                            t.len() == 64
                                && hmac::verify(key, t.as_bytes(), credential.as_ref()).is_ok()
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
        let account_route = matches!(
            route.as_str(),
            "/api/account/status"
                | "/api/account/login"
                | "/api/account/register"
                | "/api/account/logout"
        );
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
        let Ok(Ok(body)) = tokio::time::timeout(
            Duration::from_secs(if voice_upload { 8 } else { 4 }),
            Limited::new(
                req.into_body(),
                if voice_upload {
                    3_000_000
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
        if account_route {
            return match &self.accounts {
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
        if route == "/api/chat/stream" {
            return match serde_json::from_value(body) {
                Ok(turn) => streaming_reply(self.path.clone(), turn),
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
                match serde_json::from_value(body) {
                    Ok(turn) => chat::answer(self.path.clone(), turn)
                        .await
                        .map(|reply| json!({"reply":reply})),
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
        match tokio::task::spawn_blocking(move || settings::dispatch(&route, &file, body)).await {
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
    store: account_auth::AccountStore,
    bootstrap: Option<account_auth::BootstrapKey>,
    kdf: Arc<Semaphore>,
}

const SESSION_COOKIE: &str = "__Host-LaurenSession";

fn account_cookie(headers: &hyper::HeaderMap) -> Option<String> {
    let mut value = None;
    for header in headers.get_all("cookie").iter() {
        for pair in header.to_str().ok()?.split(';') {
            if let Some((name, token)) = pair.trim().split_once('=')
                && name == SESSION_COOKIE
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
            let authenticated = match session {
                Some(token) => accounts.store.authenticate(&token)?,
                None => false,
            };
            Ok((
                authenticated,
                accounts.bootstrap.is_some() && !accounts.store.has_owner()?,
            ))
        })
        .await
        {
            Ok(Ok((authenticated, registration_open))) => data(
                StatusCode::OK,
                json!({"authenticated":authenticated,"registration_open":registration_open}),
            ),
            _ => error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Owner sessions unavailable.",
            ),
        };
    }
    if route == "/api/account/logout" {
        return match tokio::task::spawn_blocking(move || {
            session.map_or(Ok(()), |token| accounts.store.logout(&token))
        })
        .await
        {
            Ok(Ok(())) => account_response(None),
            _ => error(StatusCode::SERVICE_UNAVAILABLE, "Could not sign out."),
        };
    }
    let register = route == "/api/account/register";
    let Ok(fields) = serde_json::from_value::<OwnerCredentials>(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid account request.");
    };
    let password = zeroize::Zeroizing::new(fields.password);
    let setup = zeroize::Zeroizing::new(fields.setup_code);
    let Ok(permit) = Arc::clone(&accounts.kdf).try_acquire_owned() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Wait for the current sign-in attempt.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if register {
            let Some(key) = &accounts.bootstrap else {
                return Ok(None);
            };
            accounts
                .store
                .register(key, &setup, &fields.username, &password)
        } else if setup.is_empty() {
            accounts.store.login(&fields.username, &password)
        } else {
            Ok(None)
        }
    })
    .await
    {
        Ok(Ok(Some(token))) => account_response(Some(&zeroize::Zeroizing::new(token))),
        Ok(Ok(None)) => error(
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
