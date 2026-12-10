use crate::daemon::channel_status::{Channel, ReplyState, Reporter, Transport};
mod activity;
mod qr;
mod queue;

pub(crate) use activity::recent_activity;
pub use qr::{QrUpdate, pair_qr};

use crate::daemon::{Route, Runtime};
use anyhow::{Context, Result, bail, ensure};
use lauren::config::WhatsApp;
use queue::{Queue, Turn};
use rustix::fs::{Mode, OFlags, open, openat};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, IsTerminal, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{oneshot, watch};
use whatsapp_rust::{
    pair_code::PairCodeOptions, prelude::*, store::DeviceStore, waproto::whatsapp::Message,
};

fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}

pub struct Account {
    directory: PathBuf,
    dir: File,
    _lock: File,
}

fn private_file(dir: &File, name: &Path, access: OFlags) -> Result<File> {
    let file = File::from(openat(
        dir,
        name,
        access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0,
        "WhatsApp state files must be private regular files owned by this user"
    );
    Ok(file)
}

fn check_state_files(path: &Path, dir: &File) -> Result<()> {
    // Includes SQLite journal, WAL and shared-memory sidecars left after a stop.
    for entry in fs::read_dir(path)? {
        private_file(dir, Path::new(&entry?.file_name()), OFlags::RDONLY)
            .context("Unsafe or inaccessible WhatsApp state file")?;
    }
    Ok(())
}

fn valid_account(number: &str) -> bool {
    (5..=15).contains(&number.len())
        && !number.starts_with('0')
        && number.bytes().all(|c| c.is_ascii_digit())
}

fn open_private_account_directory(directory: &Path) -> Result<File> {
    let dir = File::from(open(
        directory,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = dir.metadata()?;
    ensure!(
        meta.is_dir()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "WhatsApp state requires a private directory owned by this user"
    );
    Ok(dir)
}

/// Read a local, previously paired device without starting an adapter or changing profile settings.
pub(crate) fn locally_linked(parent: &Path, profile: &str, number: &str) -> bool {
    fn inspect(directory: &Path, number: &str) -> Result<bool> {
        use rusqlite::{Connection, OpenFlags, OptionalExtension};
        let dir = open_private_account_directory(directory)?;
        check_state_files(directory, &dir)?;
        private_file(&dir, Path::new("device.sqlite"), OFlags::RDONLY)?;
        let db = Connection::open_with_flags(
            directory.join("device.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_millis(50))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        // The pinned WhatsApp adapter opens device slot 1. The PN persisted at
        // pairing must match this profile's handset; the directory alone proves nothing.
        let pn: Option<String> = db
            .query_row(
                "SELECT pn FROM device WHERE id=1 AND length(noise_key)>0
                   AND length(identity_key)>0 AND length(adv_secret_key)>0",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(pn
            .and_then(|value| value.parse::<Jid>().ok())
            .is_some_and(|id| id.is_pn() && id.user.as_str() == number))
    }

    crate::settings_store::name_valid(profile)
        && valid_account(number)
        && inspect(
            &parent.join(format!(".lauren-whatsapp-{profile}-{number}")),
            number,
        )
        .unwrap_or(false)
}

/// Recover a linked-but-not-configured handset from older and new portal sessions.
/// Never guesses which handset to use when multiple local links exist.
pub(crate) fn local_links(parent: &Path, profile: &str, configured: Option<&str>) -> Vec<String> {
    if let Some(number) = configured {
        return if locally_linked(parent, profile, number) {
            vec![number.to_owned()]
        } else {
            Vec::new()
        };
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let prefix = format!(".lauren-whatsapp-{profile}-");
    entries
        .take(1024)
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|name| name.strip_prefix(&prefix).map(str::to_owned))
        .filter(|number| valid_account(number))
        .take(16)
        .filter(|number| locally_linked(parent, profile, number))
        .take(2)
        .collect()
}

impl Account {
    pub fn open(parent: &Path, profile: &str, cfg: &WhatsApp) -> Result<Self> {
        ensure!(
            crate::settings_store::name_valid(profile) && valid_account(&cfg.account),
            "Invalid WhatsApp profile or account"
        );
        let directory = parent.join(format!(".lauren-whatsapp-{profile}-{}", cfg.account));
        match fs::DirBuilder::new().mode(0o700).create(&directory) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let dir = open_private_account_directory(&directory)?;
        let lock = private_file(
            &dir,
            Path::new("account.lock"),
            OFlags::RDWR | OFlags::CREATE,
        )?;
        lock.try_lock()
            .context("WhatsApp account is already in use")?;
        check_state_files(&directory, &dir)?;
        Ok(Self {
            directory,
            dir,
            _lock: lock,
        })
    }

    fn state_file(&self, name: &str, create: bool) -> Result<PathBuf> {
        let flags = OFlags::RDWR
            | if create {
                OFlags::CREATE
            } else {
                OFlags::empty()
            };
        check_state_files(&self.directory, &self.dir)?;
        private_file(&self.dir, Path::new(name), flags)?;
        Ok(self.directory.join(name))
    }

    pub async fn device_store(&self, cfg: &WhatsApp, must_be_paired: bool) -> Result<SqliteStore> {
        let path = self
            .state_file("device.sqlite", !must_be_paired)
            .context("Check WhatsApp device state or pair the configured handset first")?;
        let db = SqliteStore::open(path.to_str().context("invalid device state path")?)
            .await
            .map_err(|_| anyhow::anyhow!("cannot open WhatsApp device state"))?;
        let device = db
            .load()
            .await
            .map_err(|_| anyhow::anyhow!("cannot read WhatsApp linked device"))?;
        let pn = device.and_then(|d| d.pn);
        if must_be_paired {
            ensure!(
                pn.is_some_and(|id| id.is_pn() && id.user.as_str() == cfg.account),
                "linked WhatsApp account missing or mismatched; check pairing"
            );
        } else {
            ensure!(pn.is_none(), "device is already paired");
        }
        Ok(db)
    }
}

pub async fn pair(parent: &Path, profile: &str, cfg: &WhatsApp) -> Result<()> {
    let tty = OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .context("pairing requires an interactive terminal")?;
    ensure!(
        tty.is_terminal(),
        "pairing requires an interactive terminal"
    );
    let account = Account::open(parent, profile, cfg)?;
    let db = account.device_store(cfg, false).await?;
    let (status, mut result) = watch::channel(None);
    let code_status = status.clone();
    let error_status = status.clone();
    let expected = cfg.account.clone();
    let tty = Arc::new(Mutex::new(tty));
    let bot=Bot::builder().with_backend(db).skip_history_sync()
        .with_pair_code(PairCodeOptions{phone_number:cfg.account.clone(),..Default::default()})
        .on_pair_code(move |code,_| {
            let tty=tty.clone();
            let status=code_status.clone();
            async move {
                let printed=tty.lock().ok().is_some_and(|mut tty| writeln!(tty,"In WhatsApp open Linked devices, select the phone-number option, and enter {code}.").is_ok());
                if !printed {status.send_replace(Some(false));}
            }
        })
        .on_pair_code_error(move |_,_| {error_status.send_replace(Some(false)); async {}})
        .on_event_for(&[EventKind::PairSuccess,EventKind::PairError,EventKind::LoggedOut],move |evt,_| {
            let success=matches!(evt.as_ref(),Event::PairSuccess(e) if e.id.is_pn() && e.id.user.as_str()==expected);
            status.send_replace(Some(success));
            async {}
        })
        .build().await.map_err(|_| anyhow::anyhow!("could not initialize WhatsApp pairing"))?;
    let mut handle = bot.spawn();
    let success = tokio::select! {
        changed=result.changed() => changed.is_ok() && *result.borrow() == Some(true) ,
        _=tokio::signal::ctrl_c()=>false,
        _=tokio::time::sleep(Duration::from_secs(180))=>false,
        _=&mut handle=>bail!("WhatsApp ended pairing before confirmation"),
    };
    let stopped = tokio::time::timeout(Duration::from_secs(10), handle.shutdown()).await;
    ensure!(
        matches!(stopped, Ok(report) if report.is_clean()),
        "WhatsApp device shutdown was unconfirmed"
    );
    ensure!(
        success,
        "WhatsApp pairing was interrupted, expired or rejected"
    );
    account.device_store(cfg, true).await?;
    println!("WhatsApp device paired for {profile}.");
    Ok(())
}

struct PendingAck {
    id: String,
    phone: String,
    signal: oneshot::Sender<bool>,
}

struct Inbox {
    cfg: WhatsApp,
    queue: Queue,
    ready: bool,
    failed: bool,
    status: Option<Reporter>,
    pending_ack: Option<PendingAck>,
}

impl Inbox {
    fn next_turn(&mut self, connected: bool, now: i64) -> Result<Option<Turn>> {
        ensure!(!self.failed, "WhatsApp event processing stopped");
        if self.ready && connected {
            self.queue.claim(now)
        } else {
            Ok(None)
        }
    }

    fn on_messages<'a>(
        &mut self,
        messages: impl IntoIterator<Item = &'a whatsapp_rust::types::events::InboundMessage>,
    ) -> Result<()> {
        self.queue.begin_batch()?;
        let result = self.apply_messages(messages);
        self.queue.finish_batch(result.is_ok())?;
        if result? && let Some(status) = &self.status {
            status.inbound();
        }
        Ok(())
    }

    fn apply_messages<'a>(
        &mut self,
        messages: impl IntoIterator<Item = &'a whatsapp_rust::types::events::InboundMessage>,
    ) -> Result<bool> {
        let observed = now()?;
        let mut accepted = false;
        for msg in messages {
            let info = &msg.info;
            let source = &info.source;
            let chat = &source.chat;
            if info.is_status_stanza
                || info.multicast
                || source.is_group
                || !(chat.is_pn() || chat.is_lid())
            {
                continue;
            }
            if !source.is_from_me && source.sender.to_non_ad() != chat.to_non_ad() {
                continue;
            }
            let alternate = if source.is_from_me {
                source.recipient_alt.as_ref()
            } else {
                source.sender_alt.as_ref()
            };
            let (pn, lid) = if chat.is_pn() {
                (Some(chat), alternate.filter(|v| v.is_lid()))
            } else {
                (alternate.filter(|v| v.is_pn()), Some(chat))
            };
            let phone = if let Some(pn) = pn {
                if !self
                    .cfg
                    .allowed_users
                    .iter()
                    .any(|id| id == pn.user.as_str())
                {
                    continue;
                }
                if let Some(lid) = lid {
                    self.queue.remember_alias(&lid.user, &pn.user)?;
                }
                Some(pn.user.to_string())
            } else {
                self.queue.phone_for(&chat.user)?
            };
            let stamp = info.timestamp.as_secs();
            if let Some(phone) = phone {
                accepted |= self.queue.observe(
                    &phone,
                    &info.id,
                    source.is_from_me,
                    msg.message.text_content(),
                    stamp,
                    observed,
                )?;
            } else if source.is_from_me && (observed - 48 * 3600..=observed + 60).contains(&stamp) {
                self.queue.unknown_owner(&info.id, stamp)?;
            }
        }
        Ok(accepted)
    }

    fn on_event(&mut self, event: &Event) -> Result<()> {
        match event {
            Event::OfflineSyncCompleted(_) => self.ready = true,
            Event::Disconnected(_) | Event::OfflineSyncInterrupted(_) => {
                self.ready = false;
                self.pending_ack.take();
                if let Some(status) = &self.status {
                    status.transport(Transport::Reconnecting);
                }
            }
            Event::LoggedOut(_) | Event::PairingQrCode(_) => {
                self.failed = true;
                self.pending_ack.take();
                if let Some(status) = &self.status {
                    status.transport(Transport::Unavailable);
                }
            }
            Event::ServerAck(ack) => {
                if let Some(pending) = &self.pending_ack
                    && ack.id == pending.id
                    && ack.class.as_deref() == Some("message")
                {
                    let compatible = match &ack.from {
                        // A bare server acknowledgment has no recipient identity, but
                        // the authenticated platform still positively matches our ID.
                        None => true,
                        Some(from) if from.user.is_empty() => true,
                        Some(from) if from.is_pn() => from.user.as_str() == pending.phone,
                        Some(from) if from.is_lid() => self
                            .queue
                            .phone_for(&from.user)?
                            .is_some_and(|phone| phone == pending.phone),
                        Some(_) => false,
                    };
                    if compatible && let Some(pending) = self.pending_ack.take() {
                        let _ = pending.signal.send(ack.error.is_none());
                    }
                }
            }
            Event::Messages(_) => {
                self.on_messages(event.messages())?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Handler(Arc<Mutex<Inbox>>);
impl Handler {
    fn lock(&self) -> Result<MutexGuard<'_, Inbox>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("WhatsApp inbox unavailable"))
    }
}
// Persist owner takeovers before the transport acknowledges encrypted messages.
#[whatsapp_rust::async_trait]
impl whatsapp_rust::InboundDurabilityHook for Handler {
    async fn on_messages(
        &self,
        _client: Arc<Client>,
        messages: &[whatsapp_rust::types::events::InboundMessage],
    ) -> whatsapp_rust::HookResult {
        let mut inbox = self.lock()?;
        if inbox.failed {
            return Err("WhatsApp inbox unavailable".into());
        }
        if let Err(error) = inbox.on_messages(messages) {
            inbox.failed = true;
            return Err(error.into());
        }
        Ok(())
    }
}
impl EventHandler for Handler {
    fn interest(&self) -> EventInterest {
        EventInterest::of(&[
            EventKind::OfflineSyncCompleted,
            EventKind::OfflineSyncInterrupted,
            EventKind::Disconnected,
            EventKind::LoggedOut,
            EventKind::PairingQrCode,
            EventKind::ServerAck,
            EventKind::Messages,
        ])
    }
    fn handle_event(&self, evt: Arc<Event>) {
        if let Ok(mut inbox) = self.lock()
            && !inbox.failed
            && inbox.on_event(&evt).is_err()
        {
            inbox.failed = true;
        }
    }
}

async fn dispatch(rt: &mut Runtime, handler: &Handler, client: &Client, turn: Turn) -> Result<()> {
    let jid = format!("{}@s.whatsapp.net", turn.chat);
    let allowed = || {
        let inbox = handler.lock()?;
        Ok(inbox.ready && !inbox.failed && client.is_logged_in() && inbox.queue.current(&turn)?)
    };
    let route = Route::WhatsApp {
        chat: &jid,
        still_allowed: &allowed,
    };
    let reply = match rt.reply(&turn.text, &route).await {
        Ok(Some(reply)) if !reply.trim().is_empty() => reply,
        Ok(_) => return Ok(()),
        Err(_) => {
            eprintln!("WhatsApp model turn failed");
            return Ok(());
        }
    };
    let id = client.generate_message_id();
    let target = jid.parse()?;
    let (signal, ack) = oneshot::channel();
    {
        let mut inbox = handler.lock()?;
        if !inbox.ready || inbox.failed || !inbox.queue.record_send(&turn, id.as_str(), now()?)? {
            return Ok(());
        }
        // Register before calling send: the authenticated ServerAck event may
        // arrive before the SDK returns from submitting the stanza.
        inbox.pending_ack = Some(PendingAck {
            id: id.as_str().to_owned(),
            phone: turn.chat.clone(),
            signal,
        });
    }
    let request = SendRequest::new(&target, Message::text(reply))
        .with_options(SendOptions::default().with_message_id(id));
    let submitted = matches!(
        tokio::time::timeout(Duration::from_secs(30), client.send(request)).await,
        Ok(Ok(_))
    );
    let accepted = submitted
        && matches!(
            tokio::time::timeout(Duration::from_secs(15), ack).await,
            Ok(Ok(true))
        );
    let mut inbox = handler.lock()?;
    inbox.pending_ack = None;
    if let Some(status) = &inbox.status {
        status.reply(if accepted {
            ReplyState::Accepted
        } else {
            ReplyState::Unconfirmed
        });
    }
    if accepted {
        inbox.queue.confirmed(&turn, now()?)?;
    } else {
        eprintln!(
            "WhatsApp reply has no successful message acknowledgement; turn will not be retried"
        );
    }
    Ok(())
}

pub async fn run(
    mut rt: Runtime,
    cfg: WhatsApp,
    account: Account,
    db: SqliteStore,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let queue = Queue::open_with_policy(
        &account.state_file("turns.sqlite", true)?,
        &cfg.allowed_users,
        cfg.policy,
    )?;
    let handler = Handler(Arc::new(Mutex::new(Inbox {
        cfg,
        queue,
        ready: false,
        failed: false,
        status: Some(rt.channel_status(Channel::Whatsapp)),
        pending_ack: None,
    })));
    let bot = Bot::builder()
        .with_backend(db)
        .skip_history_sync()
        .with_inbound_durability_hook(handler.clone())
        .with_event_handler(handler.clone())
        .build()
        .await
        .map_err(|_| anyhow::anyhow!("could not initialize WhatsApp adapter"))?;
    let client = bot.client();
    let mut handle = bot.spawn();
    let worker = async {
        loop {
            let turn = {
                let mut inbox = handler.lock()?;
                let logged_in = client.is_logged_in();
                let ready = inbox.ready && logged_in;
                if ready && let Some(status) = &inbox.status {
                    status.transport(Transport::Ready);
                }
                let turn = inbox.next_turn(logged_in, now()?)?;
                if turn.is_some()
                    && let Some(status) = &inbox.status
                {
                    status.inbound();
                }
                turn
            };
            if let Some(turn) = turn {
                dispatch(&mut rt, &handler, &client, turn).await?;
            } else {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    };
    let result = tokio::select! {
        result=worker=>result,
        _=stop.changed()=>Ok(()),
        _=&mut handle=>return Err(anyhow::anyhow!("WhatsApp connection stopped")),
    };
    let stopped = tokio::time::timeout(Duration::from_secs(8), handle.shutdown()).await;
    ensure!(
        matches!(stopped, Ok(report) if report.is_clean()),
        "WhatsApp shutdown was incomplete"
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::{
        Timestamp,
        types::{
            events::{BatchOrigin, InboundMessage, MessageBatch, OfflineSyncCompleted},
            message::{MessageInfo, MessageSource},
        },
    };

    const PEER: &str = "15550101111";

    #[test]
    fn account_uses_private_state_files_and_preserves_existing_records() -> Result<()> {
        let home = tempfile::tempdir()?;
        let cfg = WhatsApp {
            account: "15550102222".into(),
            allowed_users: vec![PEER.into()],
            policy: Default::default(),
        };
        let account = Account::open(home.path(), "fixture", &cfg)?;
        let state = account.state_file("turns.sqlite", true)?;
        assert_eq!(state.metadata()?.mode() & 0o777, 0o600);
        fs::write(&state, b"local fixture record")?;
        assert!(account.state_file("device.sqlite", false).is_err());
        drop(account);
        let reopened = Account::open(home.path(), "fixture", &cfg)?;
        assert_eq!(
            fs::read(reopened.state_file("turns.sqlite", false)?)?,
            b"local fixture record"
        );
        Ok(())
    }

    #[test]
    fn local_link_discovery_requires_matching_persisted_handset_for_this_profile() -> Result<()> {
        let home = tempfile::tempdir()?;
        let cfg = WhatsApp {
            account: "15550102222".into(),
            allowed_users: vec![],
            policy: Default::default(),
        };
        let account = Account::open(home.path(), "fixture", &cfg)?;
        let state = account.state_file("device.sqlite", true)?;
        let db = rusqlite::Connection::open(state)?;
        db.execute_batch(
            "CREATE TABLE device (id INTEGER PRIMARY KEY, pn TEXT, noise_key BLOB,
               identity_key BLOB, adv_secret_key BLOB);",
        )?;
        assert!(!locally_linked(home.path(), "fixture", &cfg.account));
        db.execute(
            "INSERT INTO device VALUES(1,'15550101111@s.whatsapp.net',?1,?1,?1)",
            [&b"synthetic state"[..]],
        )?;
        assert!(!locally_linked(home.path(), "fixture", &cfg.account));
        db.execute(
            "UPDATE device SET pn='15550102222:4@s.whatsapp.net' WHERE id=1",
            [],
        )?;
        assert!(locally_linked(home.path(), "fixture", &cfg.account));
        assert!(!locally_linked(home.path(), "another", &cfg.account));
        assert_eq!(local_links(home.path(), "fixture", None), vec![cfg.account]);
        Ok(())
    }

    fn message(id: &str, timestamp: i64, from_me: bool) -> Event {
        let peer: Jid = format!("{PEER}@s.whatsapp.net").parse().unwrap();
        let owner: Jid = "15550102222@s.whatsapp.net".parse().unwrap();
        let info = MessageInfo {
            source: MessageSource {
                chat: peer.clone(),
                sender: if from_me { owner } else { peer },
                is_from_me: from_me,
                ..Default::default()
            },
            id: id.into(),
            timestamp: Timestamp::from_secs(timestamp).unwrap(),
            ..Default::default()
        };
        let inbound = InboundMessage::builder()
            .message(Arc::new(Message::text("fixture")))
            .info(Arc::new(info))
            .build();
        Event::Messages(
            MessageBatch::builder()
                .messages(Arc::from([inbound]))
                .origin(BatchOrigin::OfflineDrain)
                .build(),
        )
    }

    #[test]
    fn only_matching_class_chat_and_successful_server_ack_counts() -> Result<()> {
        use whatsapp_rust::types::events::ServerAck;
        let dir = tempfile::tempdir()?;
        let queue = Queue::open(&dir.path().join("queue"), &[PEER.into()])?;
        let (signal, mut ack) = oneshot::channel();
        let mut inbox = Inbox {
            cfg: WhatsApp {
                account: "15550102222".into(),
                allowed_users: vec![PEER.into()],
                policy: Default::default(),
            },
            queue,
            ready: true,
            failed: false,
            status: None,
            pending_ack: Some(PendingAck {
                id: "current".into(),
                phone: PEER.into(),
                signal,
            }),
        };
        let peer = format!("{PEER}@s.whatsapp.net").parse::<Jid>()?;
        let wrong = "15550102222@s.whatsapp.net".parse::<Jid>()?;
        for rejected in [
            ServerAck::builder()
                .id("old".into())
                .class("message".into())
                .from(peer.clone())
                .build(),
            ServerAck::builder()
                .id("current".into())
                .class("receipt".into())
                .from(peer.clone())
                .build(),
            ServerAck::builder()
                .id("current".into())
                .class("message".into())
                .from(wrong)
                .build(),
        ] {
            inbox.on_event(&Event::ServerAck(rejected))?;
            assert!(matches!(
                ack.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        inbox.on_event(&Event::ServerAck(
            ServerAck::builder()
                .id("current".into())
                .class("message".into())
                .from(peer.clone())
                .build(),
        ))?;
        assert!(ack.try_recv()?);
        let (signal, mut ack) = oneshot::channel();
        inbox.pending_ack = Some(PendingAck {
            id: "new".into(),
            phone: PEER.into(),
            signal,
        });
        inbox.on_event(&Event::ServerAck(
            ServerAck::builder()
                .id("new".into())
                .class("message".into())
                .from(peer)
                .error("479".into())
                .build(),
        ))?;
        assert!(!ack.try_recv()?);
        Ok(())
    }

    #[tokio::test]
    async fn restart_waits_for_manual_outbound_sync_before_releasing_due_turns() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("queue");
        let open = || -> Result<Inbox> {
            let cfg = WhatsApp {
                account: "15550102222".into(),
                allowed_users: vec![PEER.into()],
                policy: Default::default(),
            };
            let queue = Queue::open(&path, &cfg.allowed_users)?;
            Ok(Inbox {
                cfg,
                queue,
                ready: false,
                failed: false,
                status: None,
                pending_ack: None,
            })
        };
        let start = now()?;
        let mut first = open()?;
        first.on_event(&message("incoming", start, false))?;
        drop(first);

        let mut restarted = open()?;
        assert!(restarted.next_turn(true, start + 300)?.is_none());
        restarted.on_event(&message("handset", start + 1, true))?;
        restarted.on_event(&Event::OfflineSyncCompleted(
            OfflineSyncCompleted::builder().count(1).build(),
        ))?;
        assert!(restarted.next_turn(true, start + 301)?.is_none());

        restarted.on_event(&message("new-incoming", start + 2, false))?;
        let turn = restarted
            .next_turn(true, start + 302)?
            .context("new message due")?;
        assert_eq!(turn.text, "fixture");
        assert!(restarted.queue.current(&turn)?);
        assert!(restarted.queue.record_send(&turn, "bot-id", start + 302)?);
        restarted.on_event(&message("bot-id", start + 3, true))?;
        assert!(restarted.queue.current(&turn)?);
        restarted.on_event(&message("new-handset", start + 4, true))?;
        assert!(!restarted.queue.current(&turn)?);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mut config: lauren::config::Config = toml::from_str(crate::EXAMPLE)?;
        let (_, mut profile) = config.profiles.pop_first().unwrap();
        profile.api_key_env = None;
        let mut provider = config.providers.remove(&profile.provider).unwrap();
        provider.base_url = format!("http://{}", listener.local_addr()?);
        let mut runtime = Runtime::for_test(provider, profile);
        let handler = Handler(Arc::new(Mutex::new(restarted)));
        let allowed = || handler.lock()?.queue.current(&turn);
        let route = Route::WhatsApp {
            chat: "15550101111@s.whatsapp.net",
            still_allowed: &allowed,
        };
        assert_eq!(runtime.reply(&turn.text, &route).await?, None);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );
        Ok(())
    }
}
