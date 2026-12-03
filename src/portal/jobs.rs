use crate::{handoff, settings_store as store};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::chat::{self, Turn};

const MAX_ACTIVE: usize = 2;
const MAX_RECORDS: usize = 24;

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
            .find(|job| job.id == id && job.source == name && job.state == "running")
            .context("No running task owned by this profile.")?;
        job.state = "cancelled";
        if let Some(stop) = state.stops.remove(&id) {
            let _ = stop.send(());
        }
        Ok(json!({"state":"cancelled"}))
    }

    pub async fn start(&self, path: PathBuf, request: Value) -> Result<Value> {
        let input: Start =
            serde_json::from_value(request).context("Invalid worker or consultation request.")?;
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
        tokio::task::spawn_blocking(move || -> Result<()> {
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
            Ok(())
        })
        .await??;
        let (stop, stopped) = oneshot::channel();
        let id = {
            let mut state = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
            ensure!(
                state
                    .items
                    .iter()
                    .filter(|job| job.state == "running")
                    .count()
                    < MAX_ACTIVE,
                "Two jobs are already running. Wait for one to finish."
            );
            if state.items.len() == MAX_RECORDS {
                let index = state
                    .items
                    .iter()
                    .position(|job| job.state != "running")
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
                state: "running",
                reply: None,
                error: None,
            });
            id
        };
        let ledger = Arc::clone(&self.0);
        let turn = Turn::isolated(input.name, input.revision, input.prompt, pass);
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = stopped => return,
                result = chat::answer(path, turn) => result,
            };
            if let Ok(mut state) = ledger.lock() {
                state.stops.remove(&id);
                let Some(job) = state
                    .items
                    .iter_mut()
                    .find(|job| job.id == id && job.state == "running")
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
