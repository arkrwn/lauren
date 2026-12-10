pub(crate) mod channel_status;

use crate::telegram_receipts::Outcome;
use anyhow::{Context, Result, ensure};
use channel_status::{Channel, Monitor, ReplyState, Transport};
use futures_util::{SinkExt, StreamExt};
use lauren::{
    config::{Config, Profile, Provider, Slack, Telegram, credential},
    delivery::{Final, SlackPreview},
    provider::{History, ModelTurn, decision},
    slack_ingress, slack_payload, telegram_payload, telegram_private,
};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::sleep,
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct Session {
    current: History,
    previous: History,
}

#[derive(Clone)]
pub(crate) struct Runtime {
    name: String,
    providers: Arc<BTreeMap<String, Provider>>,
    profile: Profile,
    http: Client,
    sessions: HashMap<(String, String), Session>,
    settings: PathBuf,
    monitor: Monitor,
}
impl Runtime {
    #[cfg(test)]
    pub(crate) fn for_test(provider: Provider, profile: Profile) -> Self {
        Self {
            name: "fixture".into(),
            providers: Arc::new(BTreeMap::from([(profile.provider.clone(), provider)])),
            profile,
            http: Client::builder().no_proxy().build().unwrap(),
            settings: "/unused/settings.toml".into(),
            sessions: HashMap::new(),
            monitor: Monitor::default(),
        }
    }

    pub(crate) fn channel_status(&self, channel: Channel) -> channel_status::Reporter {
        self.monitor.channel(&self.name, channel)
    }

