use crate::{handoff, settings_store as store};
use anyhow::{Context, Result, bail, ensure};
use ring::{digest, rand::SystemRandom};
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

use super::{
    chat::{self, Turn},
    schedule_store::{Archived, Checkpoint, Outcome, ScheduleStore},
};

const MAX_ACTIVE: usize = 2;
const MAX_RECORDS: usize = 24;
const MAX_SCHEDULED: usize = 8;
const MAX_DELAY: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_PLAN_DELAY: Duration = Duration::from_secs(28 * 24 * 60 * 60);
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

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Schedule {
    name: String,
    revision: String,
    prompt: String,
    run_at: u64,
    #[serde(default)]
    durable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    series: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Interval {
    Daily,
    Weekly,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    name: String,
    revision: String,
    prompt: String,
    run_at: u64,
    interval: Interval,
    count: u8,
}
impl Plan {
    fn times(&self, now: u64) -> Result<Vec<u64>> {
        ensure!((2..=4).contains(&self.count), "Choose two to four runs.");
        let ahead = self
            .run_at
            .checked_sub(now)
            .context("Choose a future start.")?;
        ensure!(
            (60..=MAX_DELAY.as_secs()).contains(&ahead),
            "Choose a first run between one minute and seven days from now."
        );
        let seconds = match self.interval {
            Interval::Daily => 86_400,
            Interval::Weekly => 604_800,
        };
        (0..self.count)
            .map(|n| {
                self.run_at
                    .checked_add(u64::from(n) * seconds)
                    .context("Invalid schedule time.")
            })
            .collect()
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Worker,
    Consult,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Review {
    #[default]
    Pending,
    Reviewed,
    Dismissed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRequest {
    name: String,
    #[serde(default, rename = "id")]
    _legacy_id: Option<u64>,
    run_ref: String,
    review: Review,
}

#[derive(Clone, Serialize)]
struct Job {
    id: u64,
    run_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkpoint: Option<Checkpoint>,
    mode: Mode,
    source: String,
    target: String,
    task: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_at: Option<u64>,
    #[serde(skip)]
    durable_record: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series: Option<String>,
    durable: bool,
    #[serde(skip)]
    review: Review,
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
pub struct Jobs(
    Arc<Mutex<State>>,
    Option<Arc<ScheduleStore>>,
    Arc<tokio::sync::Mutex<()>>,
);

impl Jobs {
    pub(super) async fn open(path: &Path) -> Result<Self> {
        let file = path.to_owned();
        let (disk, entries, history) = tokio::task::spawn_blocking(move || -> Result<_> {
            let disk = ScheduleStore::open(&file)?;
            let entries = disk
                .as_ref()
                .map(ScheduleStore::entries)
                .transpose()?
                .unwrap_or_default();
            let history = disk
                .as_ref()
                .map(ScheduleStore::history)
                .transpose()?
                .unwrap_or_default();
            Ok((disk.map(Arc::new), entries, history))
        })
        .await??;
        let jobs = Self(Arc::default(), disk, Arc::default());
        for run in history {
            jobs.show_archived(run)?;
        }
        for (id, entry) in entries {
            if jobs
                .queue_schedule(path.to_owned(), entry.clone(), Some(id.clone()))
                .await
                .is_err()
            {
                // A due time or configuration that no longer matches the
                // owner's confirmation must not run on startup.
                let phase =
                    if entry.run_at <= SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() {
                        Checkpoint::Missed
                    } else {
                        Checkpoint::ConfigurationChanged
                    };
                let disk = Arc::clone(jobs.1.as_ref().expect("entries require a store"));
                let archive_id = id.clone();
                tokio::task::spawn_blocking(move || disk.archive(&archive_id, phase)).await??;
                jobs.show_archived(Archived {
                    id,
                    entry,
                    outcome: Outcome::NeedsReview,
                    phase,
                    reply: None,
                    review: Review::Pending,
                })?;
            }
        }
        Ok(jobs)
    }

    fn show_archived(&self, run: Archived) -> Result<()> {
        let Archived {
            id: record,
            entry,
            outcome,
            phase,
            reply,
            review,
        } = run;
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
        if state.items.len() == MAX_RECORDS {
            let index = state
                .items
                .iter()
                .position(|job| !matches!(job.state, "scheduled" | "running"))
                .context("Activity is full.")?;
            state.items.remove(index);
        }
        state.last = state
            .last
            .checked_add(1)
            .context("Activity ID limit reached.")?;
        let id = state.last;
        state.items.push_back(Job {
            id,
            run_ref: stable_ref(&record),
            checkpoint: Some(phase),
            mode: Mode::Worker,
            source: entry.name.clone(),
            target: entry.name,
            task: entry.prompt,
            state: outcome.reported(),
            run_at: Some(entry.run_at),
            durable_record: Some(record),
            series: entry.series,
            durable: true,
            review,
            reply,
            error: phase.message().map(str::to_owned),
        });
        Ok(())
    }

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
        Ok(json!({"jobs": jobs,"durable_available":self.1.is_some()}))
    }

    pub fn prepared(&self, path: &Path, request: Value) -> Result<Value> {
        let (name, _) = activity_profile(path, &request)?;
        let state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
        let drafts: Vec<_> = state
            .items
            .iter()
            .rev()
            .filter(|job| job.source == name && job.state == "complete")
            .filter_map(|job| {
                job.reply.as_ref().map(|draft| {
                    json!({
                        "id":job.id,
                        "run_ref":job.run_ref,
                        "durable":job.durable,
                        "mode":job.mode,
                        "requested_task":job.task,
                        "draft":draft,
                        "target":job.target,
                        "scheduled":job.run_at.is_some(),
                        "review":job.review,
                    })
                })
            })
            .collect();
        Ok(json!({"drafts":drafts}))
    }

    pub fn review(&self, path: &Path, request: Value) -> Result<Value> {
        let input: ReviewRequest =
            serde_json::from_value(request).context("Invalid draft review.")?;
        let (_, config) = store::snapshot(path)?;
        ensure!(
            config.profiles.contains_key(&input.name),
            "Unknown profile."
        );
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
        let job = state
            .items
            .iter_mut()
            .find(|job| {
                job.run_ref == input.run_ref
                    && job.source == input.name
                    && job.state == "complete"
                    && job.reply.is_some()
            })
            .context("No draft owned by this profile.")?;
        if let Some(record) = job.durable_record.as_deref() {
            self.1
                .as_ref()
                .context("schedule storage is unavailable")?
                .review(record, input.review)?;
        }
        job.review = input.review;
        Ok(json!({"review":job.review}))
    }

    pub async fn cancel(&self, path: PathBuf, request: Value) -> Result<Value> {
        let _guard = self.2.lock().await;
        let jobs = self.clone();
        tokio::task::spawn_blocking(move || jobs.cancel_blocking(&path, request)).await?
    }

    fn cancel_blocking(&self, path: &Path, request: Value) -> Result<Value> {
        let (name, _) = activity_profile(path, &request)?;
        let reference = request["run_ref"]
            .as_str()
            .context("Refresh Tasks to get the current run reference.")?;
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
        if request["series"].as_bool() == Some(true) {
            let group = state
                .items
                .iter()
                .find(|job| {
                    job.run_ref == reference && job.source == name && job.state == "scheduled"
                })
                .and_then(|job| job.series.clone())
                .context("No recurring plan owned by this profile.")?;
            let ids: Vec<_> = state
                .items
                .iter()
                .filter(|job| {
                    job.source == name
                        && job.state == "scheduled"
                        && job.series.as_ref() == Some(&group)
                })
                .map(|job| job.id)
                .collect();
            ensure!(!ids.is_empty(), "No pending runs for this plan.");
            let records: Vec<_> = state
                .items
                .iter()
                .filter(|job| ids.contains(&job.id))
                .map(|job| {
                    job.durable_record
                        .clone()
                        .context("Missing durable occurrence")
                })
                .collect::<Result<_>>()?;
            self.1
                .as_ref()
                .context("schedule storage is unavailable")?
                .take_batch(&records)?;
            for job in state.items.iter_mut().filter(|job| ids.contains(&job.id)) {
                job.state = "cancelled";
                job.checkpoint = Some(Checkpoint::Stopped);
            }
            for id in &ids {
                if let Some(stop) = state.stops.remove(id) {
                    let _ = stop.send(());
                }
            }
            return Ok(json!({"state":"cancelled","cancelled":ids.len()}));
        }
        let job = state
            .items
            .iter_mut()
            .find(|job| {
                job.run_ref == reference
                    && job.source == name
                    && matches!(job.state, "running" | "scheduled")
            })
            .context("No running or scheduled task owned by this profile.")?;
        if job.state == "scheduled"
            && let Some(id) = &job.durable_record
        {
            self.1
                .as_ref()
                .context("schedule storage is unavailable")?
                .take(id)?;
        }
        if job.state == "running"
            && let Some(record) = &job.durable_record
        {
            self.1
                .as_ref()
                .context("schedule storage is unavailable")?
                .finish(record, Outcome::Cancelled, None)?;
        }
        job.state = "cancelled";
        let id = job.id;
        if job.durable {
            job.checkpoint = Some(Checkpoint::Stopped);
        }
        if let Some(stop) = state.stops.remove(&id) {
            let _ = stop.send(());
        }
        Ok(json!({"state":"cancelled"}))
    }

    pub async fn start(&self, path: PathBuf, request: Value) -> Result<Value> {
        let input: Start =
            serde_json::from_value(request).context("Invalid worker or consultation request.")?;
        self.enqueue(path, input, None, None, None).await
    }

    pub async fn schedule(&self, path: PathBuf, request: Value) -> Result<Value> {
        let input: Schedule =
            serde_json::from_value(request).context("Invalid schedule request.")?;
        ensure!(input.series.is_none(), "Use the recurring plan action.");
        let _guard = self.2.lock().await;
        self.queue_schedule(path, input, None).await
    }

    pub async fn plan(&self, path: PathBuf, request: Value) -> Result<Value> {
        let input: Plan =
            serde_json::from_value(request).context("Invalid recurring plan request.")?;
        let disk = Arc::clone(
            self.1
                .as_ref()
                .context("Enable encrypted schedules before setting a recurring plan.")?,
        );
        let _guard = self.2.lock().await;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let times = input.times(now)?;
        ensure!(
            !input.prompt.trim().is_empty() && input.prompt.len() <= 2048,
            "Enter a task of up to 2 KiB."
        );
        let (revision, config) = store::snapshot(&path)?;
        if revision != input.revision {
            return Err(store::Stale.into());
        }
        let profile = config
            .profiles
            .get(&input.name)
            .context("Unknown target profile.")?;
        ensure!(
            !profile.hooks.system_one.as_ref().is_some_and(|h| h.enabled),
            "Disable the external decision hook before scheduling this profile."
        );
        let current = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?
            .items
            .iter()
            .filter(|job| job.state == "scheduled")
            .count();
        ensure!(
            current + times.len() <= MAX_SCHEDULED,
            "Not enough pending task slots for this plan."
        );
        let group = super::token(&ring::rand::SystemRandom::new())?;
        let entries: Vec<_> = times
            .into_iter()
            .map(|run_at| Schedule {
                name: input.name.clone(),
                revision: input.revision.clone(),
                prompt: input.prompt.clone(),
                run_at,
                durable: true,
                series: Some(group.clone()),
            })
            .collect();
        let save = entries.clone();
        let writer = Arc::clone(&disk);
        let keys = tokio::task::spawn_blocking(move || writer.put_batch(&save)).await??;
        let mut ids = Vec::with_capacity(entries.len());
        let mut refs = Vec::with_capacity(entries.len());
        for (entry, key) in entries.into_iter().zip(&keys) {
            match self
                .queue_schedule(path.clone(), entry, Some(key.clone()))
                .await
            {
                Ok(result) => {
                    ids.push(result["id"].as_u64().context("Missing task identifier")?);
                    refs.push(
                        result["run_ref"]
                            .as_str()
                            .context("Missing run reference")?
                            .to_owned(),
                    );
                }
                Err(error) => {
                    tokio::task::spawn_blocking(move || disk.take_batch(&keys)).await??;
                    let mut state = self
                        .0
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
                    for job in state.items.iter_mut().filter(|job| ids.contains(&job.id)) {
                        job.state = "cancelled";
                    }
                    for id in &ids {
                        if let Some(stop) = state.stops.remove(id) {
                            let _ = stop.send(());
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(json!({"ids":ids,"run_refs":refs}))
    }

    async fn queue_schedule(
        &self,
        path: PathBuf,
        input: Schedule,
        restored: Option<String>,
    ) -> Result<Value> {
        ensure!(
            !input.durable || self.1.is_some(),
            "Enable local encrypted schedules before selecting restart recovery."
        );
        let at = UNIX_EPOCH
            .checked_add(Duration::from_secs(input.run_at))
            .context("Invalid schedule time.")?;
        let delay = at
            .duration_since(SystemTime::now())
            .context("Choose a future time.")?;
        ensure!(
            !delay.is_zero()
                && delay
                    <= if input.series.is_some() {
                        MAX_PLAN_DELAY
                    } else {
                        MAX_DELAY
                    },
            "Choose a future time within seven days."
        );
        let due = tokio::time::Instant::now() + delay;
        let persist = if input.durable {
            Some((restored, Zeroizing::new(serde_json::to_string(&input)?)))
        } else {
            None
        };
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
            persist,
            input.series,
        )
        .await
    }

    async fn enqueue(
        &self,
        path: PathBuf,
        input: Start,
        schedule: Option<(u64, tokio::time::Instant)>,
        persist: Option<(Option<String>, Zeroizing<String>)>,
        series: Option<String>,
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
        let explicit_pass = !pass.is_empty();
        let needs_server_unlock = tokio::task::spawn_blocking(move || -> Result<bool> {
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
                let needs = !explicit_pass && config.vault_path(&snapshot).is_some() && chat::needs_provider_key(target);
                ensure!(!needs || super::provider_access::tasks_automatic(&snapshot),
                    "Enable Run Task in Vault on this server first. Your task was not sent.");
                return Ok(needs);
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
        let ledger = Arc::clone(&self.0);
        let disk = self.1.clone();
        let task = input.prompt.clone();
        let target = input.name.clone();
        // A stale DOM or stored API request cannot mutate a different task
        // even when the portal reuses an in-memory numeric id after restart.
        let ephemeral_ref = super::token(&SystemRandom::new())?;
        let (id, run_ref) = tokio::task::spawn_blocking(move || -> Result<(u64, String)> {
            let mut state = ledger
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
            let durable_record = match persist {
                Some((Some(id), _)) => Some(id),
                Some((None, raw)) => {
                    let entry = serde_json::from_str(&raw).context("invalid scheduled task")?;
                    Some(
                        disk.as_ref()
                            .context("schedule storage is unavailable")?
                            .put(&entry)?,
                    )
                }
                None => None,
            };
            let run_ref = durable_record
                .as_deref()
                .map(stable_ref)
                .unwrap_or(ephemeral_ref);
            state.stops.insert(id, stop);
            state.items.push_back(Job {
                id,
                run_ref: run_ref.clone(),
                checkpoint: durable_record.as_ref().map(|_| Checkpoint::Pending),
                mode,
                source,
                target,
                task,
                state: if schedule.is_some() {
                    "scheduled"
                } else {
                    "running"
                },
                run_at: schedule.map(|(at, _)| at),
                durable: durable_record.is_some(),
                durable_record,
                series,
                review: Review::Pending,
                reply: None,
                error: None,
            });
            Ok((id, run_ref))
        })
        .await??;
        let ledger = Arc::clone(&self.0);
        let disk = self.1.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = stopped => return,
                result = async {
                    if let Some((_, due)) = schedule {
                        tokio::time::sleep_until(due).await;
                        let queue = Arc::clone(&ledger);
                        let claim_store = disk.clone();
                        let claim_path = path.clone();
                        let expected_revision = input.revision.clone();
                        let claimed = tokio::task::spawn_blocking(move || -> Result<bool> {
                            let mut state = queue.lock().map_err(|_| anyhow::anyhow!("Activity is unavailable."))?;
                            let active = state.items.iter().filter(|job| job.state == "running").count();
                            let job = state.items.iter_mut().find(|job| job.id == id && job.state == "scheduled")
                                .context("Schedule no longer active.")?;
                            if let Some(record) = &job.durable_record {
                                let store = claim_store.as_ref().context("schedule storage is unavailable")?;
                                let checkpoint = if active >= MAX_ACTIVE {
                                    Checkpoint::Capacity
                                } else if !crate::settings_store::snapshot(&claim_path).is_ok_and(|(revision, _)| revision == expected_revision) {
                                    Checkpoint::ConfigurationChanged
                                } else {
                                    Checkpoint::Claimed
                                };
                                store.archive(record, checkpoint)?;
                                job.checkpoint = Some(checkpoint);
                                job.error = checkpoint.message().map(str::to_owned);
                                if checkpoint != Checkpoint::Claimed {
                                    job.state = "needs_review";
                                    return Ok(false);
                                }
                            }
                            ensure!(active < MAX_ACTIVE, "Two tasks were already running at this scheduled time.");
                            job.state = "running";
                            Ok(true)
                        }).await??;
                        if !claimed {
                            bail!("The task needs review.");
                        }
                    }
                    let pass = if needs_server_unlock {
                        let config = path.clone();
                        tokio::task::spawn_blocking(move || {
                            if schedule.is_some() { lauren::vault::passphrase(false) }
                            else { super::provider_access::task_passphrase(&config) }
                        }).await?.context("Cannot read the server's Vault access for tasks.")?
                    } else { pass };
                    let turn = Turn::isolated(input.name, input.revision, input.prompt, pass);
                    chat::answer(path, turn).await
                } => result,
            };
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut state) = ledger.lock() {
                    state.stops.remove(&id);
                    let Some(job) = state
                        .items
                        .iter_mut()
                        .find(|job| job.id == id && matches!(job.state, "running" | "scheduled"))
                    else {
                        return;
                    };
                    if job.state == "running"
                        && let Some(record) = &job.durable_record
                        && let Some(store) = &disk
                    {
                        let outcome = if result.is_ok() {
                            Outcome::Complete
                        } else {
                            Outcome::Failed
                        };
                        if store
                            .finish(record, outcome, result.as_ref().ok().map(String::as_str))
                            .is_err()
                        {
                            job.state = "needs_review";
                            job.checkpoint = Some(Checkpoint::Uncertain);
                            job.error = Checkpoint::Uncertain.message().map(str::to_owned);
                            return;
                        }
                    }
                    match result {
                        Ok(reply) => {
                            job.state = "complete";
                            job.error = None;
                            if job.durable {
                                job.checkpoint = Some(Checkpoint::Completed);
                            }
                            let limit = if job.durable { 8192 } else { 24_576 };
                            job.reply = Some(reply[..reply.floor_char_boundary(limit)].to_owned());
                        }
                        Err(error) => {
                            job.state = "failed";
                            if job.durable {
                                job.checkpoint = Some(Checkpoint::Failed);
                                job.error = Checkpoint::Failed.message().map(str::to_owned);
                            } else {
                                job.error = Some(error.to_string());
                            }
                        }
                    }
                }
            })
            .await;
        });
        Ok(json!({"id":id,"run_ref":run_ref}))
    }
}

fn stable_ref(record: &str) -> String {
    // The public reference is not the encrypted archive's internal record key.
    let mut hash = digest::Context::new(&digest::SHA256);
    hash.update(b"lauren-task-run-ref/v1\0");
    hash.update(record.as_bytes());
    hash.finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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

#[cfg(test)]
mod plan_tests {
    use super::*;

    #[test]
    fn plans_are_bounded_and_use_fixed_intervals() {
        let mut input = Plan {
            name: "personal".into(),
            revision: String::new(),
            prompt: "fixture".into(),
            run_at: 10060,
            interval: Interval::Weekly,
            count: 4,
        };
        assert_eq!(
            input.times(10000).unwrap(),
            vec![10060, 614860, 1219660, 1824460]
        );
        assert!(input.times(10001).is_err());
        input.count = 5;
        assert!(input.times(10000).is_err());
        input.count = 2;
        input.interval = Interval::Daily;
        assert_eq!(input.times(10000).unwrap(), vec![10060, 96460]);
    }
}
