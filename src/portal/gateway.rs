use crate::daemon::channel_status::{MAX_SNAPSHOT_BYTES, Monitor, Snapshot};
use crate::settings_store as store;
use anyhow::{Context, Result, bail, ensure};
use lauren::config::Profile;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
    task::JoinHandle,
};
use zeroize::Zeroizing;

type Observed = Arc<StdMutex<Option<(Instant, Snapshot)>>>;

struct Managed {
    child: Child,
    revision: String,
    observed: Observed,
    reader: JoinHandle<()>,
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

#[derive(Default)]
pub struct Gateway(Mutex<Option<Managed>>);

async fn collect_status(mut output: impl AsyncRead + Unpin, observed: Observed) {
    loop {
        let Ok(size) = output.read_u32().await else {
            break;
        };
        let size = size as usize;
        if size == 0 || size > MAX_SNAPSHOT_BYTES {
            break;
        }
        let mut frame = vec![0; size];
        if output.read_exact(&mut frame).await.is_err() {
            break;
        }
        let Ok(snapshot) = serde_json::from_slice::<Snapshot>(&frame) else {
            break;
        };
        if let Ok(mut slot) = observed.lock() {
            *slot = Some((Instant::now(), snapshot));
        }
    }
    if let Ok(mut slot) = observed.lock() {
        *slot = None;
    }
}

async fn emit_status(ready: tokio::sync::oneshot::Receiver<()>, monitor: Monitor) -> Result<()> {
    ready.await?;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let bytes = serde_json::to_vec(&monitor.snapshot())?;
        ensure!(
            bytes.len() <= MAX_SNAPSHOT_BYTES,
            "Gateway status exceeds its limit"
        );
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut out = std::io::stdout().lock();
            out.write_all(&(bytes.len() as u32).to_be_bytes())?;
            out.write_all(&bytes)?;
            out.flush()?;
            Ok(())
        })
        .await??;
    }
}
#[derive(Debug)]
pub(super) struct VaultRequired;

impl std::fmt::Display for VaultRequired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Enter the vault passphrase to start the gateway.")
    }
}
impl std::error::Error for VaultRequired {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    revision: String,
    passphrase: String,
}

fn config(path: &Path, revision: &str) -> Result<lauren::config::Config> {
    let (current, cfg) = store::snapshot(path)?;
    if current != revision {
        return Err(store::Stale.into());
    }
    ensure!(
        cfg.profiles.values().any(Profile::has_gateway),
        "Enable and configure a messaging channel first."
    );
    Ok(cfg)
}

pub(crate) async fn worker(path: PathBuf) -> Result<()> {
    let mut buf = Zeroizing::new(Vec::new());
    std::io::stdin().take(8193).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 8192, "Invalid gateway launch input.");
    let start: Start = serde_json::from_slice(&buf).context("Invalid gateway launch input.")?;
    drop(buf);
    let pass = Zeroizing::new(start.passphrase);
    let cfg = config(&path, &start.revision)?;
    cfg.unlock_with(&path, pass.as_bytes())?;
    drop(pass);
    let monitor = Monitor::enabled();
    let (signal, ready) = tokio::sync::oneshot::channel();
    let publisher = tokio::spawn(emit_status(ready, monitor.clone()));
    let result = crate::daemon::run_inner(cfg, &path, monitor, || {
        let mut out = std::io::stdout().lock();
        out.write_all(b"R")?;
        out.flush()?;
        let _ = signal.send(());
        Ok(())
    })
    .await;
    publisher.abort();
    result
}

async fn stop(child: &mut Option<Managed>) -> Result<()> {
    let Some(managed) = child.as_mut() else {
        return Ok(());
    };
    let process = &mut managed.child;
    if process.try_wait()?.is_none() {
        let pid = process
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw)
            .context("Gateway process is unavailable.")?;
        match rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => (),
            Err(error) => return Err(error).context("Could not signal the managed gateway."),
        }
        tokio::time::timeout(Duration::from_secs(12), process.wait())
            .await
            .context("Gateway is still stopping; retry Status before restarting.")??;
    }
    *child = None;
    Ok(())
}

impl Gateway {
    pub async fn shutdown(&self) {
        let _ = stop(&mut *self.0.lock().await).await;
    }

