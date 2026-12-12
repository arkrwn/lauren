use super::{PortalAccounts, Reply, account_auth::MfaProof, data, error, local_pty::LocalPty};
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{Request, Response, StatusCode, body::Incoming, upgrade::Upgraded};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::derive_accept_key,
        protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
    },
};
use zeroize::{Zeroize, Zeroizing};

const DEFAULT_HARD_LIMIT_MINUTES: u64 = 9;
const MAX_HARD_LIMIT_MINUTES: u64 = 240;
// A session with no attached stream closes after this long.
const IDLE_LIMIT: Duration = Duration::from_secs(60);
const ATTACH_LIMIT: Duration = Duration::from_secs(5);
const WRITE_LIMIT: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(1);
const MAX_INPUT: usize = 65_536;
const MAX_OUTPUT: usize = 16_384;
const MAX_COLS: u16 = 500;
const MAX_ROWS: u16 = 200;
const DEFAULT_SHELL: &str = "/bin/sh";

struct Session {
    id: String,
    login: Zeroizing<String>,
    opened: Instant,
    touched: Instant,
    attached: bool,
    pty: Arc<LocalPty>,
}

impl Session {
    fn expired(&self, hard_limit: Duration) -> bool {
        self.opened.elapsed() >= hard_limit
            || (!self.attached && self.touched.elapsed() >= IDLE_LIMIT)
    }
}

pub(super) struct Terminal {
    enabled: bool,
    hard_limit: Duration,
    shell: PathBuf,
    state: Arc<Mutex<Option<Session>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    password: String,
    code: String,
}

