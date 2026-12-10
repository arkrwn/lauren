use super::{PortalAccounts, Reply, account_auth::MfaProof, data, error};
use anyhow::{Context, Result, ensure};
use hyper::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::Mutex,
};
use zeroize::{Zeroize, Zeroizing};

const HARD_LIMIT: Duration = Duration::from_secs(540);
const IDLE_LIMIT: Duration = Duration::from_secs(60);
const IO_LIMIT: Duration = Duration::from_millis(300);
const MAX_INPUT: usize = 2048;
const MAX_OUTPUT: usize = 8192;

#[derive(Clone)]
struct Worker {
    path: PathBuf,
    uid: u32,
}

struct Session {
    id: String,
    login: Zeroizing<String>,
    opened: Instant,
    touched: Instant,
    stream: UnixStream,
}

impl Session {
    fn expired(&self) -> bool {
        self.opened.elapsed() >= HARD_LIMIT || self.touched.elapsed() >= IDLE_LIMIT
    }
}

pub(super) struct Terminal {
    worker: Option<Worker>,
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
struct Poll {
    id: String,
    #[serde(default)]
    input: Option<String>,
}

impl Drop for Poll {
    fn drop(&mut self) {
        self.input.zeroize();
    }
}

impl Terminal {
    pub(super) fn from_env(local: bool) -> Result<Self> {
        let enabled = cfg!(target_os = "linux")
            && local
            && std::env::var("LAUREN_PRIVATE_TERMINAL_ENABLED")
                .ok()
                .as_deref()
                == Some("1");
        let worker = if enabled {
            let path = PathBuf::from(
                std::env::var_os("LAUREN_TERMINAL_SOCKET")
                    .context("Terminal socket is required.")?,
            );
            let uid: u32 = std::env::var("LAUREN_TERMINAL_WORKER_UID")
                .context("Terminal worker UID is required.")?
                .parse()?;
            let portal = rustix::process::geteuid().as_raw();
            ensure!(
                path.is_absolute() && portal != 0 && uid != 0 && uid != portal,
                "The terminal must use a distinct, non-root worker."
            );
            Some(Worker { path, uid })
        } else {
            None
        };
        Ok(Self {
            worker,
            state: Default::default(),
        })
    }

    pub(super) async fn handle(
        &self,
        accounts: Arc<PortalAccounts>,
        route: &str,
        login: Option<Zeroizing<String>>,
        body: Value,
    ) -> Reply {
        let Some(worker) = &self.worker else {
            return error(StatusCode::NOT_FOUND, "Private terminal unavailable.");
        };
        let Some(login) = login else {
            return error(StatusCode::UNAUTHORIZED, "Sign in as the owner.");
        };
        let check = Arc::clone(&accounts);
        let verify = login.clone();
        if !tokio::task::spawn_blocking(move || check.store.authenticate(&verify))
            .await
            .is_ok_and(|result| result.is_ok_and(|live| live))
        {
            return error(StatusCode::FORBIDDEN, "An owner session is required.");
        }
        match route {
            "/api/workspace/terminal/status" => data(StatusCode::OK, json!({"enabled":true})),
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
                match self.open(worker, Arc::clone(&accounts), login).await {
                    Ok(id) => data(StatusCode::OK, json!({"id":id})),
                    Err(_) => error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Terminal worker unavailable or already in use.",
                    ),
                }
            }
            "/api/workspace/terminal/io" | "/api/workspace/terminal/close" => {
                let Ok(poll) = serde_json::from_value::<Poll>(body) else {
                    return error(StatusCode::BAD_REQUEST, "Invalid terminal request.");
                };
                if poll
                    .input
                    .as_ref()
                    .is_some_and(|input| input.len() > MAX_INPUT)
                {
                    return error(StatusCode::PAYLOAD_TOO_LARGE, "Terminal input is too long.");
                }
                let mut guard = self.state.lock().await;
                let Some(active) = guard.as_mut() else {
                    return error(StatusCode::NOT_FOUND, "Terminal session ended.");
                };
                if active.expired() {
                    *guard = None;
                    return error(StatusCode::NOT_FOUND, "Terminal session expired.");
                }
                if poll.id != active.id || login.as_str() != active.login.as_str() {
                    return error(StatusCode::FORBIDDEN, "Terminal session does not match.");
                }
                if route == "/api/workspace/terminal/close" {
                    *guard = None;
                    return data(StatusCode::OK, json!({"closed":true}));
                }
                active.touched = Instant::now();
                if let Some(input) = &poll.input
                    && !tokio::time::timeout(IO_LIMIT, active.stream.write_all(input.as_bytes()))
                        .await
                        .is_ok_and(|result| result.is_ok())
                {
                    *guard = None;
                    return error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Terminal input failed; session closed.",
                    );
                }
                let mut buffer = [0_u8; MAX_OUTPUT];
                match tokio::time::timeout(IO_LIMIT, active.stream.read(&mut buffer)).await {
                    Ok(Ok(0)) | Ok(Err(_)) => {
                        *guard = None;
                        data(StatusCode::OK, json!({"closed":true}))
                    }
                    Ok(Ok(count)) => {
                        use base64::Engine as _;
                        let output =
                            base64::engine::general_purpose::STANDARD.encode(&buffer[..count]);
                        data(StatusCode::OK, json!({"output":output}))
                    }
                    Err(_) => data(StatusCode::OK, json!({"output":""})),
                }
            }
            _ => error(StatusCode::NOT_FOUND, "Unknown terminal operation."),
        }
    }

    async fn open(
        &self,
        worker: &Worker,
        accounts: Arc<PortalAccounts>,
        login: Zeroizing<String>,
    ) -> Result<String> {
        let mut guard = self.state.lock().await;
        if guard.as_ref().is_some_and(Session::expired) {
            *guard = None;
        }
        ensure!(guard.is_none(), "A terminal session is already open.");
        let meta = fs::symlink_metadata(&worker.path)?;
        ensure!(
            meta.file_type().is_socket() && meta.uid() == worker.uid && meta.mode() & 0o007 == 0,
            "Terminal socket permissions are unsafe."
        );
        let stream =
            tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(&worker.path))
                .await??;
        ensure!(
            stream.peer_cred()?.uid() == worker.uid,
            "Unexpected terminal peer identity."
        );

        let id = super::token(&ring::rand::SystemRandom::new())?;
        let opened = Instant::now();
        *guard = Some(Session {
            id: id.clone(),
            login: login.clone(),
            opened,
            touched: opened,
            stream,
        });
        let state = Arc::clone(&self.state);
        let watch_id = id.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let accounts = Arc::clone(&accounts);
                let verify = login.clone();
                let valid =
                    tokio::task::spawn_blocking(move || accounts.store.authenticate(&verify))
                        .await
                        .is_ok_and(|result| result.is_ok_and(|live| live));
                let mut guard = state.lock().await;
                let Some(session) = guard.as_ref().filter(|s| s.id == watch_id) else {
                    break;
                };
                if !valid || session.expired() {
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