    pub async fn handle(&self, path: &Path, mut body: Value) -> Result<Value> {
        let action = body["action"].as_str().unwrap_or_default().to_owned();
        let pass = Zeroizing::new(match body["passphrase"].take() {
            Value::String(s) => s,
            _ => String::new(),
        });
        ensure!(pass.len() <= 4096, "Vault passphrase is too long.");
        let mut slot = self
            .0
            .try_lock()
            .map_err(|_| anyhow::anyhow!("A gateway operation is already in progress."))?;
        let mut ended = false;
        if let Some(child) = slot.as_mut()
            && child.child.try_wait()?.is_some()
        {
            *slot = None;
            ended = true;
        }
        match action.as_str() {
            "status" => (),
            "stop" => stop(&mut slot).await?,
            "start" | "restart" => {
                ensure!(
                    action == "restart" || slot.is_none(),
                    "Gateway is already running."
                );
                let revision = body["revision"]
                    .as_str()
                    .filter(|s| s.len() == 64)
                    .context("Reload the saved settings first.")?
                    .to_owned();
                let startup = tokio::task::spawn_blocking({
                    let path = path.to_owned();
                    let revision = revision.clone();
                    move || -> Result<Zeroizing<Vec<u8>>> {
                        let cfg = config(&path, &revision)?;
                        let pass = if let Some(storage) = cfg.vault_path(&path) {
                            let using_host_file = pass.is_empty();
                            let pass = if using_host_file {
                                // A host administrator can explicitly supply a private
                                // service unlock file. Chat's remembered access alone
                                // does not authorize a separate messaging process.
                                if std::env::var_os("LAUREN_VAULT_PASSWORD_FILE").is_none() {
                                    return Err(VaultRequired.into());
                                }
                                match lauren::vault::passphrase(false) {
                                    Ok(value) => value,
                                    Err(_) => return Err(VaultRequired.into()),
                                }
                            } else {
                                pass
                            };
                            if lauren::vault::Vault::read(&storage, pass.as_bytes()).is_err() {
                                if using_host_file {
                                    return Err(VaultRequired.into());
                                }
                                bail!("Cannot unlock the vault.");
                            }
                            pass
                        } else {
                            Zeroizing::new(String::new())
                        };
                        let start = Start {
                            revision,
                            passphrase: pass.to_string(),
                        };
                        let encoded = serde_json::to_vec(&start);
                        // The temporary owned copy is also wiped.
                        drop(Zeroizing::new(start.passphrase));
                        let encoded = Zeroizing::new(encoded?);
                        ensure!(encoded.len() <= 8192, "Invalid gateway launch input.");
                        Ok(encoded)
                    }
                })
                .await??;
                stop(&mut slot).await?;
                let mut child = Command::new(super::managed_executable()?)
                    .arg("__portal_gateway")
                    .arg(path)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .kill_on_drop(true)
                    .spawn()
                    .context("Cannot launch the gateway.")?;
                let mut stdin = child.stdin.take().context("No gateway input.")?;
                stdin
                    .write_all(&startup)
                    .await
                    .context("Cannot unlock the gateway process.")?;
                drop(stdin);
                drop(startup);
                let mut output = child.stdout.take().context("No gateway status.")?;
                let mut marker = [0];
                let ready =
                    tokio::time::timeout(Duration::from_secs(9), output.read_exact(&mut marker))
                        .await;
                ensure!(
                    matches!(ready, Ok(Ok(1))) && marker == *b"R",
                    "Gateway did not start. Check channel credentials, pairing and whether another gateway owns this installation."
                );
                let observed: Observed = Arc::new(StdMutex::new(None));
                let reader = tokio::spawn(collect_status(output, Arc::clone(&observed)));
                *slot = Some(Managed {
                    child,
                    revision,
                    observed,
                    reader,
                });
            }
            _ => bail!("Unknown gateway action."),
        }
        let mut channels = Snapshot::new();
        let (state, message) = if let Some(managed) = slot.as_ref() {
            let current = store::snapshot(path)
                .ok()
                .is_some_and(|(revision, _)| revision == managed.revision);
            if current {
                if let Ok(observed) = managed.observed.lock()
                    && let Some((received, snapshot)) = observed.as_ref()
                    && received.elapsed() <= Duration::from_secs(5)
                {
                    channels = snapshot.clone();
                }
                (
                    "running",
                    "Gateway process running. Transport and reply evidence are shown separately.",
                )
            } else {
                (
                    "running",
                    "Gateway uses an earlier configuration. Restart it before testing the saved settings.",
                )
            }
        } else if ended {
            (
                "failed",
                "Gateway exited. Check the local service log and channel settings.",
            )
        } else {
            ("stopped", "No gateway managed by this portal is running.")
        };
        Ok(json!({"state":state,"message":message,"channels":channels}))
    }
}

#[cfg(test)]
mod status_pipe_tests {
    use super::*;
    use crate::daemon::channel_status::{Channel, ReplyState, Transport};

    #[tokio::test]
    async fn private_pipe_clears_stale_observations_when_framing_fails() {
        let monitor = Monitor::enabled();
        let reporter = monitor.channel("fixture", Channel::Whatsapp);
        reporter.transport(Transport::Ready);
        reporter.inbound();
        reporter.reply(ReplyState::Accepted);
        let frame = serde_json::to_vec(&monitor.snapshot()).unwrap();
        let observed: Observed = Arc::new(StdMutex::new(None));
        let (output, mut writer) = tokio::io::duplex(2 * frame.len());
        let reader = tokio::spawn(collect_status(output, Arc::clone(&observed)));
        writer.write_u32(frame.len() as u32).await.unwrap();
        writer.write_all(&frame).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some((_, current)) = observed.lock().unwrap().as_ref() {
                    let view = serde_json::to_value(current).unwrap();
                    assert_eq!(view["fixture"]["whatsapp"]["transport"], "ready");
                    assert_eq!(view["fixture"]["whatsapp"]["last_reply"], "accepted");
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        writer
            .write_u32(MAX_SNAPSHOT_BYTES as u32 + 1)
            .await
            .unwrap();
        reader.await.unwrap();
        assert!(observed.lock().unwrap().is_none());
    }
}
