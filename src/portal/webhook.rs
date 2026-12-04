use super::{Reply, data, error, private_sql};
use anyhow::{Context, Result, bail, ensure};
use hyper::StatusCode as Code;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    net::Ipv4Addr,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
};
use zeroize::Zeroizing;

const DEFAULT_PORT: u16 = 35149;
const ROUTE: &str = "/v1/agent/message";
#[derive(Default)]
pub struct Webhooks(Mutex<BTreeMap<String, Worker>>);
struct Worker {
    child: Child,
    _parent_pipe: tokio::process::ChildStdin,
    port: u16,
}

fn key_location(config: &Path, profile: &str, create: bool) -> Result<PathBuf> {
    let hash = ring::digest::digest(
        &ring::digest::SHA256,
        config
            .file_name()
            .context("Missing settings filename.")?
            .as_encoded_bytes(),
    );
    let suffix = hash
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let dir = config.with_file_name(format!(".lauren-webhook-keys-{suffix}"));
    if create
        && let Err(e) = DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    match fs::symlink_metadata(&dir) {
        Ok(meta) => ensure!(
            meta.is_dir()
                && meta.uid() == rustix::process::geteuid().as_raw()
                && meta.mode() & 0o077 == 0,
            "Webhook key directory must be private."
        ),
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(dir.join(format!("{profile}.key")))
}
fn create_key(path: &Path) -> Result<()> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    SystemRandom::new()
        .fill(&mut *bytes)
        .map_err(|_| anyhow::anyhow!("Cannot create webhook key."))?;
    let text = Zeroizing::new(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
        .context("A key already exists or cannot be created. Existing keys are never replaced in Settings.")?;
    if let Err(e) = (|| {
        writeln!(file, "{}", text.as_str())?;
        file.sync_all()
    })() {
        let _ = fs::remove_file(path);
        return Err(e.into());
    }
    Ok(())
}
fn port_from(body: &Value) -> Result<Option<u16>> {
    if body.get("port").is_none() {
        return Ok(None);
    }
    let port = body["port"]
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|p| *p == 0 || *p >= 1024)
        .context("Use port 0 for automatic selection or enter a port from 1024 to 65535.")?;
    Ok(Some(port))
}
fn saved_port(config: &Path, profile: &str, new: Option<u16>) -> Result<u16> {
    let Some(db) = private_sql::open(config, profile, "webhook-settings", new.is_some())? else {
        return Ok(DEFAULT_PORT);
    };
    if let Some(port) = new {
        db.execute_batch("CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK(id=1), port INTEGER NOT NULL);")?;
        db.execute("INSERT INTO settings(id,port) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET port=excluded.port",[port])?;
        return Ok(port);
    }
    let exists: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name='settings')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(DEFAULT_PORT);
    }
    Ok(db
        .query_row("SELECT port FROM settings WHERE id=1", [], |r| {
            r.get::<_, u16>(0)
        })
        .optional()?
        .unwrap_or(DEFAULT_PORT))
}
async fn launch(config: &Path, profile: &str, key: &Path, port: u16) -> Result<Worker> {
    let exe = super::managed_executable()?;
    let mut child = Command::new(exe)
        .arg("webhook")
        .arg(profile)
        .arg("--key-file")
        .arg(key)
        .arg("--config")
        .arg(config)
        .arg("--port")
        .arg(port.to_string())
        .arg("--parent-pipe")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("Cannot start the webhook process.")?;
    let stdout = child
        .stdout
        .take()
        .context("Cannot check webhook readiness.")?;
    let mut lines = BufReader::new(stdout).lines();
    let line = tokio::time::timeout(Duration::from_secs(12), lines.next_line())
        .await
        .context("Webhook startup timed out.")??
        .context("Webhook could not start. Check the port and the server vault unlock file.")?;
    let bound = line
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix(ROUTE))
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|value| *value > 0 && (port == 0 || port == *value))
        .context("Webhook did not start on the expected local address.")?;
    ensure!(
        child.try_wait()?.is_none(),
        "Webhook exited during startup."
    );
    let _parent_pipe = child
        .stdin
        .take()
        .context("Cannot supervise the webhook process.")?;
    Ok(Worker {
        child,
        _parent_pipe,
        port: bound,
    })
}
impl Webhooks {
    pub async fn shutdown(&self) {
        let mut workers = self.0.lock().await;
        for (_, mut w) in std::mem::take(&mut *workers) {
            let _ = w.child.kill().await;
        }
    }
    pub async fn handle(&self, config: &Path, body: Value) -> Reply {
        match self.action(config, &body).await {
            Ok(v) => data(Code::OK, v),
            Err(e) => error(Code::BAD_REQUEST, &e.to_string()),
        }
    }
    async fn action(&self, config: &Path, body: &Value) -> Result<Value> {
        let profile = body["name"]
            .as_str()
            .filter(|s| crate::settings_store::name_valid(s))
            .context("Choose a saved profile.")?;
        let action = body["action"]
            .as_str()
            .context("Choose a webhook action.")?;
        let mut running = self
            .0
            .try_lock()
            .map_err(|_| anyhow::anyhow!("A webhook change is already in progress."))?;
        let gone: Vec<_> = running
            .iter_mut()
            .filter_map(|(name, w)| match w.child.try_wait() {
                Ok(None) => None,
                _ => Some(name.clone()),
            })
            .collect();
        for name in gone {
            running.remove(&name);
        }
        // An owner must be able to stop a known managed listener even when
        // the TOML, key directory or settings database cannot be opened.
        if action == "stop"
            && let Some(mut worker) = running.remove(profile)
        {
            worker
                .child
                .kill()
                .await
                .context("Cannot stop the managed webhook.")?;
        }
        let state = (|| -> Result<_> {
            let (_, cfg) = crate::settings_store::snapshot(config)?;
            ensure!(
                cfg.profiles.contains_key(profile),
                "Choose a saved profile."
            );
            let port = saved_port(config, profile, None)?;
            let key = key_location(config, profile, false)?;
            Ok((cfg, port, key))
        })();
        let (cfg, mut port, mut key) = match state {
            Ok(state) => state,
            Err(_) if action == "stop" => {
                return Ok(json!({
                    "running":false,"port":DEFAULT_PORT,"address":null,
                    "key_status":"unavailable","key_file":null,"message":"Webhook stopped. Its saved settings are unavailable."
                }));
            }
            Err(e) => return Err(e),
        };
        let mut changed = "";
        match action {
            "status" => {}
            "create_key" => {
                key = key_location(config, profile, true)?;
                create_key(&key)?;
                changed = "Signing key created on the server.";
            }
            "save" => {
                ensure!(
                    !running.contains_key(profile),
                    "Stop the webhook before changing the port."
                );
                port = saved_port(
                    config,
                    profile,
                    Some(port_from(body)?.context("Enter a webhook port.")?),
                )?;
                changed = "Webhook port saved.";
            }
            "start" => {
                if !running.contains_key(profile) {
                    crate::agent_webhook::read_key(&key)
                        .context("Create a valid private signing key first.")?;
                    ensure!(
                        cfg.vault.is_none()
                            || std::env::var_os("LAUREN_VAULT_PASSWORD_FILE").is_some(),
                        "Configure the private server vault unlock file before starting the webhook."
                    );
                    ensure!(
                        running.len() < 8,
                        "This portal already has eight running webhooks."
                    );
                    let requested = port_from(body)?.unwrap_or(port);
                    let worker = launch(config, profile, &key, requested).await?;
                    if requested != port {
                        port = saved_port(config, profile, Some(requested))?;
                    }
                    running.insert(profile.into(), worker);
                    changed = "Webhook started.";
                }
            }
            "stop" => {
                changed = "Webhook stopped.";
            }
            _ => bail!("Unknown webhook action."),
        }
        let current = running.get(profile);
        let key_status = match fs::symlink_metadata(&key) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
            Ok(m) if m.nlink() == 1 && crate::agent_webhook::read_key(&key).is_ok() => "ready",
            _ => "invalid",
        };
        let relative = key
            .strip_prefix(config.parent().context("Missing settings directory.")?)
            .ok();
        Ok(json!({
            "running":current.is_some(),"port":port,"address":current.map(|w|format!("http://{}:{}{ROUTE}",Ipv4Addr::LOCALHOST,w.port)),
            "key_status":key_status,"key_file":relative,"message":changed
        }))
    }
}
