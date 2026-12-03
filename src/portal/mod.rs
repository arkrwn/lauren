mod chat;
pub(crate) mod gateway;
mod jobs;
mod models;
mod pairing;
mod settings;
mod tls;
use crate::{bootstrap, settings_store};
use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Incoming},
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
use tokio::{net::TcpListener, sync::Semaphore};

const PORT: u16 = 35148;
struct App {
    path: PathBuf,
    authority: String,
    origin: String,
    key: hmac::Key,
    credential: hmac::Tag,
    pairing: pairing::Pairing,
    gateway: gateway::Gateway,
    jobs: jobs::Jobs,
}
pub async fn serve(mut args: impl Iterator<Item = OsString>, setup: bool) -> Result<()> {
    let mut port = PORT;
    let mut file = None;
    let (mut cert, mut key_file, mut init_cert) = (None, None, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--cert") if cert.is_none() => {
                cert = Some(PathBuf::from(args.next().context("--cert needs a file")?))
            }
            Some("--key") if key_file.is_none() => {
                key_file = Some(PathBuf::from(args.next().context("--key needs a file")?))
            }
            Some("--init-cert") if !init_cert => init_cert = true,
            Some("--port") => {
                port = args
                    .next()
                    .and_then(|p| p.into_string().ok())
                    .context("--port needs a number")?
                    .parse()
                    .context("invalid port")?
            }
            Some("--config") if file.is_none() => {
                file = Some(PathBuf::from(args.next().context("--config needs a path")?))
            }
            Some(arg) if !arg.starts_with('-') && file.is_none() => file = Some(PathBuf::from(arg)),
            _ => bail!("unknown option; run lauren portal --help"),
        }
    }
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
    let app = Arc::new(App {
        path: file,
        authority,
        origin,
        key,
        credential,
        pairing: Default::default(),
        gateway: Default::default(),
        jobs: Default::default(),
    });
    println!("{}/#{}", app.origin, token.as_str());
    std::io::stdout().flush()?;
    eprintln!("Open the private URL above. Ctrl+C stops the portal. Do not share the URL.");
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
            result = &mut shutdown => { result?; tokio::join!(app.pairing.cancel(), app.gateway.shutdown()); return Ok(()); }
            connection = listener.accept() => {
                let (stream, _) = connection?;
                if let Ok(slot) = jobs.clone().try_acquire_owned() {
                    let app = app.clone();
                    let acceptor = identity.acceptor.clone();
                    tokio::spawn(async move {
                        let _slot = slot;
                        let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream)).await else {
                            return;
                        };
                        let service = service_fn(move |request| {
                            let app = app.clone();
                            async move { Ok::<_,std::convert::Infallible>(app.handle(request).await) }
                        });
                        let mut server = http1::Builder::new();
                        server.keep_alive(false).timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(5)).max_headers(32).max_buf_size(32768);
                        let _ = tokio::time::timeout(Duration::from_secs(80), server.serve_connection(TokioIo::new(stream), service)).await;
                    });
                }
            }
        }
    }
}
fn token(random: &SystemRandom) -> Result<String> {
    let mut bytes = zeroize::Zeroizing::new([0u8; 32]);
    random
        .fill(&mut *bytes)
        .map_err(|_| anyhow::anyhow!("random generator unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
type Reply = Response<Full<Bytes>>;
fn respond(code: StatusCode, mime: &'static str, content: impl Into<Bytes>) -> Reply {
    Response::builder().status(code)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("X-Frame-Options", "DENY")
        .header("Referrer-Policy", "no-referrer")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
        .body(Full::new(content.into())).expect("static response headers")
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
        if req.method() == hyper::Method::GET {
            return match req.uri().path() {
                "/" => respond(
                    StatusCode::OK,
                    "text/html; charset=utf-8",
                    include_str!("index.html"),
                ),
                "/style.css" => respond(
                    StatusCode::OK,
                    "text/css; charset=utf-8",
                    include_str!("style.css"),
                ),
                "/app.js" => respond(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("app.js"),
                ),
                _ => error(StatusCode::NOT_FOUND, "Not found"),
            };
        }
        let token = header("authorization").and_then(|h| h.strip_prefix("Bearer "));
        if req.method() != hyper::Method::POST
            || header("origin") != Some(&*self.origin)
            || !token.is_some_and(|t| {
                t.len() == 64
                    && hmac::verify(&self.key, t.as_bytes(), self.credential.as_ref()).is_ok()
            })
        {
            return error(
                StatusCode::FORBIDDEN,
                "Reopen the private URL printed by Lauren.",
            );
        }
        if header("content-type") != Some("application/json") {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON is required.");
        }
        let route = req.uri().path().to_owned();
        let Ok(Ok(body)) = tokio::time::timeout(
            Duration::from_secs(4),
            Limited::new(req.into_body(), 65536).collect(),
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
        if matches!(
            route.as_str(),
            "/api/chat"
                | "/api/gateway"
                | "/api/chat/jobs"
                | "/api/chat/jobs/start"
                | "/api/chat/handoffs"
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
                    "/api/chat/jobs" => self.jobs.list(),
                    "/api/chat/jobs/start" => self.jobs.start(self.path.clone(), body).await,
                    "/api/chat/handoffs" => {
                        let path = self.path.clone();
                        tokio::task::spawn_blocking(move || jobs::handoffs(&path))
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
        if matches!(&*route, "/api/pair" | "/api/qr" | "/api/cancel") {
            return self.pairing.handle(&route, &self.path, &body).await;
        }
        let file = self.path.clone();
        match tokio::task::spawn_blocking(move || settings::dispatch(&route, &file, body)).await {
            Ok(result) => match result {
                Ok(v) => data(StatusCode::OK, v),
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