impl Drop for Proof {
    fn drop(&mut self) {
        self.password.zeroize();
        self.code.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionId {
    id: String,
}

impl Drop for SessionId {
    fn drop(&mut self) {
        self.id.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    resize: (u16, u16),
}

/// `LAUREN_PRIVATE_TERMINAL_MAX_MINUTES`: hard session lifetime, 1 to 240.
fn hard_limit(value: Option<&str>) -> Result<Duration> {
    let minutes = match value {
        None => DEFAULT_HARD_LIMIT_MINUTES,
        Some(value) => value
            .parse::<u64>()
            .ok()
            .filter(|m| (1..=MAX_HARD_LIMIT_MINUTES).contains(m))
            .context("LAUREN_PRIVATE_TERMINAL_MAX_MINUTES must be 1 to 240.")?,
    };
    Ok(Duration::from_secs(minutes * 60))
}

/// `LAUREN_PRIVATE_TERMINAL_SHELL`: an absolute path listed in /etc/shells.
fn shell(value: Option<&str>, shells: &str) -> Result<PathBuf> {
    let Some(value) = value else {
        return Ok(PathBuf::from(DEFAULT_SHELL));
    };
    let path = Path::new(value);
    ensure!(
        path.is_absolute()
            && shells
                .lines()
                .map(str::trim)
                .any(|line| !line.starts_with('#') && line == value),
        "LAUREN_PRIVATE_TERMINAL_SHELL must be an absolute path listed in /etc/shells."
    );
    Ok(path.to_owned())
}

fn size((cols, rows): (u16, u16)) -> Option<(u16, u16)> {
    ((2..=MAX_COLS).contains(&cols) && (2..=MAX_ROWS).contains(&rows)).then_some((cols, rows))
}

impl Terminal {
    pub(super) fn from_env(local: bool) -> Result<Self> {
        let enabled = cfg!(target_os = "linux")
            && local
            && std::env::var("LAUREN_PRIVATE_TERMINAL_ENABLED")
                .ok()
                .as_deref()
                == Some("1");
        ensure!(
            !enabled || !rustix::process::geteuid().is_root(),
            "Run the local terminal portal as an unprivileged Linux account."
        );
        let (hard_limit, shell) = if enabled {
            let requested = std::env::var("LAUREN_PRIVATE_TERMINAL_SHELL").ok();
            let shells = match requested {
                Some(_) => std::fs::read_to_string("/etc/shells").unwrap_or_default(),
                None => String::new(),
            };
            (
                hard_limit(
                    std::env::var("LAUREN_PRIVATE_TERMINAL_MAX_MINUTES")
                        .ok()
                        .as_deref(),
                )?,
                shell(requested.as_deref(), &shells)?,
            )
        } else {
            (
                Duration::from_secs(DEFAULT_HARD_LIMIT_MINUTES * 60),
                PathBuf::from(DEFAULT_SHELL),
            )
        };
        Ok(Self {
            enabled,
            hard_limit,
            shell,
            state: Default::default(),
        })
    }

    async fn owner(accounts: &Arc<PortalAccounts>, login: &Zeroizing<String>) -> bool {
        let check = Arc::clone(accounts);
        let verify = login.clone();
        tokio::task::spawn_blocking(move || check.store.authenticate(&verify))
            .await
            .is_ok_and(|result| result.is_ok_and(|live| live))
    }

    pub(super) async fn handle(
        &self,
        accounts: Arc<PortalAccounts>,
        route: &str,
        login: Option<Zeroizing<String>>,
        body: Value,
    ) -> Reply {
        if !self.enabled {
            return error(StatusCode::NOT_FOUND, "Private terminal unavailable.");
        }
        let Some(login) = login else {
            return error(StatusCode::UNAUTHORIZED, "Sign in as the owner.");
        };
        if !Self::owner(&accounts, &login).await {
            return error(StatusCode::FORBIDDEN, "An owner session is required.");
        }
        match route {
            "/api/workspace/terminal/status" => data(
                StatusCode::OK,
                json!({"enabled":true,"max_minutes":self.hard_limit.as_secs() / 60}),
            ),
            "/api/workspace/terminal/open" => {
                let Ok(proof) = serde_json::from_value::<Proof>(body) else {
                    return error(
                        StatusCode::BAD_REQUEST,
                        "Enter your password and a fresh authenticator code.",
                    );
                };
                let check = Arc::clone(&accounts);
                let verify = login.clone();
                let Ok(permit) = Arc::clone(&accounts.kdf).try_acquire_owned() else {
                    return error(
                        StatusCode::TOO_MANY_REQUESTS,
                        "Wait for the current account check.",
                    );
                };
                let valid = tokio::task::spawn_blocking(move || -> Result<bool> {
                    let _permit = permit;
                    let Some(key) = &check.totp_key else {
                        return Ok(false);
                    };
                    check.store.terminal_step_up(
                        &verify,
                        &proof.password,
                        MfaProof {
                            key,
                            code: &proof.code,
                        },
                    )
                })
                .await;
                if !valid.is_ok_and(|result| result.is_ok_and(|allowed| allowed)) {
                    return error(
                        StatusCode::FORBIDDEN,
                        "Fresh owner password and authenticator proof required.",
                    );
                }
                match self.open(Arc::clone(&accounts), login).await {
                    Ok(id) => data(StatusCode::OK, json!({"id":id})),
                    Err(_) => error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Local terminal unavailable or already in use.",
                    ),
                }
            }
            "/api/workspace/terminal/close" => {
                let Ok(close) = serde_json::from_value::<SessionId>(body) else {
                    return error(StatusCode::BAD_REQUEST, "Invalid terminal request.");
                };
                let mut guard = self.state.lock().await;
                let Some(active) = guard.as_ref() else {
                    return error(StatusCode::NOT_FOUND, "Terminal session ended.");
                };
                if close.id != active.id || login.as_str() != active.login.as_str() {
                    return error(StatusCode::FORBIDDEN, "Terminal session does not match.");
                }
                *guard = None;
                data(StatusCode::OK, json!({"closed":true}))
            }
            _ => error(StatusCode::NOT_FOUND, "Unknown terminal operation."),
        }
    }

    /// Upgrades a same-origin owner request to the terminal WebSocket. The
    /// first client message names the session that `open` returned; nothing
    /// is read from or written to the shell before that matches.
    pub(super) async fn stream(
        &self,
        accounts: Arc<PortalAccounts>,
        login: Option<Zeroizing<String>>,
        req: Request<Incoming>,
    ) -> Reply {
        if !self.enabled {
            return error(StatusCode::NOT_FOUND, "Private terminal unavailable.");
        }
        let Some(login) = login else {
            return error(StatusCode::UNAUTHORIZED, "Sign in as the owner.");
        };
        if !Self::owner(&accounts, &login).await {
            return error(StatusCode::FORBIDDEN, "An owner session is required.");
        }
        let Some(accept) = handshake(&req) else {
            return error(StatusCode::BAD_REQUEST, "A WebSocket upgrade is required.");
        };
        let state = Arc::clone(&self.state);
        let hard_limit = self.hard_limit;
        tokio::spawn(async move {
            let Ok(upgraded) = hyper::upgrade::on(req).await else {
                return;
            };
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_INPUT))
                .max_frame_size(Some(MAX_INPUT));
            let socket = WebSocketStream::from_raw_socket(
                TokioIo::new(upgraded),
                Role::Server,
                Some(config),
            )
            .await;
            relay(socket, state, login, hard_limit).await;
        });
        Response::builder()
            .status(StatusCode::SWITCHING_PROTOCOLS)
            .header("Upgrade", "websocket")
            .header("Connection", "Upgrade")
            .header("Sec-WebSocket-Accept", accept)
            .header("Cache-Control", "no-store")
            .body(Full::new(Bytes::new()).boxed_unsync())
            .expect("static upgrade headers")
    }

