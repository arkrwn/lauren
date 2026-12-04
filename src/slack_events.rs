//! Verification and receipt recording for a future isolated Slack Events receiver.
//! No HTTP listener, app installation, channel grants, event payload storage, or dispatch.

use crate::slack_oauth::BoundInstall;
use anyhow::{Context, Result, ensure};
use hyper::HeaderMap;
use ring::hmac;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, de::IgnoredAny};
use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// A future adapter must enforce this while reading the HTTP body, with a read timeout.
pub const MAX_BODY_BYTES: usize = 64 * 1024;
const SIGNATURE_WINDOW: u64 = 300;
const RETENTION: u64 = 48 * 60 * 60;
const MAX_RECEIPTS: i64 = 32_768;
const FILE_NAME: &str = "slack-events.sqlite3";

/// A receipt is not authorization to deliver the event to a channel, bot or model.
#[derive(Debug, PartialEq, Eq)]
pub enum Receipt {
    Recorded,
    Duplicate,
}

pub struct Receiver {
    ledger: PathBuf,
    key: hmac::Key,
    app: String,
    team: String,
    bot: String,
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    api_app_id: &'a str,
    team_id: &'a str,
    context_team_id: Option<&'a str>,
    enterprise_id: Option<IgnoredAny>,
    context_enterprise_id: Option<IgnoredAny>,
    is_ext_shared_channel: bool,
    event_id: &'a str,
    event_time: u64,
    #[serde(borrow)]
    authorizations: Vec<Authorization<'a>>,
    #[serde(borrow)]
    event: Event<'a>,
}

#[derive(Deserialize)]
struct Authorization<'a> {
    team_id: &'a str,
    user_id: &'a str,
    is_bot: bool,
    is_enterprise_install: bool,
    enterprise_id: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    channel: &'a str,
    channel_type: Option<&'a str>,
    user: &'a str,
    bot_id: Option<IgnoredAny>,
    subtype: Option<IgnoredAny>,
    team: Option<&'a str>,
    source_team: Option<&'a str>,
    user_team: Option<&'a str>,
    enterprise_id: Option<IgnoredAny>,
    is_ext_shared_channel: Option<bool>,
    is_org_shared: Option<bool>,
}