    fn check_secrets(&self) -> Result<()> {
        let p = &self.profile;
        if let Some(key) = &p.api_key_env {
            credential(&self.name, key)?;
        }
        if let Some(t) = &p.telegram {
            telegram_token(&self.name, t)?;
        }
        if let Some(s) = &p.hooks.system_one
            && s.enabled
        {
            credential(&self.name, &s.token_env)?;
        }
        Ok(())
    }
    pub(crate) async fn reply(&mut self, text: &str, route: &Route<'_>) -> Result<Option<String>> {
        let text = text.trim();
        if text.is_empty() || text.len() > 16_384 || !route.still_allowed()? {
            return Ok(None);
        }
        let whatsapp_decision = matches!(route, Route::WhatsApp { .. })
            && self
                .profile
                .whatsapp
                .as_ref()
                .is_some_and(|settings| settings.policy.requires_decision());
        if whatsapp_decision {
            let Some(settings) = self.profile.hooks.system_one.as_ref().filter(|s| s.enabled)
            else {
                return Ok(None);
            };
            if decision(&self.http, &self.name, settings, text)
                .await?
                .rejection()
                .is_some()
                || !route.still_allowed()?
            {
                return Ok(None);
            }
        }
        let scope = route.scope();
        if crate::handoff_commands::recognizes(text) {
            let private = scope.private
                && !matches!(route, Route::Telegram { sender, chat, .. } if sender != chat);
            if !private {
                return Ok(None);
            }
            if self.profile.handoff_peers.is_empty() {
                return Ok(Some("Handoffs are disabled on this profile.".into()));
            }
            let directory = self
                .settings
                .parent()
                .context("missing settings directory")?;
            let policy = Config::load(&self.settings)?;
            if policy
                .profiles
                .get(&self.name)
                .is_none_or(|profile| profile.handoff_peers.is_empty())
            {
                return Ok(Some("Handoffs are disabled on this profile.".into()));
            }
            let actor = crate::handoff::Endpoint {
                profile: self.name.clone(),
                actor: scope.actor,
            };
            let outcome = crate::handoff_commands::dispatch(
                directory,
                &policy,
                &actor,
                private,
                text,
                crate::telegram_receipts::now()?,
            );
            use crate::handoff_commands::Dispatch;
            return match outcome {
                Ok(Dispatch::Reply(message)) => Ok(Some(message)),
                Ok(Dispatch::Run(item)) => self.run_handoff(*item, &actor, route).await,
                Err(_) => Ok(Some(
                    "Handoff unavailable or invalid. See /handoff help.".into(),
                )),
            };
        }
        let session = (scope.conversation.clone(), scope.actor.clone());
        if text == "/new" || text == "!new" {
            if let Some(chat) = self.sessions.get_mut(&session)
                && !chat.current.is_empty()
            {
                chat.previous = std::mem::take(&mut chat.current);
                if let Some(retention) = &self.profile.history {
                    crate::history::open_for(&self.settings, &self.name, retention)?.save(
                        &session,
                        chat,
                        crate::telegram_receipts::now()?,
                    )?;
                }
            }
            return Ok(Some("Started a new session.".into()));
        }
        if self
            .profile
            .hooks
            .ignore_prefixes
            .iter()
            .any(|p| text.starts_with(p))
        {
            return Ok(None);
        }
        if text == "/history" {
            let archived;
            let previous = if let Some(chat) = self.sessions.get(&session) {
                chat.previous.as_slice()
            } else if let Some(retention) = &self.profile.history {
                let archive = crate::history::open_for(&self.settings, &self.name, retention)?;
                archived = archive.load(&session, crate::telegram_receipts::now()?)?;
                archived
                    .as_ref()
                    .map(|chat| {
                        if chat.current.is_empty() {
                            chat.previous.as_slice()
                        } else {
                            chat.current.as_slice()
                        }
                    })
                    .unwrap_or_default()
            } else {
                &[]
            };
            let reply = previous
                .iter()
                .map(|(user, assistant)| format!("You: {user}\nLauren: {assistant}"))
                .collect::<Vec<_>>()
                .join("\n\n");
            return Ok(Some(if reply.is_empty() {
                "No previous session in this chat.".into()
            } else {
                reply.chars().take(3000).collect()
            }));
        }
        if text == "/skills" {
            let skills = self
                .profile
                .skill_instructions()
                .map(|(name, _)| name)
                .collect::<Vec<_>>();
            return Ok(Some(if skills.is_empty() {
                "No profile skills configured.".into()
            } else {
                skills.join("\n")
            }));
        }
        if text == "/mcp"
            && self
                .profile
                .permissions
                .allows(&scope.actor, lauren::config::ReviewedAction::McpTool)
        {
            let tools = self
                .profile
                .mcp
                .iter()
                .flat_map(|(server, settings)| {
                    settings
                        .tools
                        .iter()
                        .map(move |tool| format!("{server}/{tool}"))
                })
                .collect::<Vec<_>>();
            return Ok(Some(if tools.is_empty() {
                "No profile MCP tools configured.".into()
            } else {
                tools.join("\n").chars().take(2800).collect()
            }));
        }
        if crate::actions::recognizes(text) {
            let directory = self
                .settings
                .parent()
                .context("missing settings directory")?;
            let (reply, call) =
                crate::actions::dispatch_turn(directory, &self.name, text, &scope, &self.profile)?;
            if let Some(call) = call {
                let result = crate::mcp::call(
                    &self.http,
                    &self.name,
                    &call.server,
                    &call.tool,
                    call.arguments.clone(),
                )
                .await;
                let (message, output) = match result {
                    Ok(output) => (
                        "MCP request completed. The requester can read it with /results.",
                        output,
                    ),
                    Err(_) => (
                        "MCP request failed or its outcome is unconfirmed.",
                        "MCP request failed or its outcome is unconfirmed.".into(),
                    ),
                };
                crate::actions::save_mcp_result(directory, &self.name, call, output)?;
                return Ok(Some(message.into()));
            }
            return Ok(Some(reply));
        }
        use crate::profile_state::Lookup;
        if let Some((command, query)) = text.split_once(char::is_whitespace) {
            let mode = match command {
                "/recall" => Some(Lookup::Memory),
                "/knowledge" => Some(Lookup::Knowledge),
                "/learned" => Some(Lookup::Learned),
                _ => None,
            };
            if let Some(mode) = mode {
                let matches = crate::profile_state::chat_lookup(
                    &self.settings,
                    &self.name,
                    &scope.actor,
                    &scope.conversation,
                    mode,
                    query.trim(),
                )?;
                return Ok(Some(
                    matches.unwrap_or_else(|| "No matching records in this chat.".into()),
                ));
            }
        }
        if matches!(text, "/recall" | "/knowledge" | "/learned") {
            return Ok(Some(
                "Enter a search term or question after the command.".into(),
            ));
        }
        if !whatsapp_decision
            && let Some(settings) = &self.profile.hooks.system_one
            && let Some(message) = decision(&self.http, &self.name, settings, text)
                .await?
                .rejection()
        {
            return Ok(route.still_allowed()?.then(|| message.into()));
        }
        if !route.still_allowed()? {
            return Ok(None);
        }
        if self.sessions.len() >= 32
            && !self.sessions.contains_key(&session)
            && let Some(old) = self.sessions.keys().next().cloned()
        {
            self.sessions.remove(&old);
        }
        if !self.sessions.contains_key(&session)
            && let Some(retention) = &self.profile.history
        {
            let archive = crate::history::open_for(&self.settings, &self.name, retention)?;
            if let Some(saved) = archive.load(&session, crate::telegram_receipts::now()?)? {
                self.sessions.insert(
                    session.clone(),
                    Session {
                        previous: if saved.current.is_empty() {
                            saved.previous
                        } else {
                            saved.current
                        },
                        current: Vec::new(),
                    },
                );
            }
        }
        let empty = Vec::new();
        let history = self
            .sessions
            .get(&session)
            .map(|s| &s.current)
            .unwrap_or(&empty);
        let turn = ModelTurn {
            interactive_portal: false,
            conversation_session: None,
            client: &self.http,
            profile_name: &self.name,
            providers: &self.providers,
            profile: &self.profile,
            history,
            prompt: text,
        };
        let preview_enabled =
            self.profile.stream_replies && !matches!(route, Route::WhatsApp { .. });
        let safe = if preview_enabled {
            let (tx, rx) = watch::channel(String::new());
            let produce = async {
                let mut reply = String::new();
                let mut count = 0usize;
                let result = turn
                    .stream(
                        || route.still_allowed(),
                        |delta| {
                            let remaining = 3000 - count;
                            if remaining > 0 {
                                for c in delta.chars().take(remaining) {
                                    reply.push(c);
                                    count += 1;
                                }
                                tx.send_replace(reply.clone());
                            }
                            Ok(())
                        },
                    )
                    .await;
                drop(tx);
                result.map(|_| reply)
            };
            let (result, preview) = tokio::join!(produce, route.previews(&self.http, rx));
            route
                .finalize(
                    &self.http,
                    preview,
                    result.as_ref().ok().map(String::as_str),
                )
                .await?;
            result?
        } else {
            turn.answer(|| route.still_allowed())
                .await?
                .chars()
                .take(3000)
                .collect()
        };
        if !route.still_allowed()? {
            return Ok(None);
        }
        let entry = self.sessions.entry(session.clone()).or_default();
        let history = &mut entry.current;
        history.push((
            text.chars().take(2000).collect(),
            safe.chars().take(2000).collect(),
        ));
        if history.len() > 4 {
            history.remove(0);
        }
        if let Some(retention) = &self.profile.history
            && crate::history::open_for(&self.settings, &self.name, retention)
                .and_then(|archive| archive.save(&session, entry, crate::telegram_receipts::now()?))
                .is_err()
        {
            eprintln!("{}: saved history update failed", self.name);
        }
        if self.profile.hooks.audit_completed_turns {
            eprintln!("{}: model turn completed", self.name);
        }
        Ok((!preview_enabled).then_some(safe))
    }

