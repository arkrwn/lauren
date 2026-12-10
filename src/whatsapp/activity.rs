//! A read-only, redacted view of the current WhatsApp allowlist's queue.
//! Never opens the device database or returns prompts or raw contact IDs.
use super::{now, open_private_account_directory, private_file, valid_account};
use anyhow::{Context, Result, ensure};
use lauren::config::{Config, MAX_WHATSAPP_OWNER_DELAY_SECONDS, WhatsApp};
use rusqlite::{Connection, OpenFlags, params};
use rustix::{fs::OFlags, io::Errno};
use serde::Serialize;
use std::{path::Path, time::Duration};

const RECENT: i64 = 48 * 3600;
const LIMIT: usize = 5;
const RECENT_FOLLOW_UP: i64 = 300;

#[derive(Serialize)]
pub(crate) struct Activity {
    enabled: bool,
    sessions: Vec<Session>,
}

#[derive(Serialize)]
struct Session {
    contact_suffix: String,
    state: &'static str,
    at: i64,
}

pub(crate) fn recent_activity(settings: &Path, name: &str) -> Result<Activity> {
    let cfg = Config::load(settings)?;
    let profile = cfg.profiles.get(name).context("Choose a profile.")?;
    let Some(whatsapp) = &profile.whatsapp else {
        return Ok(Activity {
            enabled: false,
            sessions: vec![],
        });
    };
    let parent = settings
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(Activity {
        enabled: true,
        sessions: sessions(parent, name, whatsapp, now()?)?,
    })
}