    async fn open(
        &self,
        accounts: Arc<PortalAccounts>,
        login: Zeroizing<String>,
    ) -> Result<String> {
        let mut guard = self.state.lock().await;
        let hard_limit = self.hard_limit;
        if guard.as_ref().is_some_and(|s| s.expired(hard_limit)) {
            *guard = None;
        }
        ensure!(guard.is_none(), "A terminal session is already open.");
        let id = super::token(&ring::rand::SystemRandom::new())?;
        let pty = Arc::new(LocalPty::spawn(&self.shell)?);
        let opened = Instant::now();
        *guard = Some(Session {
            id: id.clone(),
            login: login.clone(),
            opened,
            touched: opened,
            attached: false,
            pty,
        });
        let state = Arc::clone(&self.state);
        let watch_id = id.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let valid = Self::owner(&accounts, &login).await;
                let mut guard = state.lock().await;
                let Some(session) = guard.as_ref().filter(|s| s.id == watch_id) else {
                    break;
                };
                if !valid || session.expired(hard_limit) {
                    *guard = None;
                    eprintln!(
                        "Private terminal session ended by expiry or owner session revocation."
                    );
                    break;
                }
            }
        });
        Ok(id)
    }
}

fn handshake(req: &Request<Incoming>) -> Option<String> {
    let header = |name| req.headers().get(name).and_then(|v| v.to_str().ok());
    let upgrade = header("upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let connection = header("connection").is_some_and(|v| {
        v.split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    let key = header("sec-websocket-key").filter(|key| {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(key)
            .is_ok_and(|raw| raw.len() == 16)
    })?;
    (req.method() == hyper::Method::GET
        && upgrade
        && connection
        && header("sec-websocket-version") == Some("13"))
    .then(|| derive_accept_key(key.as_bytes()))
}

type Socket = WebSocketStream<TokioIo<Upgraded>>;

async fn close(socket: &mut Socket, code: CloseCode, reason: &'static str) {
    let _ = socket
        .close(Some(CloseFrame {
            code,
            reason: reason.into(),
        }))
        .await;
}

async fn relay(
    mut socket: Socket,
    state: Arc<Mutex<Option<Session>>>,
    login: Zeroizing<String>,
    hard_limit: Duration,
) {
    let attach = match tokio::time::timeout(ATTACH_LIMIT, socket.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<SessionId>(&text).ok(),
        _ => None,
    };
    let Some(attach) = attach else {
        close(
            &mut socket,
            CloseCode::Policy,
            "Attach to a terminal session.",
        )
        .await;
        return;
    };
    let pty = {
        let mut guard = state.lock().await;
        match guard.as_mut() {
            Some(session)
                if session.id == attach.id
                    && session.login.as_str() == login.as_str()
                    && !session.attached
                    && !session.expired(hard_limit) =>
            {
                session.attached = true;
                session.touched = Instant::now();
                Arc::clone(&session.pty)
            }
            _ => {
                drop(guard);
                close(
                    &mut socket,
                    CloseCode::Policy,
                    "Terminal session unavailable.",
                )
                .await;
                return;
            }
        }
    };
    let id = attach.id.clone();
    drop(attach);
    let (output, mut outputs) = mpsc::channel::<Option<Vec<u8>>>(32);
    let reader = {
        let pty = Arc::clone(&pty);
        tokio::spawn(async move {
            let mut buffer = vec![0_u8; MAX_OUTPUT];
            loop {
                match pty.read(&mut buffer).await {
                    Ok(0) | Err(_) => {
                        let _ = output.send(None).await;
                        break;
                    }
                    Ok(count) => {
                        if output.send(Some(buffer[..count].to_vec())).await.is_err() {
                            break;
                        }
                    }
                }
            }
        })
    };
    let mut check = tokio::time::interval(CHECK_INTERVAL);
    // True when the shell is gone and the whole session should close.
    let ended = loop {
        tokio::select! {
            chunk = outputs.recv() => match chunk {
                Some(Some(bytes)) => {
                    if socket.send(Message::Binary(bytes.into())).await.is_err() {
                        break false;
                    }
                }
                _ => {
                    close(&mut socket, CloseCode::Normal, "Shell exited.").await;
                    break true;
                }
            },
            incoming = socket.next() => match incoming {
                Some(Ok(Message::Binary(input))) => {
                    if !tokio::time::timeout(WRITE_LIMIT, pty.write_all(&input))
                        .await
                        .is_ok_and(|result| result.is_ok())
                    {
                        close(&mut socket, CloseCode::Error, "Terminal input failed.").await;
                        break true;
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    match serde_json::from_str::<Control>(&text).ok().and_then(|c| size(c.resize)) {
                        Some((cols, rows)) => {
                            let _ = pty.resize(cols, rows);
                        }
                        None => {
                            close(&mut socket, CloseCode::Policy, "Invalid terminal control.").await;
                            break false;
                        }
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                _ => break false,
            },
            _ = check.tick() => {
                let mut guard = state.lock().await;
                match guard.as_mut().filter(|s| s.id == id) {
                    Some(session) if !session.expired(hard_limit) => {
                        session.touched = Instant::now();
                    }
                    _ => {
                        drop(guard);
                        close(&mut socket, CloseCode::Normal, "Terminal session ended.").await;
                        break false;
                    }
                }
            }
        }
    };
    reader.abort();
    let mut guard = state.lock().await;
    if let Some(session) = guard.as_mut().filter(|s| s.id == id) {
        if ended {
            *guard = None;
        } else {
            session.attached = false;
            session.touched = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_limit_defaults_and_bounds() {
        assert_eq!(hard_limit(None).unwrap(), Duration::from_secs(540));
        assert_eq!(hard_limit(Some("60")).unwrap(), Duration::from_secs(3600));
        assert_eq!(
            hard_limit(Some("240")).unwrap(),
            Duration::from_secs(14_400)
        );
        for bad in ["0", "241", "-1", "9m", "", " 9"] {
            assert!(hard_limit(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn shell_must_be_listed() {
        let shells = "# /etc/shells\n/bin/sh\n/usr/bin/bash\n/usr/bin/zsh \n";
        assert_eq!(shell(None, "").unwrap(), PathBuf::from("/bin/sh"));
        assert_eq!(
            shell(Some("/usr/bin/bash"), shells).unwrap(),
            PathBuf::from("/usr/bin/bash")
        );
        assert!(shell(Some("/usr/bin/zsh"), shells).is_ok());
        for bad in ["bash", "/usr/bin/python3", "# /etc/shells", "/bin/sh -c"] {
            assert!(shell(Some(bad), shells).is_err(), "{bad}");
        }
    }

    #[test]
    fn window_size_is_bounded() {
        assert_eq!(size((80, 24)), Some((80, 24)));
        assert_eq!(size((500, 200)), Some((500, 200)));
        for bad in [(0, 24), (1, 24), (80, 1), (501, 24), (80, 201)] {
            assert_eq!(size(bad), None);
        }
    }
}