    async fn run_handoff(
        &self,
        item: crate::handoff::Handoff,
        actor: &crate::handoff::Endpoint,
        route: &Route<'_>,
    ) -> Result<Option<String>> {
        if !route.still_allowed()? {
            return Ok(None);
        }
        let skipped = "Handoff consumed without generation: blocked by profile policy.";
        if self
            .profile
            .hooks
            .ignore_prefixes
            .iter()
            .any(|prefix| item.payload.starts_with(prefix))
        {
            return Ok(Some(skipped.into()));
        }
        if let Some(settings) = &self.profile.hooks.system_one
            && decision(&self.http, &self.name, settings, &item.payload)
                .await?
                .rejection()
                .is_some()
        {
            return Ok(route.still_allowed()?.then(|| skipped.into()));
        }
        if !route.still_allowed()? {
            return Ok(None);
        }
        // Pass the reviewed note only as untrusted user content. Do not enter
        // normal command dispatch or load/store session, history, or memory.
        let empty = History::new();
        let turn = ModelTurn {
            interactive_portal: false,
            conversation_session: None,
            client: &self.http,
            profile_name: &self.name,
            providers: &self.providers,
            profile: &self.profile,
            history: &empty,
            prompt: &item.payload,
        };
        let result = match turn.answer(|| route.still_allowed()).await {
            Ok(text) => crate::handoff_commands::rendered(
                actor,
                &text.chars().take(3000).collect::<String>(),
            ),
            Err(_) => {
                "Handoff consumed; no usable model reply. Submit a newly reviewed request to retry."
                    .into()
            }
        };
        if self.profile.hooks.audit_completed_turns {
            eprintln!("{}: reviewed handoff turn ended", self.name);
        }
        Ok(route.still_allowed()?.then_some(result))
    }
}

// Slack Socket Mode does not route a shared connection identity per profile.
// Reject exact credential reuse before launching any adapters.
fn require_distinct_slack_credentials<'a>(
    credentials: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    let mut app_tokens = HashSet::new();
    let mut bot_tokens = HashSet::new();
    for (app, bot) in credentials {
        ensure!(
            app_tokens.insert(app),
            "Slack app token configured for multiple profiles"
        );
        ensure!(
            bot_tokens.insert(bot),
            "Slack bot token configured for multiple profiles"
        );
    }
    Ok(())
}

pub async fn run(cfg: Config, settings: &Path) -> Result<()> {
    run_inner(cfg, settings, Monitor::default(), || Ok(())).await
}

pub(crate) async fn run_inner(
    cfg: Config,
    settings: &Path,
    monitor: Monitor,
    ready: impl FnOnce() -> Result<()>,
) -> Result<()> {
    use crate::telegram_receipts::Receipts;
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let settings = settings.canonicalize().context("resolve settings path")?;
    let directory = settings.parent().context("missing settings directory")?;
    let _installation_guard = crate::backup::guard(directory)?;
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(50))
        .build()?;
    let mut jobs = JoinSet::<Result<()>>::new();
    let (shutdown, stop) = watch::channel(false);
    let mut wa_stopped = Vec::new();
    let mut runtimes = Vec::new();
    let providers = Arc::new(cfg.providers);
    for (name, profile) in cfg.profiles {
        // Draft and terminal-only profiles have no adapter to start.
        if !profile.has_gateway() {
            continue;
        }
        let runtime = Runtime {
            name: name.clone(),
            providers: Arc::clone(&providers),
            profile,
            http: http.clone(),
            sessions: HashMap::new(),
            settings: settings.clone(),
            monitor: monitor.clone(),
        };
        runtime
            .check_secrets()
            .with_context(|| format!("{name}: credential check failed"))?;
        let slack = runtime
            .profile
            .slack
            .clone()
            .map(|cfg| -> Result<_> {
                let app = credential(&name, &cfg.app_token_env)?;
                let bot = credential(&name, &cfg.bot_token_env)?;
                ensure!(app.starts_with("xapp-"), "expected Slack app token");
                ensure!(bot.starts_with("xoxb-"), "expected Slack bot token");
                let receipts = Receipts::for_slack(directory, &name)?;
                Ok((cfg, app, bot, receipts))
            })
            .transpose()
            .with_context(|| format!("{name}: Slack credential check failed"))?;
        let telegram = runtime
            .profile
            .telegram
            .clone()
            .map(|cfg| -> Result<_> {
                let token = telegram_token(&name, &cfg)?;
                let bot = telegram_identity(
                    &token,
                    runtime
                        .profile
                        .telegram_link
                        .as_ref()
                        .map(|link| link.bot_id),
                )?;
                let receipts = Receipts::open(directory, bot)
                    .with_context(|| format!("{name}: cannot open Telegram receipt state"))?;
                Ok((cfg, token, receipts))
            })
            .transpose()?;
        let whatsapp = if let Some(cfg) = runtime.profile.whatsapp.clone() {
            let account = crate::whatsapp::Account::open(directory, &name, &cfg)?;
            let store = account.device_store(&cfg, true).await?;
            Some((cfg, account, store))
        } else {
            None
        };
        runtimes.push((name, runtime, slack, telegram, whatsapp));
    }
    require_distinct_slack_credentials(runtimes.iter().filter_map(|(_, _, slack, _, _)| {
        slack
            .as_ref()
            .map(|(_, app, bot, _)| (app.as_str(), bot.as_str()))
    }))?;
    for (name, runtime, slack, telegram, whatsapp) in runtimes {
        if let Some((cfg, app, bot, receipts)) = slack {
            let name = name.clone();
            let copy = runtime.clone();
            let mut stop = stop.clone();
            jobs.spawn(async move {
                tokio::select! {
                    _ = slack_forever(name, copy, cfg, app, bot, receipts) => {},
                    _ = stop.changed() => {},
                }
                Ok(())
            });
        }
        if let Some((cfg, account, store)) = whatsapp {
            let worker = runtime.clone();
            let stop = stop.clone();
            let (ack, stopped) = tokio::sync::oneshot::channel();
            wa_stopped.push(stopped);
            jobs.spawn(async move {
                let result = crate::whatsapp::run(worker, cfg, account, store, stop).await;
                let _ = ack.send(());
                result
            });
        }
        if let Some((cfg, token, receipts)) = telegram {
            let api = format!("https://api.telegram.org/bot{token}");
            let mut stop = stop.clone();
            jobs.spawn(async move {
                tokio::select! {
                    _ = telegram_forever(name, runtime, cfg, api, receipts) => {},
                    _ = stop.changed() => {},
                }
                Ok(())
            });
        }
    }
    ensure!(!jobs.is_empty(), "no chat account configured");
    ready()?;
    let result = tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.map_err(Into::into),
        _ = term.recv() => Ok(()),
        ended = jobs.join_next() => match ended {
            Some(Ok(Err(error))) => Err(error),
            _ => Err(anyhow::anyhow!("adapter task stopped unexpectedly")),
        },
    };
    shutdown.send_replace(true);
    let clean = tokio::time::timeout(
        Duration::from_secs(10),
        futures_util::future::join_all(wa_stopped),
    )
    .await;
    jobs.abort_all();
    let mut adapter_error = None;
    while let Some(joined) = jobs.join_next().await {
        if let Ok(Err(error)) = joined {
            adapter_error = Some(error);
        }
    }
    result?;
    if let Some(error) = adapter_error {
        return Err(error);
    }
    ensure!(clean.is_ok(), "WhatsApp shutdown timed out");
    Ok(())
}

