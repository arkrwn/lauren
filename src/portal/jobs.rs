use crate::{handoff, settings_store as store};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::chat::{self, Turn};

const MAX_ACTIVE: usize = 2;
const MAX_RECORDS: usize = 24;
const MAX_SCHEDULED: usize = 8;
const MAX_DELAY: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const UNATTENDED_UNLOCK: &str = "LAUREN_VAULT_PASSWORD_FILE";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    name: String,
    revision: String,
    mode: Mode,
    #[serde(default)]
    source: Option<String>,
    prompt: String,
    #[serde(default)]
    passphrase: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    name: String,
    revision: String,
    prompt: String,
    run_at: u64,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Worker,
    Consult,
}

#[derive(Clone, Serialize)]
struct Job {
    id: u64,
    mode: Mode,
    source: String,
    target: String,
    task: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_at: Option<u64>,
    reply: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
struct State {
    items: VecDeque<Job>,
    stops: BTreeMap<u64, oneshot::Sender<()>>,
    last: u64,
}

#[derive(Clone, Default)]
pub struct Jobs(Arc<Mutex<State>>);

impl Jobs {
    pub fn list(&self, path: &Path, request: Value) -> Result<Value> {
        let (name, _) = activity_profile(path, &request)?;
        let state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
        let jobs: Vec<_> = state
            .items
            .iter()
            .rev()
            .filter(|job| job.source == name || job.target == name)
            .collect();
        Ok(json!({"jobs": jobs}))
    }

    pub fn cancel(&self, path: &Path, request: Value) -> Result<Value> {
        let (name, _) = activity_profile(path, &request)?;
        let id = request["id"].as_u64().context("Choose a task.")?;
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
        let job = state
            .items
            .iter_mut()
            .find(|job| {
                job.id == id && job.source == name && matches!(job.state, "running" | "scheduled")
            })
            .context("No running or scheduled task owned by this profile.")?;
        job.state = "cancelled";
        if let Some(stop) = state.stops.remove(&id) {
            let _ = stop.send(());
        }
        Ok(json!({"state":"cancelled"}))
    }

    pub async fn start(&self, path: PathBuf, request: Value) -> Result<Value> {
        let input: Start =
            serde_json::from_value(request).context("Invalid worker or consultation request.")?;
        self.enqueue(path, input, None).await
    }

    pub async fn schedule(&self, path: PathBuf, request: Value) -> Result<Value> {
        let input: Schedule =
            serde_json::from_value(request).context("Invalid schedule request.")?;
        let at = UNIX_EPOCH
            .checked_add(Duration::from_secs(input.run_at))
            .context("Invalid schedule time.")?;
        let delay = at
            .duration_since(SystemTime::now())
            .context("Choose a future time.")?;
        ensure!(
            !delay.is_zero() && delay <= MAX_DELAY,
            "Choose a future time within seven days."
        );
        let due = tokio::time::Instant::now() + delay;
        self.enqueue(
            path,
            Start {
                name: input.name,
                revision: input.revision,
                mode: Mode::Worker,
                source: None,
                prompt: input.prompt,
                passphrase: String::new(),
            },
            Some((input.run_at, due)),
        )
        .await
    }

