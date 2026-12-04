//! Opt-in loopback webhook, separate from the owner portal and its login.
use crate::agent_chat::AgentChat;
use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use ring::hmac;
use rusqlite::{TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    ffi::OsString,
    fs::File,
    io::Read,
    net::Ipv4Addr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::Semaphore};
use zeroize::Zeroizing;

const WINDOW: u64 = 300;
const MAX: usize = 32_768;
const ROUTE: &str = "/v1/agent/message";
const USAGE: &str = "Usage: lauren webhook PROFILE --key-file PATH [--config PATH] [--port PORT]";
struct State {
    chat: AgentChat,
    key_file: PathBuf,
    config: PathBuf,
    in_flight: Semaphore,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    prompt: String,
}
fn reply(code: StatusCode, value: Value) -> Response<Full<Bytes>> {
    Response::builder()
        .status(code)
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .body(Full::new(Bytes::from(value.to_string())))
        .expect("fixed response headers")
}
fn rejected(code: StatusCode, message: &str) -> Response<Full<Bytes>> {
    reply(code, json!({"error":message}))
}
fn epoch() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}
pub(crate) fn read_key(path: &Path) -> Result<hmac::Key> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .context("Cannot open the private webhook key file.")?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "Webhook key file must be owner-only."
    );
    let mut text = Zeroizing::new(String::new());
    file.take(128).read_to_string(&mut text)?;
    let bytes = Zeroizing::new(
        hex32(text.trim_end_matches(['\r', '\n']))
            .context("Expected a 32-byte hex webhook key.")?,
    );
    Ok(hmac::Key::new(hmac::HMAC_SHA256, &*bytes))
}
fn authorized(key: &hmac::Key, t: &str, id: &str, signature: &str, now: u64, body: &[u8]) -> bool {
    if t.len() > 20
        || !t.bytes().all(|b| b.is_ascii_digit())
        || !t.parse::<u64>().is_ok_and(|t| now.abs_diff(t) <= WINDOW)
        || !(16..=64).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return false;
    }
    let Some(sig) = signature.strip_prefix("v1=").and_then(hex32) else {
        return false;
    };
    let mut fields = format!("v1:{t}:{id}:").into_bytes();
    fields.extend_from_slice(body);
    hmac::verify(key, &fields, &sig).is_ok()
}
fn claim(config: &Path, profile: &str, id: &str, now: u64) -> Result<bool> {
    let mut c = crate::portal::private_sql::open(config, profile, "agent-webhook", true)?
        .context("Webhook ledger unavailable.")?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS deliveries(id TEXT PRIMARY KEY, received INTEGER NOT NULL);",
    )?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM deliveries WHERE received < ?1",
        [i64::try_from(now.saturating_sub(2 * WINDOW))?],
    )?;
    let count = tx.query_row("SELECT COUNT(*) FROM deliveries", [], |row| {
        row.get::<_, i64>(0)
    })?;
    ensure!(count < 4096, "Webhook ledger is full.");
    let accepted = tx.execute(
        "INSERT OR IGNORE INTO deliveries (id,received) VALUES(?1,?2)",
        params![id, i64::try_from(now)?],
    )? == 1;
    tx.commit()?;
    Ok(accepted)
}
fn header<'a>(headers: &'a hyper::HeaderMap, name: &str) -> Option<&'a str> {
    let mut found = headers.get_all(name).iter();
    let value = found.next()?.to_str().ok()?;
    if found.next().is_some() {
        None
    } else {
        Some(value)
    }
}
async fn handle(req: Request<Incoming>, state: Arc<State>) -> Response<Full<Bytes>> {
    use StatusCode as C;
    if req.uri().path() != ROUTE || req.uri().query().is_some() {
        return rejected(C::NOT_FOUND, "Unknown route.");
    }
    if req.method() != hyper::Method::POST {
        return rejected(C::METHOD_NOT_ALLOWED, "Use POST.");
    }
    let (parts, body) = req.into_parts();
    if header(&parts.headers, "content-type") != Some("application/json") {
        return rejected(C::UNSUPPORTED_MEDIA_TYPE, "Use application/json.");
    }
    let (Some(ts), Some(id), Some(sig)) = (
        header(&parts.headers, "x-lauren-timestamp"),
        header(&parts.headers, "x-lauren-delivery"),
        header(&parts.headers, "x-lauren-signature"),
    ) else {
        return rejected(C::UNAUTHORIZED, "Invalid webhook signature.");
    };
    let Ok(Ok(body)) =
        tokio::time::timeout(Duration::from_secs(4), Limited::new(body, MAX).collect()).await
    else {
        return rejected(C::PAYLOAD_TOO_LARGE, "Request too large or too slow.");
    };
    let Ok(now) = epoch() else {
        return rejected(C::SERVICE_UNAVAILABLE, "Clock unavailable.");
    };
    let body = body.to_bytes();
    let Ok(key) = read_key(&state.key_file) else {
        return rejected(C::SERVICE_UNAVAILABLE, "Webhook signing key unavailable.");
    };
    if !authorized(&key, ts, id, sig, now, &body) {
        return rejected(C::UNAUTHORIZED, "Invalid webhook signature.");
    }
    let Ok(env) = serde_json::from_slice::<Envelope>(&body) else {
        return rejected(C::BAD_REQUEST, "Expected a text prompt.");
    };
    if env.prompt.trim().is_empty() || env.prompt.len() > 16_384 || env.prompt.contains('\0') {
        return rejected(
            C::BAD_REQUEST,
            "Expected a text prompt of up to 16,384 bytes.",
        );
    }
    let Ok(_turn) = state.in_flight.try_acquire() else {
        return rejected(C::TOO_MANY_REQUESTS, "Another webhook turn is active.");
    };
    let config = state.config.clone();
    let name = state.chat.name().to_owned();
    let id = id.to_owned();
    match tokio::task::spawn_blocking(move || claim(&config, &name, &id, now)).await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return rejected(C::CONFLICT, "Delivery already accepted."),
        _ => return rejected(C::SERVICE_UNAVAILABLE, "Cannot record webhook delivery."),
    }
    match tokio::time::timeout(
        Duration::from_secs(60),
        state.chat.answer(&env.prompt, &Vec::new()),
    )
    .await
    {
        Ok(Ok(text)) => reply(C::OK, json!({"text":text})),
        _ => rejected(
            C::BAD_GATEWAY,
            "The selected profile could not answer this turn.",
        ),
    }
}
pub(crate) async fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let name = args
        .next()
        .and_then(|a| a.into_string().ok())
        .filter(|n| crate::settings_store::name_valid(n))
        .context(USAGE)?;
    let (mut config, mut file, mut port) = (None, None, None);
    let mut parent_pipe = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--key-file") if file.is_none() => {
                file = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--config") if config.is_none() => {
                config = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--parent-pipe") if !parent_pipe => parent_pipe = true,
            Some("--port") if port.is_none() => {
                port = Some(
                    args.next()
                        .and_then(|a| a.into_string().ok())
                        .context(USAGE)?
                        .parse::<u16>()?,
                )
            }
            _ => bail!(USAGE),
        }
    }
    let key_file = file.context(USAGE)?;
    if parent_pipe {
        // Portal owns the pipe writer. EOF also stops this worker when the
        // parent is killed before its async shutdown can run.
        std::thread::Builder::new()
            .name("webhook-parent-guard".into())
            .spawn(|| {
                let mut pipe = std::io::stdin().lock();
                let mut bytes = [0_u8; 8];
                while matches!(pipe.read(&mut bytes), Ok(n) if n > 0) {}
                std::process::exit(0);
            })
            .context("Cannot supervise the portal parent.")?;
    }
    read_key(&key_file)?;
    let config = config
        .unwrap_or_else(crate::bootstrap::default_settings)
        .canonicalize()?;
    let chat = AgentChat::open(&config, name)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port.unwrap_or(35149))).await?;
    let state = Arc::new(State {
        chat,
        key_file,
        config,
        in_flight: Semaphore::new(1),
    });
    let limit = Arc::new(Semaphore::new(24));
    println!("http://{}{}", listener.local_addr()?, ROUTE);
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(slot) = limit.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(move |r| {
                let state = state.clone();
                async move { Ok::<_, Infallible>(handle(r, state).await) }
            });
            let connection = http1::Builder::new()
                .keep_alive(false)
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(5))
                .max_headers(32)
                .max_buf_size(32_768)
                .serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(Duration::from_secs(70), connection).await;
        });
    }
}