async fn api_ok(response: reqwest::Response) -> Result<Value> {
    let doc = lauren::provider::setup_json(response).await?;
    ensure!(doc["ok"] == true, "transport API rejected request");
    Ok(doc)
}

pub(crate) fn telegram_token(profile: &str, cfg: &Telegram) -> Result<String> {
    let token = credential(profile, &cfg.token_env)?;
    let (id, tail) = token
        .split_once(':')
        .context("invalid Telegram token format")?;
    ensure!(
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !tail.is_empty()
            && tail
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "invalid Telegram token format"
    );
    Ok(token)
}

fn telegram_identity(token: &str, expected: Option<i64>) -> Result<u64> {
    let (id, _) = token
        .split_once(':')
        .context("invalid Telegram token format")?;
    let bot = id
        .parse::<u64>()
        .map_err(|_| anyhow::anyhow!("invalid Telegram bot ID"))?;
    ensure!(
        expected.is_none_or(|linked| u64::try_from(linked) == Ok(bot)),
        "Telegram credential does not match the bot linked to this profile"
    );
    Ok(bot)
}

async fn telegram_call(http: &Client, api: &str, method: &str, body: Value) -> Result<Value> {
    // Telegram places its bot token in the URL, so do not expose transport errors.
    let response = http
        .post(format!("{api}/{method}"))
        .json(&body)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Telegram transport unavailable"))?;
    api_ok(response).await
}

async fn telegram_updates(
    http: &Client,
    api: &str,
    offset: i64,
) -> std::result::Result<Vec<Value>, crate::telegram_poll::Failure> {
    use crate::telegram_poll::{Failure, MAX_BODY_BYTES, parse};
    let mut response = http
        .post(format!("{api}/getUpdates"))
        .json(&json!({"offset":offset,"timeout":25,"limit":10,"allowed_updates":["message"]}))
        .send()
        .await
        .map_err(|_| Failure::Transient)?;
    let status = response.status().as_u16();
    let retry_header = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    // Use a valid rate-limit header or status even if an upstream proxy corrupts the body.
    let fallback = || {
        parse(status, retry_header.as_deref(), &[])
            .err()
            .unwrap_or(Failure::Transient)
    };
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if bytes.len().saturating_add(chunk.len()) <= MAX_BODY_BYTES => {
                bytes.extend_from_slice(&chunk)
            }
            Ok(None) => break,
            Ok(Some(_)) | Err(_) => return Err(fallback()),
        }
    }
    parse(status, retry_header.as_deref(), &bytes)
}