    async fn enqueue(
        &self,
        path: PathBuf,
        input: Start,
        schedule: Option<(u64, tokio::time::Instant)>,
    ) -> Result<Value> {
        let pass = Zeroizing::new(input.passphrase);
        ensure!(
            pass.len() <= 4096 && !input.prompt.trim().is_empty() && input.prompt.len() <= 2048,
            "Enter a task of up to 2 KiB."
        );
        let source = match input.mode {
            Mode::Worker if input.source.is_none() => input.name.clone(),
            Mode::Consult => input.source.context("Select a source profile.")?,
            _ => bail!("A worker uses the selected profile only."),
        };
        let expected = input.revision.clone();
        let mode = input.mode;
        let job_target = input.name.clone();
        let peer = source.clone();
        let snapshot = path.clone();
        let needs_unattended_unlock = tokio::task::spawn_blocking(move || -> Result<bool> {
            let (revision, config) = store::snapshot(&snapshot)?;
            if expected != revision {
                return Err(store::Stale.into());
            }
            let target = config
                .profiles
                .get(&job_target)
                .context("Unknown target profile.")?;
            let from = config
                .profiles
                .get(&peer)
                .context("Unknown source profile.")?;
            if matches!(mode, Mode::Consult) {
                ensure!(
                    peer != job_target
                        && target.handoff_peers.contains(&peer)
                        && from.handoff_peers.contains(&job_target),
                    "Both profiles must allow each other in Tools & handoff."
                );
            }
            if schedule.is_none() {
                return Ok(false);
            }
            ensure!(!target.hooks.system_one.as_ref().is_some_and(|h| h.enabled),
                "Disable the external decision hook before scheduling this profile.");
            let keyed = target.api_key_env.is_some() || target.fallback.as_ref().is_some_and(|f|
                f.models.iter().any(|m| m.enabled && m.api_key_env.is_some()));
            let needs_unlock = keyed && config.vault_path(&snapshot).is_some();
            if needs_unlock {
                ensure!(std::env::var_os(UNATTENDED_UNLOCK).is_some(),
                    "Configure LAUREN_VAULT_PASSWORD_FILE for this portal before scheduling a vault-backed route.");
            }
            Ok(needs_unlock)
        })
        .await??;
        let (stop, stopped) = oneshot::channel();
        let id = {
            let mut state = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
            if schedule.is_some() {
                ensure!(
                    state
                        .items
                        .iter()
                        .filter(|job| job.state == "scheduled")
                        .count()
                        < MAX_SCHEDULED,
                    "Eight tasks are already scheduled."
                );
            } else {
                ensure!(
                    state
                        .items
                        .iter()
                        .filter(|job| job.state == "running")
                        .count()
                        < MAX_ACTIVE,
                    "Two jobs are already running. Wait for one to finish."
                );
            }
            if state.items.len() == MAX_RECORDS {
                let index = state
                    .items
                    .iter()
                    .position(|job| !matches!(job.state, "running" | "scheduled"))
                    .context("Activity is full.")?;
                state.items.remove(index);
            }
            state.last = state
                .last
                .checked_add(1)
                .context("Activity ID limit reached.")?;
            let id = state.last;
            state.stops.insert(id, stop);
            state.items.push_back(Job {
                id,
                mode,
                source,
                target: input.name.clone(),
                task: input.prompt.clone(),
                state: if schedule.is_some() {
                    "scheduled"
                } else {
                    "running"
                },
                run_at: schedule.map(|(at, _)| at),
                reply: None,
                error: None,
            });
            id
        };
        let ledger = Arc::clone(&self.0);
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = stopped => return,
                result = async {
                    if let Some((_, due)) = schedule {
                        tokio::time::sleep_until(due).await;
                        {
                            let mut state = ledger.lock().map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
                            let active = state.items.iter().filter(|job| job.state == "running").count();
                            let job = state.items.iter_mut().find(|job| job.id == id && job.state == "scheduled")
                                .context("Schedule no longer active.")?;
                            ensure!(active < MAX_ACTIVE, "Two tasks were already running at this scheduled time.");
                            job.state = "running";
                        }
                    }
                    let pass = if needs_unattended_unlock {
                        tokio::task::spawn_blocking(|| lauren::vault::passphrase(false))
                            .await?.context("Cannot read the portal's unattended vault unlock file.")?
                    } else { pass };
                    let turn = Turn::isolated(input.name, input.revision, input.prompt, pass);
                    chat::answer(path, turn).await
                } => result,
            };
            if let Ok(mut state) = ledger.lock() {
                state.stops.remove(&id);
                let Some(job) = state
                    .items
                    .iter_mut()
                    .find(|job| job.id == id && matches!(job.state, "running" | "scheduled"))
                else {
                    return;
                };
                match result {
                    Ok(reply) => {
                        job.state = "complete";
                        job.reply = Some(reply[..reply.floor_char_boundary(24_576)].to_owned());
                    }
                    Err(error) => {
                        job.state = "failed";
                        job.error = Some(error.to_string());
                    }
                }
            }
        });
        Ok(json!({"id":id}))
    }
}

fn activity_profile<'a>(
    path: &Path,
    request: &'a Value,
) -> Result<(&'a str, lauren::config::Config)> {
    let name = request["name"].as_str().context("Choose a profile.")?;
    let (_, cfg) = store::snapshot(path)?;
    ensure!(cfg.profiles.contains_key(name), "Unknown profile.");
    Ok((name, cfg))
}

pub fn handoffs(path: &Path, request: Value) -> Result<Value> {
    let (name, cfg) = activity_profile(path, &request)?;
    let parent = path.parent().context("Settings directory unavailable.")?;
    if !parent.join(".lauren-handoffs").exists() {
        return Ok(json!({"handoffs":[]}));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let store = handoff::Store::open(parent)?;
    Ok(json!({"handoffs":store.statuses(&cfg, name, now)}))
}
