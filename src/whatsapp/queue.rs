use anyhow::{Result, ensure};
use lauren::config::WhatsAppPolicy;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

const WINDOW: i64 = 300;
const RETENTION: i64 = 48 * 3600;

pub(super) struct Turn {
    pub chat: String,
    pub text: String,
    epoch: i64,
}

pub(super) struct Queue(Connection, WhatsAppPolicy);

impl Queue {
    #[cfg(test)]
    pub fn open(path: &Path, allowed: &[String]) -> Result<Self> {
        Self::open_with_policy(path, allowed, WhatsAppPolicy::default())
    }

    pub fn open_with_policy(
        path: &Path,
        allowed: &[String],
        policy: WhatsAppPolicy,
    ) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA synchronous=FULL;
             PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS chat (
                 phone TEXT PRIMARY KEY, prompt TEXT, due INTEGER, active INTEGER DEFAULT 0,
                 last_owner INTEGER DEFAULT 0, epoch INTEGER DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS receipt (
                 phone TEXT, id TEXT, direction INTEGER, at INTEGER, PRIMARY KEY(phone,id,direction)
             );
             CREATE INDEX IF NOT EXISTS receipt_at ON receipt(at);
             CREATE TABLE IF NOT EXISTS alias (lid TEXT PRIMARY KEY, phone TEXT UNIQUE);",
        )?;
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TEMP TABLE allowed (phone TEXT PRIMARY KEY);")?;
        for id in allowed {
            tx.execute("INSERT OR IGNORE INTO allowed VALUES (?)", [id])?;
            tx.execute("INSERT OR IGNORE INTO chat(phone) VALUES (?)", [id])?;
        }
        for table in ["chat", "receipt", "alias"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE phone NOT IN (SELECT phone FROM allowed)"),
                [],
            )?;
        }
        tx.commit()?;
        Ok(Self(db, policy))
    }

    pub fn remember_alias(&self, lid: &str, phone: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO alias SELECT ?,phone FROM allowed WHERE phone=?",
            [lid, phone],
        )?;
        Ok(())
    }

    pub fn phone_for(&self, lid: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT phone FROM alias WHERE lid=?", [lid], |row| {
                row.get(0)
            })
            .optional()?)
    }

    // An unidentified outbound LID could belong to any pending PN. Owner control wins.
    pub fn unknown_owner(&self, id: &str, stamp: i64) -> Result<()> {
        let echoed: bool = self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM receipt WHERE id=? AND direction=2)",
            [id],
            |row| row.get(0),
        )?;
        if echoed {
            return Ok(());
        }
        self.0.execute("UPDATE chat SET prompt=NULL,due=NULL,active=0,last_owner=max(last_owner,?),epoch=epoch+1 WHERE last_owner<?", [stamp,stamp])?;
        Ok(())
    }

    pub fn begin_batch(&self) -> Result<()> {
        self.0.execute_batch("BEGIN IMMEDIATE")?;
        Ok(())
    }

    pub fn finish_batch(&self, commit: bool) -> Result<()> {
        self.0
            .execute_batch(if commit { "COMMIT" } else { "ROLLBACK" })?;
        Ok(())
    }

    pub fn observe(
        &mut self,
        phone: &str,
        id: &str,
        owner: bool,
        text: Option<&str>,
        stamp: i64,
        now: i64,
    ) -> Result<bool> {
        if stamp < now - RETENTION || stamp > now + 60 || id.is_empty() || id.len() > 256 {
            return Ok(false);
        }
        let tx = self.0.savepoint()?;
        tx.execute("DELETE FROM receipt WHERE at < ?", [now - RETENTION])?;
        let seen: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM receipt WHERE phone=? AND id=? AND (direction=? OR (direction=2 AND ?)))",
            params![phone, id, owner, owner],
            |r| r.get(0),
        )?;
        if seen {
            return Ok(false);
        }
        let count: i64 = tx.query_row("SELECT count(*) FROM receipt", [], |r| r.get(0))?;
        ensure!(count < 65536, "WhatsApp receipt store full");
        let added = tx.execute(
            "INSERT INTO receipt SELECT phone,?,?,? FROM allowed WHERE phone=?",
            params![id, owner, now, phone],
        )?;
        if added == 0 {
            return Ok(false);
        }
        let accepted = if owner {
            tx.execute("UPDATE chat SET prompt=NULL,due=NULL,active=0,last_owner=max(last_owner,?),epoch=epoch+1 WHERE phone=? AND last_owner<=?",
                       params![stamp,phone,stamp])?;
            false
        } else if let Some(text) = text.filter(|v| !v.trim().is_empty() && v.len() <= 16384) {
            tx.execute(
                "UPDATE chat SET
                    due=min(coalesce(due,?),?),
                    prompt=CASE WHEN prompt IS NULL OR length(cast(prompt AS blob))+length(cast(? AS blob))+1>16384 THEN ? ELSE prompt||char(10)||? END
                 WHERE phone=? AND last_owner<? AND (last_owner=0 OR last_owner<=?)",
                params![
                    now + self.1.delay(),
                    now + self.1.delay(),
                    text,
                    text,
                    text,
                    phone,
                    stamp,
                    stamp.saturating_sub(i64::from(self.1.handoff_seconds)),
                ],
            )? == 1
        } else {
            false
        };
        tx.commit()?;
        Ok(accepted)
    }

    // Claim before invoking any external service. A process loss can drop the claimed turn.
    pub fn claim(&mut self, now: i64) -> Result<Option<Turn>> {
        let tx = self.0.transaction()?;
        tx.execute(
            "UPDATE chat SET prompt=NULL,due=NULL WHERE due<?",
            [now - RETENTION],
        )?;
        let turn = tx
            .query_row(
                "SELECT phone,prompt,epoch FROM chat WHERE due<=? ORDER BY due,phone LIMIT 1",
                [now],
                |r| {
                    Ok(Turn {
                        chat: r.get(0)?,
                        text: r.get(1)?,
                        epoch: r.get(2)?,
                    })
                },
            )
            .optional()?;
        if let Some(turn) = &turn {
            tx.execute(
                "UPDATE chat SET prompt=NULL,due=NULL WHERE phone=?",
                [&turn.chat],
            )?;
        }
        tx.commit()?;
        Ok(turn)
    }

    pub fn current(&self, turn: &Turn) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat WHERE phone=? AND epoch=?)",
            params![turn.chat, turn.epoch],
            |row| row.get(0),
        )?)
    }

    pub fn record_send(&self, turn: &Turn, id: &str, now: i64) -> Result<bool> {
        Ok(self.0.execute(
            "INSERT INTO receipt SELECT phone,?,2,? FROM chat WHERE phone=? AND epoch=?",
            params![id, now, turn.chat, turn.epoch],
        )? == 1)
    }

    pub fn confirmed(&self, turn: &Turn, now: i64) -> Result<()> {
        self.0.execute(
            "UPDATE chat SET active=? WHERE phone=? AND epoch=?",
            params![now + WINDOW, turn.chat, turn.epoch],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PHONE: &str = "15550101111";
    #[test]
    fn restart_owner_cancellation_and_duplicates_precede_any_dispatch() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("turns");
        let open = || Queue::open(&path, &[PHONE.to_owned()]);
        let mut q = open()?;
        assert!(q.observe(PHONE, "a", false, Some("hello"), 1000, 1000)?);
        assert!(!q.observe("15550102222", "x", false, Some("denied"), 1000, 1000)?);
        assert!(q.claim(999)?.is_none());
        drop(q);
        let mut q = open()?;
        assert!(!q.observe(PHONE, "manual", true, None, 1299, 1300)?);
        assert!(!q.observe(PHONE, "a", false, Some("hello"), 1000, 1300)?);
        assert!(q.claim(1301)?.is_none());
        q.observe(PHONE, "b", false, Some("next"), 1302, 1302)?;
        assert!(q.claim(1301)?.is_none());
        drop(q);
        let turn = open()?.claim(1302)?.unwrap();
        assert_eq!(turn.text, "next");
        assert!(open()?.claim(1302)?.is_none());
        Ok(())
    }
    #[test]
    fn owner_first_and_temporary_handoff_persist_across_reconnect() -> Result<()> {
        use lauren::config::WhatsAppReplyMode;
        let d = tempfile::tempdir()?;
        let path = d.path().join("turns");
        let policy = WhatsAppPolicy {
            mode: WhatsAppReplyMode::OwnerFirst,
            owner_delay_seconds: 30,
            handoff_seconds: 120,
            ..Default::default()
        };
        let open = || Queue::open_with_policy(&path, &[PHONE.to_owned()], policy);
        let mut q = open()?;
        assert!(q.observe(PHONE, "a", false, Some("hello"), 1000, 1000)?);
        assert!(q.claim(1029)?.is_none());
        assert!(!q.observe(PHONE, "manual", true, None, 1030, 1030)?);
        assert!(q.claim(1030)?.is_none());
        drop(q);
        let mut q = open()?;
        assert!(!q.observe(PHONE, "muted", false, Some("during handoff"), 1149, 1149)?);
        assert!(!q.observe(PHONE, "muted", false, Some("replay"), 1149, 1151)?);
        assert!(q.observe(PHONE, "resumed", false, Some("after handoff"), 1150, 1150)?);
        assert!(q.claim(1179)?.is_none());
        let turn = q.claim(1180)?.unwrap();
        assert_eq!(turn.text, "after handoff");
        Ok(())
    }

    #[test]
    fn echo_followups_expiry_and_manual_takeover_survive_restart() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("turns");
        let open = || Queue::open(&path, &[PHONE.to_owned()]);
        let mut q = open()?;
        q.observe(PHONE, "a", false, Some("question"), 1000, 1000)?;
        let turn = q.claim(1000)?.unwrap();
        assert!(q.record_send(&turn, "bot-id", 1301)?);
        q.confirmed(&turn, 1301)?;
        drop(q);
        let mut q = open()?;
        q.observe(PHONE, "b", false, Some("follow up"), 1302, 1302)?;
        q.observe(PHONE, "bot-id", true, None, 1301, 1303)?;
        q.unknown_owner("bot-id", 1301)?;
        assert_eq!(q.claim(1303)?.unwrap().text, "follow up");
        q.observe(PHONE, "c", false, Some("outside"), 1601, 1601)?;
        let turn = q.claim(1601)?.unwrap();
        q.observe(PHONE, "manual", true, None, 1602, 1602)?;
        assert!(!q.current(&turn)?);
        assert!(!q.record_send(&turn, "never-send", 1603)?);
        Ok(())
    }
}