async fn telegram_forever(
    name: String,
    mut rt: Runtime,
    cfg: Telegram,
    api: String,
    mut receipts: crate::telegram_receipts::Receipts,
) {
    use crate::reconnect::{RECONNECT_INITIAL_BACKOFF, jittered, next_backoff};
    let status = rt.channel_status(Channel::Telegram);
    let mut cursor = crate::telegram_poll::Cursor::default();
    let mut backoff = RECONNECT_INITIAL_BACKOFF;
    report_interrupted(&receipts, &name, "Telegram");
    eprintln!("{name}: Telegram polling");
    loop {
        let observed_at = crate::telegram_receipts::now().ok();
        let mut offset = cursor.for_poll(observed_at);
        let updates = match telegram_updates(&rt.http, &api, offset).await {
            Ok(updates) => {
                status.transport(Transport::Ready);
                backoff = RECONNECT_INITIAL_BACKOFF;
                updates
            }
            Err(failure) => {
                status.transport(Transport::Reconnecting);
                let delay = crate::telegram_poll::delay(&failure, jittered(backoff));
                eprintln!(
                    "{name}: Telegram {}; retrying in {}s",
                    failure.summary(),
                    delay.as_secs().max(1)
                );
                sleep(delay).await;
                backoff = next_backoff(backoff);
                continue;
            }
        };
        for update in &updates {
            let Some(id) = update["update_id"].as_i64() else {
                continue;
            };
            if id < offset {
                continue;
            }
            // Parsing validated IDs and sorted this batch before we advance.
            let Some((chat, sender, text)) = telegram_private(&update["message"])
                .filter(|(_, sender, _)| cfg.allowed_users.contains(sender))
            else {
                offset = cursor.advance(id, observed_at);
                continue;
            };
            let claim = tokio::task::block_in_place(|| {
                crate::telegram_receipts::now().and_then(|now| receipts.claim(id, now))
            });
            match claim {
                Ok(false) => {
                    offset = cursor.advance(id, observed_at);
                    continue;
                }
                Ok(true) => offset = cursor.advance(id, observed_at),
                Err(_) => {
                    eprintln!(
                        "{name}: Telegram receipt write failed or state full; pausing polling for 30s"
                    );
                    sleep(Duration::from_secs(30)).await;
                    // Do not acknowledge this update or any later item in this batch.
                    break;
                }
            }
            status.inbound();
            let route = Route::Telegram {
                sender,
                api: &api,
                chat,
                draft: id.max(1),
            };
            let delivered = match rt.reply(text, &route).await {
                Ok(Some(reply)) => {
                    if telegram_call(
                        &rt.http,
                        &api,
                        "sendMessage",
                        telegram_payload(chat, &reply),
                    )
                    .await
                    .is_err()
                    {
                        status.reply(ReplyState::Unconfirmed);
                        eprintln!("{name}: Telegram reply unconfirmed; not automatically resent");
                        false
                    } else {
                        status.reply(ReplyState::Accepted);
                        true
                    }
                }
                Ok(None) => true,
                Err(_) => {
                    eprintln!("{name}: Telegram turn failed");
                    false
                }
            };
            record_delivery(&mut receipts, &id, delivered, &name);
        }
    }
}

pub(crate) enum Route<'a> {
    WhatsApp {
        chat: &'a str,
        still_allowed: &'a (dyn Fn() -> Result<bool> + Sync),
    },
    Slack {
        sender: &'a str,
        private: bool,
        token: &'a str,
        channel: &'a str,
        root: &'a str,
    },
    Telegram {
        sender: i64,
        api: &'a str,
        chat: i64,
        draft: i64,
    },
}

async fn slack_api(http: &Client, token: &str, method: &str, body: Value) -> Result<Value> {
    let response = http
        .post(format!("https://slack.com/api/{method}"))
        .timeout(Duration::from_secs(4))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Slack send status unknown"))?;
    api_ok(response).await
}

impl Route<'_> {
    fn still_allowed(&self) -> Result<bool> {
        match self {
            Self::WhatsApp { still_allowed, .. } => still_allowed(),
            _ => Ok(true),
        }
    }

    fn scope(&self) -> crate::actions::Scope {
        match self {
            Self::Slack {
                sender,
                channel,
                root,
                private,
                ..
            } => crate::actions::Scope {
                actor: format!("slack:{sender}"),
                conversation: format!("slack:{channel}:{root}"),
                private: *private,
            },
            Self::WhatsApp { chat, .. } => crate::actions::Scope {
                actor: format!("whatsapp:{chat}"),
                conversation: format!("whatsapp:{chat}"),
                private: true,
            },
            Self::Telegram { sender, chat, .. } => crate::actions::Scope {
                actor: format!("telegram:{sender}"),
                conversation: format!("telegram:{chat}"),
                private: true,
            },
        }
    }

    async fn previews(&self, http: &Client, mut rx: watch::Receiver<String>) -> SlackPreview {
        let mut slack = SlackPreview::None;
        while rx.changed().await.is_ok() {
            // Skip a late preview when a quick response is already complete.
            if rx.has_changed().is_err() {
                break;
            }
            let text = rx.borrow_and_update().clone();
            if text.trim().is_empty() {
                continue;
            }
            match self {
                Self::Slack {
                    token,
                    channel,
                    root,
                    ..
                } => {
                    let labeled = format!("Generating…\n\n{text}");
                    match &slack {
                        SlackPreview::None => {
                            let reply = slack_api(
                                http,
                                token,
                                "chat.postMessage",
                                slack_payload(channel, root, &labeled),
                            )
                            .await;
                            slack = SlackPreview::from_response(reply.as_ref().ok(), channel);
                        }
                        SlackPreview::Tracked(ts) => {
                            if slack_api(
                                http,
                                token,
                                "chat.update",
                                json!({"channel":channel,"ts":ts,"text":labeled,"mrkdwn":false}),
                            )
                            .await
                            .is_err()
                            {
                                break;
                            }
                        }
                        SlackPreview::Unconfirmed => break,
                    }
                }
                Self::WhatsApp { .. } => break,
                Self::Telegram {
                    api, chat, draft, ..
                } => {
                    let result = tokio::time::timeout(
                        Duration::from_secs(3),
                        telegram_call(
                            http,
                            api,
                            "sendMessageDraft",
                            json!({"chat_id":chat,"draft_id":draft,"text":text}),
                        ),
                    )
                    .await;
                    if !matches!(result, Ok(Ok(_))) {
                        break;
                    }
                }
            }
            sleep(Duration::from_millis(1000)).await;
        }
        slack
    }

    async fn finalize(
        &self,
        http: &Client,
        preview: SlackPreview,
        text: Option<&str>,
    ) -> Result<()> {
        match self {
            Self::WhatsApp { .. } => {}
            Self::Telegram { api, chat, .. } => {
                if let Some(text) = text {
                    telegram_call(http, api, "sendMessage", telegram_payload(*chat, text)).await?;
                }
            }
            Self::Slack {
                token,
                channel,
                root,
                ..
            } => {
                let unknown = matches!(preview, SlackPreview::Unconfirmed);
                match preview.finish(text.is_some()) {
                    Final::Post => {
                        slack_api(
                            http,
                            token,
                            "chat.postMessage",
                            slack_payload(channel, root, text.unwrap_or_default()),
                        )
                        .await?;
                    }
                    Final::Update(ts) => {
                        slack_api(
                            http,
                            token,
                            "chat.update",
                            json!({"channel":channel,"ts":ts,"text":text,"mrkdwn":false}),
                        )
                        .await?;
                    }
                    Final::Delete(ts) => {
                        slack_api(
                            http,
                            token,
                            "chat.delete",
                            json!({"channel":channel,"ts":ts}),
                        )
                        .await?;
                    }
                    Final::None if unknown => {
                        anyhow::bail!("Slack preview creation unconfirmed; not reposting")
                    }
                    Final::None => {}
                }
            }
        }
        Ok(())
    }
}