fn identifier(s: &str, prefix: &str) -> bool {
    s.len() <= 48
        && s.strip_prefix(prefix).is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

fn one_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn signature(value: &str) -> Option<[u8; 32]> {
    let hex = value.strip_prefix("v0=")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut sig = [0; 32];
    for (i, byte) in sig.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(sig)
}

fn trusted_directory(dir: &Path) -> Result<()> {
    let uid = rustix::process::geteuid().as_raw();
    ensure!(
        dir.is_absolute() && dir.canonicalize()? == dir,
        "Use a canonical receipt directory."
    );
    for (i, dir) in dir.ancestors().enumerate() {
        let m = fs::symlink_metadata(dir)?;
        let allowed = if i == 0 {
            m.uid() == uid && m.mode() & 0o077 == 0
        } else {
            (m.uid() == 0 || m.uid() == uid)
                && (m.mode() & 0o022 == 0 || (m.uid() == 0 && m.mode() & 0o1000 != 0))
        };
        ensure!(
            m.is_dir() && allowed,
            "Slack receipt directory must be private."
        );
    }
    Ok(())
}

impl Receiver {
    /// Requires a previously confirmed, exact app/workspace bot install. The
    /// operator supplies its app signing secret and separate mode-0700 local
    /// ledger directory outside any served or exported tree.
    pub fn open(dir: &Path, signing_secret: &[u8], install: &BoundInstall) -> Result<Self> {
        ensure!(
            (16..=128).contains(&signing_secret.len())
                && signing_secret.iter().all(u8::is_ascii_graphic)
                && identifier(&install.app_id, "A")
                && identifier(&install.team_id, "T")
                && identifier(&install.bot_user_id, "U"),
            "Configure the exact signed Slack app and workspace bot."
        );
        trusted_directory(dir)?;
        let receiver = Self {
            ledger: dir.join(FILE_NAME),
            key: hmac::Key::new(hmac::HMAC_SHA256, signing_secret),
            app: install.app_id.clone(),
            team: install.team_id.clone(),
            bot: install.bot_user_id.clone(),
        };
        if let Err(error) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&receiver.ledger)
            && error.kind() != ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        receiver.connect()?.execute_batch(
            "CREATE TABLE IF NOT EXISTS slack_events (
                app TEXT NOT NULL, team TEXT NOT NULL, id TEXT NOT NULL, received INTEGER NOT NULL,
                PRIMARY KEY(app,team,id)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS slack_events_received ON slack_events(received);",
        )?;
        Ok(receiver)
    }

    fn connect(&self) -> Result<Connection> {
        trusted_directory(self.ledger.parent().context("Invalid receipt path.")?)?;
        let m = fs::symlink_metadata(&self.ledger)?;
        ensure!(
            m.is_file()
                && m.nlink() == 1
                && m.uid() == rustix::process::geteuid().as_raw()
                && m.mode() & 0o077 == 0,
            "Slack receipt database must be a private regular file."
        );
        let connection = Connection::open_with_flags(
            &self.ledger,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(Duration::from_millis(200))?;
        connection.execute_batch("PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;")?;
        Ok(connection)
    }

    /// Call after collecting a single, bounded body without reserializing it.
    /// Synchronous disk I/O; a future async HTTP adapter should use a bounded blocking lane.
    pub fn receive(&self, headers: &HeaderMap, raw: &[u8]) -> Result<Receipt> {
        self.receive_at(
            headers,
            raw,
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        )
    }

    fn receive_at(&self, headers: &HeaderMap, raw: &[u8], now: u64) -> Result<Receipt> {
        ensure!(
            !raw.is_empty() && raw.len() <= MAX_BODY_BYTES,
            "Invalid Slack event size."
        );
        let signed_at = one_header(headers, "x-slack-request-timestamp")
            .filter(|v| v.len() <= 20 && v.bytes().all(|b| b.is_ascii_digit()))
            .filter(|v| {
                v.parse::<u64>()
                    .is_ok_and(|time| now.abs_diff(time) <= SIGNATURE_WINDOW)
            })
            .context("Invalid Slack signature timestamp.")?;
        let expected = one_header(headers, "x-slack-signature")
            .and_then(signature)
            .context("Invalid Slack signature.")?;
        let mut canonical = Vec::with_capacity(4 + signed_at.len() + raw.len());
        canonical.extend_from_slice(b"v0:");
        canonical.extend_from_slice(signed_at.as_bytes());
        canonical.push(b':');
        canonical.extend_from_slice(raw);
        ensure!(
            hmac::verify(&self.key, &canonical, &expected).is_ok(),
            "Invalid Slack signature."
        );
        let event: Envelope<'_> = serde_json::from_slice(raw)
            .map_err(|_| anyhow::anyhow!("Unsupported Slack event envelope."))?;
        ensure!(
            self.in_scope(&event, now),
            "Slack event is outside the approved installation."
        );
        self.claim(event.event_id, now)
    }

    fn in_scope(&self, envelope: &Envelope<'_>, now: u64) -> bool {
        let [grant] = envelope.authorizations.as_slice() else {
            return false;
        };
        let event = &envelope.event;
        let supported = match event.kind {
            "app_mention" => {
                (identifier(event.channel, "C") || identifier(event.channel, "G"))
                    && matches!(event.channel_type, None | Some("channel" | "group"))
            }
            "message" => event.channel_type == Some("im") && identifier(event.channel, "D"),
            _ => false,
        };
        envelope.kind == "event_callback"
            && envelope.api_app_id == self.app
            && envelope.team_id == self.team
            && [
                envelope.context_team_id,
                event.team,
                event.source_team,
                event.user_team,
            ]
            .into_iter()
            .flatten()
            .all(|team| team == self.team)
            && envelope.enterprise_id.is_none()
            && envelope.context_enterprise_id.is_none()
            && event.enterprise_id.is_none()
            && !envelope.is_ext_shared_channel
            && event.is_ext_shared_channel != Some(true)
            && event.is_org_shared != Some(true)
            && grant.team_id == self.team
            && grant.user_id == self.bot
            && grant.is_bot
            && !grant.is_enterprise_install
            && grant.enterprise_id.is_none()
            && supported
            && identifier(event.user, "U")
            && event.user != self.bot
            && event.subtype.is_none()
            && event.bot_id.is_none()
            && identifier(envelope.event_id, "Ev")
            && (now.saturating_sub(RETENTION)..=now.saturating_add(SIGNATURE_WINDOW))
                .contains(&envelope.event_time)
    }

    fn claim(&self, id: &str, now: u64) -> Result<Receipt> {
        let mut connection = self.connect()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM slack_events WHERE received < ?1",
            [i64::try_from(now.saturating_sub(RETENTION))?],
        )?;
        let seen: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM slack_events WHERE app=?1 AND team=?2 AND id=?3)",
            params![self.app, self.team, id],
            |r| r.get(0),
        )?;
        if seen {
            tx.commit()?;
            return Ok(Receipt::Duplicate);
        }
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM slack_events", [], |r| r.get(0))?;
        ensure!(count < MAX_RECEIPTS, "Slack receipt ledger is full.");
        tx.execute(
            "INSERT INTO slack_events VALUES (?1,?2,?3,?4)",
            params![self.app, self.team, id, i64::try_from(now)?],
        )?;
        tx.commit()?;
        Ok(Receipt::Recorded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        sync::{Arc, Barrier},
    };
    use zeroize::Zeroizing;

    fn private_temp() -> std::io::Result<tempfile::TempDir> {
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
    }

    const NOW: u64 = 1_800_000_000;
    const KEY: &[u8] = b"fixture-only-slack-signing-key";
    fn install() -> BoundInstall {
        BoundInstall {
            profile: "fixture".into(),
            app_id: "A123".into(),
            team_id: "T123".into(),
            bot_user_id: "U123".into(),
            bot_token: Zeroizing::new(String::new()),
        }
    }
    fn event() -> Value {
        json!({
            "type":"event_callback","api_app_id":"A123","team_id":"T123","context_team_id":"T123",
            "context_enterprise_id":null,"is_ext_shared_channel":false,"event_time":NOW,"event_id":"Ev123ABC",
            "authorizations":[{"team_id":"T123","user_id":"U123","enterprise_id":null,"is_bot":true,
                "is_enterprise_install":false}],
            "event":{"type":"app_mention","channel":"C456","user":"U456","text":"private fixture message"}
        })
    }
    fn headers(signed_at: u64, raw: &[u8]) -> HeaderMap {
        let mut data = format!("v0:{signed_at}:").into_bytes();
        data.extend_from_slice(raw);
        let key = hmac::Key::new(hmac::HMAC_SHA256, KEY);
        let mut sig = String::from("v0=");
        for byte in hmac::sign(&key, &data).as_ref() {
            use std::fmt::Write;
            write!(sig, "{byte:02x}").unwrap();
        }
        let mut h = HeaderMap::new();
        h.insert(
            "x-slack-request-timestamp",
            signed_at.to_string().parse().unwrap(),
        );
        h.insert("x-slack-signature", sig.parse().unwrap());
        h
    }
    fn receipt(receiver: &Receiver, event: &Value) -> Result<Receipt> {
        let raw = serde_json::to_vec(event)?;
        receiver.receive_at(&headers(NOW, &raw), &raw, NOW)
    }

    #[test]
    fn raw_bytes_freshness_size_and_unique_headers_are_required() -> Result<()> {
        let temp = private_temp()?;
        let r = Receiver::open(&temp.path().canonicalize()?, KEY, &install())?;
        let raw = serde_json::to_vec_pretty(&event())?;
        let h = headers(NOW, &raw);
        assert!(
            r.receive_at(&h, &serde_json::to_vec(&event())?, NOW)
                .is_err()
        );
        assert!(r.receive_at(&headers(NOW - 301, &raw), &raw, NOW).is_err());
        assert!(r.receive_at(&headers(NOW + 301, &raw), &raw, NOW).is_err());
        assert!(r.receive_at(&h, &vec![0; MAX_BODY_BYTES + 1], NOW).is_err());
        let mut duplicate = h.clone();
        duplicate.append("x-slack-signature", h["x-slack-signature"].clone());
        assert!(r.receive_at(&duplicate, &raw, NOW).is_err());
        assert_eq!(r.receive_at(&h, &raw, NOW)?, Receipt::Recorded);
        Ok(())
    }

    #[test]
    fn exact_bot_workspace_and_app_no_external_or_enterprise_events() -> Result<()> {
        let temp = private_temp()?;
        let r = Receiver::open(&temp.path().canonicalize()?, KEY, &install())?;
        for (key, value) in [
            ("/api_app_id", json!("A999")),
            ("/team_id", json!("T999")),
            ("/context_team_id", json!("T999")),
            ("/is_ext_shared_channel", json!(true)),
            ("/context_enterprise_id", json!("E999")),
            ("/event_time", json!(NOW - RETENTION - 1)),
            ("/authorizations/0/is_bot", json!(false)),
            ("/authorizations/0/is_enterprise_install", json!(true)),
            ("/authorizations/0/enterprise_id", json!("E999")),
            ("/authorizations/0/team_id", json!("T999")),
            ("/authorizations/0/user_id", json!("U999")),
            ("/authorizations", json!([])),
            ("/event/user", json!("U123")),
            ("/event/type", json!("reaction_added")),
        ] {
            let mut e = event();
            *e.pointer_mut(key).unwrap() = value;
            assert!(receipt(&r, &e).is_err(), "{key}");
        }
        let mut e = event();
        e.as_object_mut().unwrap().remove("is_ext_shared_channel");
        assert!(receipt(&r, &e).is_err());
        let mut e = event();
        e["event"]["user_team"] = json!("T999");
        assert!(receipt(&r, &e).is_err());
        let mut e = event();
        e["event"] = json!({"type":"message","channel":"D456","channel_type":"im","user":"U456"});
        assert_eq!(receipt(&r, &e)?, Receipt::Recorded);
        Ok(())
    }

    #[test]
    fn receipts_survive_reopen_and_never_store_message_bodies() -> Result<()> {
        let temp = private_temp()?;
        let directory = temp.path().canonicalize()?;
        {
            let r = Receiver::open(&directory, KEY, &install())?;
            assert_eq!(receipt(&r, &event())?, Receipt::Recorded);
        }
        let r = Receiver::open(&directory, KEY, &install())?;
        assert_eq!(receipt(&r, &event())?, Receipt::Duplicate);
        let m = fs::metadata(directory.join(FILE_NAME))?;
        assert_eq!(m.mode() & 0o777, 0o600);
        let data = fs::read(directory.join(FILE_NAME))?;
        assert!(
            !data
                .windows(b"private fixture message".len())
                .any(|x| x == b"private fixture message")
        );
        let mut newer = event();
        newer["event_id"] = json!("Ev456XYZ");
        assert_eq!(receipt(&r, &newer)?, Receipt::Recorded);
        Ok(())
    }

    #[test]
    fn competing_receivers_claim_once() -> Result<()> {
        let temp = private_temp()?;
        let dir = temp.path().canonicalize()?;
        let a = Receiver::open(&dir, KEY, &install())?;
        let b = Receiver::open(&dir, KEY, &install())?;
        let barrier = Arc::new(Barrier::new(2));
        let results: Vec<_> = [a, b]
            .into_iter()
            .map(|r| {
                let wait = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    wait.wait();
                    receipt(&r, &event()).unwrap()
                })
            })
            .collect();
        let results: Vec<_> = results.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|x| **x == Receipt::Recorded).count(),
            1
        );
        Ok(())
    }

    #[test]
    fn refuses_a_symlink_or_nonprivate_ledger() -> Result<()> {
        let temp = private_temp()?;
        let dir = temp.path().canonicalize()?;
        let unrelated = dir.join("unrelated");
        fs::write(&unrelated, b"untouched")?;
        symlink(&unrelated, dir.join(FILE_NAME))?;
        assert!(Receiver::open(&dir, KEY, &install()).is_err());
        assert_eq!(fs::read(&unrelated)?, b"untouched");
        Ok(())
    }
}