fn sessions(parent: &Path, name: &str, whatsapp: &WhatsApp, current: i64) -> Result<Vec<Session>> {
    ensure!(
        crate::settings_store::name_valid(name) && valid_account(&whatsapp.account),
        "Invalid WhatsApp profile."
    );
    let account = parent.join(format!(".lauren-whatsapp-{name}-{}", whatsapp.account));
    let dir = match open_private_account_directory(&account) {
        Ok(dir) => dir,
        Err(err) if err.downcast_ref::<Errno>() == Some(&Errno::NOENT) => return Ok(vec![]),
        Err(err) => return Err(err),
    };
    for file in [
        "turns.sqlite",
        "turns.sqlite-journal",
        "turns.sqlite-wal",
        "turns.sqlite-shm",
    ] {
        match private_file(&dir, Path::new(file), OFlags::RDONLY) {
            Ok(_) => (),
            Err(err) if err.downcast_ref::<Errno>() == Some(&Errno::NOENT) => {
                if file == "turns.sqlite" {
                    return Ok(vec![]);
                }
            }
            Err(err) => return Err(err),
        }
    }
    let db = Connection::open_with_flags(
        account.join("turns.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_millis(60))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    // The daemon's temporary SQL allowlist may predate the operator's settings.
    // Use the fresh saved allowlist to filter both queue state and receipts.
    let approved = serde_json::to_string(&whatsapp.allowed_users)?;
    let mut query = db.prepare(
        "WITH approved AS (SELECT value AS phone FROM json_each(?1)),
          receipts AS (
              SELECT r.phone, max(CASE WHEN r.direction=0 THEN r.at ELSE 0 END) AS inbound,
                     max(CASE WHEN r.direction=1 THEN r.at ELSE 0 END) AS owner,
                     max(CASE WHEN r.direction=2 THEN r.at ELSE 0 END) AS attempt
              FROM receipt r JOIN approved a ON a.phone=r.phone
              WHERE r.at BETWEEN ?2 AND ?3 GROUP BY r.phone
          )
          SELECT substr(a.phone,-4), c.due, coalesce(c.active,0),
                 coalesce(r.inbound,0), coalesce(r.owner,0), coalesce(r.attempt,0)
          FROM approved a JOIN chat c ON c.phone=a.phone
          LEFT JOIN receipts r ON r.phone=a.phone
          WHERE c.due BETWEEN ?2 AND ?4 OR c.active BETWEEN ?3 AND ?5 OR r.phone IS NOT NULL",
    )?;
    let cutoff = current.saturating_sub(RECENT);
    // A queued turn may still reflect the previous policy after a settings change.
    let latest_due = current.saturating_add(i64::from(MAX_WHATSAPP_OWNER_DELAY_SECONDS));
    let latest_follow_up = current.saturating_add(RECENT_FOLLOW_UP);
    let entries = query.query_map(
        params![approved, cutoff, current, latest_due, latest_follow_up],
        |r| {
            let suffix: String = r.get(0)?;
            let due: Option<i64> = r.get(1)?;
            let active: i64 = r.get(2)?;
            let inbound: i64 = r.get(3)?;
            let owner: i64 = r.get(4)?;
            let attempt: i64 = r.get(5)?;
            let (state, at) = if let Some(due) = due.filter(|t| *t >= cutoff && *t <= latest_due) {
                (if due > current { "waiting" } else { "queued" }, due)
            } else if active > current && active <= latest_follow_up {
                ("follow_up", active)
            } else if owner > 0 && owner >= attempt.max(inbound) {
                ("owner_replied", owner)
            } else if attempt > 0 && attempt >= inbound {
                ("reply_attempted", attempt)
            } else {
                ("observed", inbound)
            };
            Ok(Session {
                contact_suffix: suffix,
                state,
                at,
            })
        },
    )?;
    let mut entries = entries.collect::<rusqlite::Result<Vec<_>>>()?;
    entries.retain(|session| session.at > 0);
    entries.sort_by(|a, b| {
        let live = |row: &Session| matches!(row.state, "waiting" | "queued" | "follow_up");
        live(b).cmp(&live(a)).then_with(|| b.at.cmp(&a.at))
    });
    entries.truncate(LIMIT);
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::whatsapp::queue::Queue;
    use lauren::config::{WhatsAppPolicy, WhatsAppReplyMode};
    use std::{
        fs::{DirBuilder, OpenOptions},
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };

    fn create_turn_db(parent: &Path) -> Result<std::path::PathBuf> {
        let path = parent.join(".lauren-whatsapp-personal-628000000000");
        DirBuilder::new().mode(0o700).create(&path)?;
        let turns = path.join("turns.sqlite");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&turns)?;
        Ok(turns)
    }

    #[test]
    fn whatsapp_activity_only_displays_redacted_freshly_approved_metadata() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let turns = create_turn_db(dir.path())?;
        let alice = "628000001111".to_owned();
        let bob = "628000002222".to_owned();
        let mut q = Queue::open(&turns, &[alice.clone(), bob.clone()])?;
        let now = 500_000;
        q.observe(&alice, "secret-id", false, Some("private text"), now, now)?;
        q.observe(&bob, "denied-id", false, Some("never display"), now, now)?;
        let cfg = WhatsApp {
            account: "628000000000".to_owned(),
            allowed_users: vec![alice.clone()],
            policy: Default::default(),
        };

        let list = || sessions(dir.path(), "personal", &cfg, now);
        let rows = list()?;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (&*rows[0].contact_suffix, rows[0].state, rows[0].at),
            ("1111", "queued", now)
        );
        let json = serde_json::to_string(&rows)?;
        for forbidden in [
            alice.as_str(),
            bob.as_str(),
            "private text",
            "secret-id",
            "2222",
        ] {
            assert!(!json.contains(forbidden));
        }
        let turn = q.claim(now)?.unwrap();
        assert_eq!(turn.chat, alice);
        assert!(q.record_send(&turn, "send-id", now + 301)?);
        let later = |t| sessions(dir.path(), "personal", &cfg, t);
        assert_eq!(later(now + 301)?[0].state, "reply_attempted");
        q.confirmed(&turn, now + 302)?;
        assert_eq!(later(now + 302)?[0].state, "follow_up");
        q.observe(&alice, "owner-id", true, None, now + 303, now + 303)?;
        assert_eq!(later(now + 303)?[0].state, "owner_replied");
        assert!(later(now + 303 + RECENT + 1)?.is_empty());
        assert!(sessions(dir.path(), "other", &cfg, now)?.is_empty());
        Ok(())
    }

    #[test]
    fn whatsapp_activity_shows_owner_first_delay_until_the_turn_is_due() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let turns = create_turn_db(dir.path())?;
        let contact = "628000001111".to_owned();
        let policy = WhatsAppPolicy {
            mode: WhatsAppReplyMode::OwnerFirst,
            owner_delay_seconds: MAX_WHATSAPP_OWNER_DELAY_SECONDS,
            ..Default::default()
        };
        let cfg = WhatsApp {
            account: "628000000000".to_owned(),
            allowed_users: vec![contact.clone()],
            policy,
        };
        let mut queue = Queue::open_with_policy(&turns, &cfg.allowed_users, policy)?;
        let now = 500_000;
        let due = now + i64::from(MAX_WHATSAPP_OWNER_DELAY_SECONDS);
        assert!(queue.observe(&contact, "inbound", false, Some("hi"), now, now)?);
        let rows = sessions(dir.path(), "personal", &cfg, now)?;
        assert_eq!((rows[0].state, rows[0].at), ("waiting", due));
        assert!(queue.claim(due - 1)?.is_none());
        let rows = sessions(dir.path(), "personal", &cfg, due)?;
        assert_eq!((rows[0].state, rows[0].at), ("queued", due));
        assert!(queue.claim(due)?.is_some());
        Ok(())
    }
}