fn record_delivery<K: crate::telegram_receipts::ReceiptKey>(
    receipts: &mut crate::telegram_receipts::Receipts<K>,
    id: &K,
    settled: bool,
    profile: &str,
) {
    let outcome = if settled {
        Outcome::Settled
    } else {
        Outcome::Unconfirmed
    };
    if tokio::task::block_in_place(|| receipts.finish(id, outcome)).is_err() {
        eprintln!("{profile}: delivery outcome could not be recorded");
    }
}

fn report_interrupted<K: crate::telegram_receipts::ReceiptKey>(
    receipts: &crate::telegram_receipts::Receipts<K>,
    profile: &str,
    channel: &str,
) {
    if let Ok(now) = crate::telegram_receipts::now() {
        let (interrupted, unconfirmed) = receipts.unresolved(now);
        if interrupted != 0 || unconfirmed != 0 {
            eprintln!(
                "{profile}: {channel} delivery state has {interrupted} interrupted claims and {unconfirmed} unconfirmed outcomes; no automatic replay"
            );
        }
    }
}

type SlackReceipts = crate::telegram_receipts::Receipts<String>;

fn queue_slack(
    payload: &Value,
    cfg: &Slack,
    receipts: &mut SlackReceipts,
    tx: &mpsc::Sender<Value>,
) -> Result<bool> {
    let event = &payload["event"];
    let Some((channel, sender, _, _)) = slack_ingress(event) else {
        return Ok(true);
    };
    if !cfg.allowed_users.iter().any(|u| u == sender)
        || (event["channel_type"] != "im" && !cfg.allowed_channels.iter().any(|c| c == channel))
    {
        return Ok(true);
    }
    let Some(id) = payload["event_id"].as_str() else {
        return Ok(true);
    };
    use crate::telegram_receipts::ReceiptKey;
    let id = id.to_owned();
    if !id.valid() {
        return Ok(true);
    }
    let now = crate::telegram_receipts::now()?;
    if receipts.contains_recent(&id, now) {
        return Ok(true);
    }
    let Ok(slot) = tx.try_reserve() else {
        return Ok(false);
    };
    if receipts.claim(id.clone(), now)? {
        slot.send(json!({"event_id": id, "event": event}));
    }
    Ok(true)
}

async fn slack_forever(
    name: String,
    mut rt: Runtime,
    cfg: Slack,
    app: String,
    bot: String,
    receipts: SlackReceipts,
) {
    let status = rt.channel_status(Channel::Slack);
    report_interrupted(&receipts, &name, "Slack");
    let receipts = std::sync::Mutex::new(receipts);
    let (tx, mut rx) = mpsc::channel::<Value>(64);
    let http = rt.http.clone();
    let connection = async {
        use crate::reconnect::{
            RECONNECT_INITIAL_BACKOFF, RECONNECT_STABLE_AFTER, jittered, next_backoff,
        };
        let mut backoff = RECONNECT_INITIAL_BACKOFF;
        loop {
            let started = std::time::Instant::now();
            if slack_connection(&http, &app, &cfg, &receipts, &tx, &status)
                .await
                .is_err()
            {
                eprintln!("{name}: Slack transport disconnected");
            }
            status.transport(Transport::Reconnecting);
            if started.elapsed() >= RECONNECT_STABLE_AFTER {
                backoff = RECONNECT_INITIAL_BACKOFF;
            }
            sleep(jittered(backoff)).await;
            backoff = next_backoff(backoff);
        }
    };
    let worker = async {
        while let Some(payload) = rx.recv().await {
            let event = &payload["event"];
            let Some(id) = payload["event_id"].as_str() else {
                continue;
            };
            let Some((channel, sender, root, text)) = slack_ingress(event) else {
                continue;
            };
            status.inbound();
            let route = Route::Slack {
                sender,
                private: event["channel_type"] == "im",
                token: &bot,
                channel,
                root,
            };
            let settled = match rt.reply(text, &route).await {
                Ok(Some(reply)) => {
                    if slack_api(
                        &rt.http,
                        &bot,
                        "chat.postMessage",
                        slack_payload(channel, root, &reply),
                    )
                    .await
                    .is_err()
                    {
                        status.reply(ReplyState::Unconfirmed);
                        eprintln!("{name}: Slack reply unconfirmed; not automatically resent");
                        false
                    } else {
                        status.reply(ReplyState::Accepted);
                        true
                    }
                }
                Ok(None) => true,
                Err(_) => {
                    eprintln!("{name}: Slack turn failed");
                    false
                }
            };
            if let Ok(mut receipts) = receipts.lock() {
                record_delivery(&mut receipts, &id.to_owned(), settled, &name);
            }
        }
    };
    tokio::join!(connection, worker);
}

