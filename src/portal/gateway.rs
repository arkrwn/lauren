use crate::settings_store as store;
use anyhow::{Context, Result, bail, ensure};
use lauren::config::Profile;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
};
use zeroize::Zeroizing;

#[derive(Default)]
pub struct Gateway(Mutex<Option<Child>>);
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
    crate::daemon::run_inner(cfg, &path, || {
        std::io::stdout().write_all(b"R")?;
        std::io::stdout().flush()?;
        Ok(())
    })
    .await
}

async fn stop(child: &mut Option<Child>) -> Result<()> {
    let Some(process) = child.as_mut() else {
        return Ok(());
    };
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
            && child.try_wait()?.is_some()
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
                *slot = Some(child);
            }
            _ => bail!("Unknown gateway action."),
        }
        let (state, message) = if slot.is_some() {
            (
                "running",
                "Gateway started. Verify live delivery with the configured test accounts.",
            )
        } else if ended {
            (
                "failed",
                "Gateway exited. Check the local service log and channel settings.",
            )
        } else {
            ("stopped", "No gateway managed by this portal is running.")
        };
        Ok(json!({"state":state,"message":message}))
    }
}