fn slack_retry_after(header: Option<&reqwest::header::HeaderValue>) -> Duration {
    let seconds = header
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(1);
    Duration::from_secs(seconds.clamp(1, 3600))
}

async fn slack_connection(
    http: &Client,
    app: &str,
    cfg: &Slack,
    receipts: &std::sync::Mutex<SlackReceipts>,
    tx: &mpsc::Sender<Value>,
    status: &channel_status::Reporter,
) -> Result<()> {
    let response = http
        .post("https://slack.com/api/apps.connections.open")
        .bearer_auth(app)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("cannot open Slack Socket Mode"))?;
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let delay = slack_retry_after(response.headers().get(reqwest::header::RETRY_AFTER));
        sleep(delay).await;
        anyhow::bail!("Slack connection was rate limited");
    }
    let doc = api_ok(response).await?;
    let raw = doc["url"].as_str().context("missing Slack socket URL")?;
    let url = reqwest::Url::parse(raw).map_err(|_| anyhow::anyhow!("invalid Slack socket URL"))?;
    ensure!(
        url.scheme() == "wss"
            && url
                .host_str()
                .is_some_and(|h| h == "slack.com" || h.ends_with(".slack.com")),
        "unexpected Slack socket endpoint"
    );
    let limit = Some(256 * 1024);
    let config = WebSocketConfig::default()
        .max_frame_size(limit)
        .max_message_size(limit);
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(15),
        connect_async_with_config(raw, Some(config), false),
    )
    .await??;
    eprintln!("Slack Socket Mode connected");
    slack_frames(ws, cfg, receipts, tx, status).await
}

async fn slack_frames<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut ws: tokio_tungstenite::WebSocketStream<S>,
    cfg: &Slack,
    receipts: &std::sync::Mutex<SlackReceipts>,
    tx: &mpsc::Sender<Value>,
    status: &channel_status::Reporter,
) -> Result<()> {
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(90), ws.next()).await? {
        match frame? {
            Message::Text(raw) => {
                let Ok(env) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                if env["type"] == "hello" {
                    status.transport(Transport::Ready);
                    continue;
                }
                if env["type"] == "disconnect" {
                    return Ok(());
                }
                let Some(id) = env["envelope_id"].as_str() else {
                    continue;
                };
                if env["type"] == "events_api"
                    && !tokio::task::block_in_place(|| {
                        let mut receipts = receipts
                            .lock()
                            .map_err(|_| anyhow::anyhow!("Slack receipt lock unavailable"))?;
                        queue_slack(&env["payload"], cfg, &mut receipts, tx)
                    })?
                {
                    continue;
                }
                tokio::time::timeout(
                    Duration::from_secs(5),
                    ws.send(Message::Text(json!({"envelope_id":id}).to_string().into())),
                )
                .await??;
            }
            Message::Ping(bytes) => {
                tokio::time::timeout(Duration::from_secs(5), ws.send(Message::Pong(bytes)))
                    .await??
            }
            Message::Close(_) => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod slack_profile_tests {
    use super::require_distinct_slack_credentials;

    #[test]
    fn distinct_slack_credentials_can_serve_separate_profiles() {
        assert!(
            require_distinct_slack_credentials([
                ("xapp-example-a", "xoxb-example-a"),
                ("xapp-example-b", "xoxb-example-b"),
            ])
            .is_ok()
        );
    }

    #[test]
    fn shared_app_or_bot_credentials_fail_closed_without_echoing_values() {
        for duplicate in [
            ("xapp-example-a", "xoxb-example-b"),
            ("xapp-example-b", "xoxb-example-a"),
        ] {
            let error = require_distinct_slack_credentials([
                ("xapp-example-a", "xoxb-example-a"),
                duplicate,
            ])
            .unwrap_err()
            .to_string();
            assert!(error.contains("multiple profiles"));
            assert!(!error.contains("xapp-"));
            assert!(!error.contains("xoxb-"));
        }
    }
}

#[cfg(test)]
mod chat_acceptance {
    use super::*;

    #[test]
    fn slack_filters_before_claim_and_replays_after_restart_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Slack {
            app_token_env: "APP".into(),
            bot_token_env: "BOT".into(),
            allowed_users: vec!["U1".into()],
            allowed_channels: vec!["C1".into()],
        };
        let event = |id, user, channel| json!({"event_id":id,"event":{"type":"app_mention","channel":channel,"user":user,"ts":"1.2","text":"hi"}});
        let (tx, mut rx) = mpsc::channel(1);
        let mut receipts = SlackReceipts::for_slack(dir.path(), "one").unwrap();
        for payload in [event("Ev1", "U2", "C1"), event("Ev1", "U1", "C2")] {
            assert!(queue_slack(&payload, &cfg, &mut receipts, &tx).unwrap());
            assert!(rx.try_recv().is_err());
        }
        let first = event("Ev1", "U1", "C1");
        assert!(queue_slack(&first, &cfg, &mut receipts, &tx).unwrap());
        assert!(
            queue_slack(&first, &cfg, &mut receipts, &tx).unwrap(),
            "acknowledge an existing receipt even when the queue is full"
        );
        let next = event("Ev2", "U1", "C1");
        assert!(!queue_slack(&next, &cfg, &mut receipts, &tx).unwrap());
        assert_eq!(rx.try_recv().unwrap()["event"]["ts"], "1.2");
        drop(receipts);
        let mut receipts = SlackReceipts::for_slack(dir.path(), "one").unwrap();
        assert!(queue_slack(&first, &cfg, &mut receipts, &tx).unwrap());
        assert!(rx.try_recv().is_err());
        assert!(queue_slack(&next, &cfg, &mut receipts, &tx).unwrap());
        assert!(rx.try_recv().is_ok());
        let mut isolated = SlackReceipts::for_slack(dir.path(), "two").unwrap();
        assert!(queue_slack(&first, &cfg, &mut isolated, &tx).unwrap());
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn slack_connection_honors_bounded_retry_after() {
        use reqwest::header::HeaderValue;
        for (value, seconds) in [("27", 27), ("100000", 3600), ("bad", 1)] {
            assert_eq!(
                slack_retry_after(Some(&HeaderValue::from_static(value))),
                Duration::from_secs(seconds)
            );
        }
    }

    #[test]
    fn encrypted_archive_is_scoped_and_expires() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("history.sqlite");
        let archive = crate::history::Archive::open(&db, &"aa".repeat(32), 7)?;
        let scope = ("telegram:17".into(), "telegram:17".into());
        let other = ("telegram:17".into(), "telegram:18".into());
        let session = Session {
            current: vec![("private question".into(), "private answer".into())],
            previous: vec![],
        };
        archive.save(&scope, &session, 1_000)?;
        drop(archive);
        assert!(
            !std::fs::read(&db)?
                .windows(14)
                .any(|w| w == b"private answer")
        );
        let reopened = crate::history::Archive::open(&db, &"aa".repeat(32), 7)?;
        assert_eq!(
            reopened.load(&scope, 1_001)?.unwrap().current,
            session.current
        );
        assert!(reopened.load(&other, 1_001)?.is_none());
        assert!(reopened.load(&scope, 1_000 + 7 * 86400)?.is_none());
        let restore = tempfile::tempdir()?;
        // A filename-bound archive can be restored in a new installation directory.
        let copy = restore.path().join("history.sqlite");
        std::fs::copy(&db, &copy)?;
        let restored = crate::history::Archive::open(&copy, &"aa".repeat(32), 7)?;
        assert_eq!(
            restored.load(&scope, 1_001)?.unwrap().current,
            session.current
        );
        let wrong_key = crate::history::Archive::open(&db, &"bb".repeat(32), 7)?;
        assert!(wrong_key.load(&scope, 1_001).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn new_chat_history_and_denials_do_not_invoke_the_provider() {
        let mut cfg: Config = toml::from_str(crate::EXAMPLE).unwrap();
        let (_, profile) = cfg.profiles.pop_first().unwrap();
        let provider = cfg.providers.remove(&profile.provider).unwrap();
        let mut runtime = Runtime::for_test(provider.clone(), profile.clone());
        let mut other = Runtime::for_test(provider, profile);
        other.name = "second".into();
        let slack = |actor, channel, thread| Route::Slack {
            sender: actor,
            private: false,
            token: "fixture",
            channel,
            root: thread,
        };
        let original = slack("U1", "C1", "1.2");
        let key = ("slack:C1:1.2".into(), "slack:U1".into());
        runtime.sessions.insert(
            key.clone(),
            Session {
                current: vec![("private question".into(), "private answer".into())],
                previous: vec![],
            },
        );
        runtime.reply("/new", &original).await.unwrap();
        assert!(runtime.sessions[&key].current.is_empty());
        for different_chat in [
            slack("U2", "C1", "1.2"),
            slack("U1", "C2", "1.2"),
            slack("U1", "C1", "1.3"),
        ] {
            assert!(
                runtime
                    .reply("/history", &different_chat)
                    .await
                    .unwrap()
                    .unwrap()
                    .starts_with("No previous")
            );
        }
        assert!(
            other
                .reply("/history", &original)
                .await
                .unwrap()
                .unwrap()
                .starts_with("No previous")
        );
        assert!(
            runtime
                .reply("/history", &original)
                .await
                .unwrap()
                .unwrap()
                .contains("private answer")
        );

        // Missing hook credentials would fail if an action ever reached the hook.
        runtime.profile.hooks.system_one = Some(lauren::config::SystemOne {
            enabled: true,
            endpoint: "http://127.0.0.1:1".into(),
            token_env: "LAUREN_MISSING_HOOK_TEST_KEY".into(),
            timeout_ms: 3000,
            model: "fixture".into(),
        });
        runtime.profile.hooks.audit_completed_turns = true;
        for command in [
            "/terminal list",
            "/system list",
            "/mcp list",
            "/tool list",
            "/integration list",
            "/approve any",
        ] {
            assert!(
                runtime
                    .reply(command, &original)
                    .await
                    .unwrap()
                    .unwrap()
                    .starts_with("Denied")
            );
        }
        runtime.profile.hooks.ignore_prefixes = vec!["ignored".into()];
        assert_eq!(
            runtime.reply("ignored turn", &original).await.unwrap(),
            None
        );
        assert!(runtime.sessions[&key].current.is_empty());
    }
}

#[cfg(test)]
#[path = "daemon_transport_tests.rs"]
mod transport_tests;

#[cfg(test)]
mod telegram_identity_tests {
    use super::telegram_identity;

    #[test]
    fn managed_credential_identity_is_required_but_manual_tokens_still_work() {
        assert_eq!(telegram_identity("42:fixture", Some(42)).unwrap(), 42);
        assert_eq!(telegram_identity("43:fixture", None).unwrap(), 43);
        let error = telegram_identity("43:fixture", Some(42)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Telegram credential does not match the bot linked to this profile"
        );
    }
}
