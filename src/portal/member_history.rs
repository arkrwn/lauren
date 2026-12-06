//! Member-only transcripts; no owner UI/owner API or untrusted supplied identity.
use super::private_sql;
use anyhow::{Result, ensure};
use lauren::provider::History;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const CHAT_LIMIT: i64 = 12;
const TURN_LIMIT: usize = 30;
const DATA_LIMIT: usize = 128 * 1024;
const REPLY_LIMIT: usize = 16 * 1024;
const MAX_REVISION: i64 = (1_i64 << 53) - 1;

#[derive(Debug)]
pub(super) enum Rejected {
    Missing,
    Conflict,
    Full,
    Invalid,
}
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "This conversation is not available.",
            Self::Conflict => "This conversation changed. Reopen it before sending again.",
            Self::Full => "12 conversations are already saved for this profile. Delete one first.",
            Self::Invalid => "Check the conversation title and try again.",
        })
    }
}
impl std::error::Error for Rejected {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reference {
    pub id: String,
    pub revision: i64,
}
pub(super) enum Command {
    List,
    Create { title: String },
    Read { id: String },
    Rename { reference: Reference, title: String },
    Delete { reference: Reference },
}
pub(super) struct Store<'a> {
    pub config: &'a Path,
    pub profile: &'a str,
    pub username: &'a str,
    pub installation: [u8; 16],
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Transcript {
    turns: History,
    omitted: bool,
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
        })
}

fn new_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("System randomness unavailable."))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    for (i, byte) in bytes.iter().enumerate() {
        if [4, 6, 8, 10].contains(&i) {
            id.push('-');
        }
        use std::fmt::Write as _;
        write!(id, "{byte:02x}")?;
    }
    Ok(id)
}

fn title(raw: &str) -> Result<&str> {
    let text = raw.trim();
    ensure!(
        (1..=256).contains(&text.len())
            && text.chars().count() <= 96
            && !text.chars().any(char::is_control),
        Rejected::Invalid
    );
    Ok(text)
}

impl Reference {
    fn validate(&self) -> Result<()> {
        ensure!(
            valid_id(&self.id) && (1..MAX_REVISION).contains(&self.revision),
            Rejected::Invalid
        );
        Ok(())
    }
}

impl Store<'_> {
    fn open(&self, create: bool) -> Result<Option<Connection>> {
        // Include the installation identity in the storage namespace so a fresh
        // accounts DB on the same settings path cannot inherit members' rows.
        let tag: String = self
            .installation
            .iter()
            .map(|n| format!("{n:02x}"))
            .collect();
        let db = private_sql::open(
            self.config,
            self.profile,
            &format!("member-chat-v1-{tag}"),
            create,
        )?;
        if create && let Some(db) = db.as_ref() {
            db.execute_batch("CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY NOT NULL,
                username TEXT NOT NULL,
                title TEXT NOT NULL,
                revision INTEGER NOT NULL,
                transcript TEXT NOT NULL,
                updated INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS conversations_by_member ON conversations(username,updated DESC,id);")?;
        }
        Ok(db)
    }

    fn transcript(&self, db: &Connection, id: &str) -> Result<(String, i64, Transcript)> {
        ensure!(valid_id(id), Rejected::Missing);
        let (title, revision, transcript): (String, i64, String) = db
            .query_row(
                "SELECT title,revision,transcript FROM conversations WHERE username=?1 AND id=?2",
                params![self.username, id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(Rejected::Missing)?;
        ensure!(
            transcript.len() <= DATA_LIMIT,
            "Stored history exceeds limit."
        );
        Ok((title, revision, serde_json::from_str(&transcript)?))
    }

    fn expected(revision: i64, reference: &Reference) -> Result<()> {
        ensure!(revision == reference.revision, Rejected::Conflict);
        Ok(())
    }

    pub fn apply(&self, command: Command) -> Result<Value> {
        let create = matches!(&command, Command::Create { .. });
        let Some(db) = self.open(create)? else {
            return match command {
                Command::List => Ok(json!({"chats": []})),
                _ => Err(Rejected::Missing.into()),
            };
        };
        match command {
            Command::List => {
                let mut st = db.prepare(
                    "SELECT id,title,revision FROM conversations
                    WHERE username=?1 ORDER BY updated DESC, rowid DESC LIMIT 12",
                )?;
                let rows = st.query_map([self.username], |r| Ok(json!({
                    "id":r.get::<_,String>(0)?, "title":r.get::<_,String>(1)?, "revision":r.get::<_,i64>(2)?
                })))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(json!({"chats":rows}))
            }
            Command::Create { title: raw_title } => {
                let title = title(&raw_title)?;
                let count: i64 = db.query_row(
                    "SELECT COUNT(*) FROM conversations WHERE username=?1",
                    [self.username],
                    |row| row.get(0),
                )?;
                ensure!(count < CHAT_LIMIT, Rejected::Full);
                let id = new_id()?;
                db.execute(
                    "INSERT INTO conversations (id,username,title,revision,transcript,updated)
                    VALUES(?1,?2,?3,1,?4,unixepoch())",
                    params![id, self.username, title, r#"{"turns":[],"omitted":false}"#],
                )?;
                Ok(json!({"id":id,"title":title,"revision":1,"turns":[],"omitted":false}))
            }
            Command::Read { id } => {
                let (title, revision, transcript) = self.transcript(&db, &id)?;
                Ok(
                    json!({"id":id,"title":title,"revision":revision,"turns":transcript.turns,"omitted":transcript.omitted}),
                )
            }
            Command::Rename {
                reference,
                title: raw_title,
            } => {
                reference.validate()?;
                let title = title(&raw_title)?;
                let changed = db.execute(
                    "UPDATE conversations SET title=?1,revision=revision+1,updated=unixepoch()
                    WHERE username=?2 AND id=?3 AND revision=?4",
                    params![title, self.username, reference.id, reference.revision],
                )?;
                ensure!(changed == 1, Rejected::Conflict);
                Ok(json!({"id":reference.id,"title":title,"revision":reference.revision+1}))
            }
            Command::Delete { reference } => {
                reference.validate()?;
                let changed = db.execute(
                    "DELETE FROM conversations WHERE username=?1 AND id=?2 AND revision=?3",
                    params![self.username, reference.id, reference.revision],
                )?;
                ensure!(changed == 1, Rejected::Conflict);
                Ok(json!({"ok":true}))
            }
        }
    }

    /// Verify the revision before any provider work. History context is an explicit,
    /// per-send opt-in, limited to whole recent pairs from this member's own chat.
    pub fn context(&self, reference: &Reference, include_recent: bool) -> Result<History> {
        reference.validate()?;
        let db = self.open(false)?.ok_or(Rejected::Missing)?;
        if !include_recent {
            let revision = db
                .query_row(
                    "SELECT revision FROM conversations WHERE username=?1 AND id=?2",
                    params![self.username, reference.id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(Rejected::Missing)?;
            Self::expected(revision, reference)?;
            return Ok(vec![]);
        }
        let (_, revision, transcript) = self.transcript(&db, &reference.id)?;
        Self::expected(revision, reference)?;
        let mut budget: usize = 4096;
        let mut recent: History = transcript
            .turns
            .into_iter()
            .rev()
            .take(2)
            .take_while(|(p, r)| {
                let Some(left) = budget.checked_sub(p.len() + r.len()) else {
                    return false;
                };
                budget = left;
                true
            })
            .collect();
        recent.reverse();
        Ok(recent)
    }

    /// Append the provider's completed turn only if the same live session and
    /// revision still authorize it. Never recreate a deleted conversation.
    pub fn append(&self, reference: &Reference, prompt: &str, reply: &str) -> Result<Value> {
        let db = self.open(false)?.ok_or(Rejected::Missing)?;
        let (mut title, revision, mut transcript) = self.transcript(&db, &reference.id)?;
        if revision == 1 && transcript.turns.is_empty() && title == "New conversation" {
            // Don't derive a persisted title from a failed or unsent prompt.
            title = prompt
                .chars()
                .map(|ch| {
                    if ch.is_whitespace() || ch.is_control() {
                        ' '
                    } else {
                        ch
                    }
                })
                .take(56)
                .collect::<String>()
                .trim()
                .to_owned();
            if title.is_empty() {
                title = "New conversation".to_owned();
            }
        }
        Self::expected(revision, reference)?;
        let clipped = reply.len() > REPLY_LIMIT;
        let mut end = REPLY_LIMIT.min(reply.len());
        while !reply.is_char_boundary(end) {
            end -= 1;
        }
        let mut retained = reply[..end].to_string();
        if clipped {
            retained.push_str("\n[Reply shortened in saved history.]");
        }
        transcript.turns.push((prompt.into(), retained.clone()));
        let serialized = loop {
            let bytes = serde_json::to_string(&transcript)?;
            if transcript.turns.len() <= TURN_LIMIT && bytes.len() <= DATA_LIMIT {
                break bytes;
            }
            ensure!(transcript.turns.len() > 1, "Reply exceeds storage bounds.");
            transcript.turns.remove(0);
            transcript.omitted = true;
        };
        let changed = db.execute(
            "UPDATE conversations SET transcript=?1,title=?5,revision=revision+1,updated=unixepoch()
            WHERE username=?2 AND id=?3 AND revision=?4",
            params![serialized, self.username, reference.id, reference.revision, title],
        )?;
        ensure!(changed == 1, Rejected::Conflict);
        Ok(
            json!({"id":reference.id,"revision":revision+1,"title":title,"retained":retained,"omitted":transcript.omitted}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(value: &Value) -> Reference {
        serde_json::from_value(json!({"id":value["id"],"revision":value["revision"]})).unwrap()
    }

    #[test]
    fn distinct_scopes_and_no_overwrite_after_stale_edit_or_removal() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let config = temp.path().join("lauren.toml");
        let alice = Store {
            config: &config,
            profile: "personal",
            username: "alice",
            installation: [1; 16],
        };
        let bob = Store {
            username: "bob",
            ..alice
        };
        let different_profile = Store {
            profile: "another",
            ..alice
        };
        let new_installation = Store {
            installation: [2; 16],
            ..alice
        };
        let created = alice.apply(Command::Create {
            title: "New conversation".into(),
        })?;
        let id = created["id"].as_str().unwrap();
        assert!(valid_id(id));
        assert_eq!(alice.context(&reference(&created), true)?, vec![]);
        let first = alice.append(
            &reference(&created),
            "Private first prompt",
            "Private first reply",
        )?;
        assert_eq!(first["title"], "Private first prompt");
        assert_eq!(first["revision"], 2);
        for other in [bob, different_profile, new_installation] {
            assert_eq!(other.apply(Command::List)?["chats"], json!([]));
            let err = other.apply(Command::Read { id: id.into() }).unwrap_err();
            assert!(matches!(err.downcast_ref(), Some(Rejected::Missing)));
            assert!(
                other
                    .apply(Command::Rename {
                        reference: reference(&first),
                        title: "Not permitted".into()
                    })
                    .is_err()
            );
            assert!(
                other
                    .apply(Command::Delete {
                        reference: reference(&first)
                    })
                    .is_err()
            );
            assert!(other.context(&reference(&first), true).is_err());
        }
        assert!(alice.append(&reference(&created), "Old", "No").is_err());
        assert_eq!(alice.context(&reference(&first), false)?, vec![]);
        assert_eq!(
            alice.context(&reference(&first), true)?,
            vec![("Private first prompt".into(), "Private first reply".into())]
        );
        let renamed = alice.apply(Command::Rename {
            reference: reference(&first),
            title: "Renamed".into(),
        })?;
        assert_eq!(renamed["revision"], 3);
        assert!(
            alice
                .apply(Command::Delete {
                    reference: reference(&first)
                })
                .is_err()
        );
        alice.apply(Command::Delete {
            reference: reference(&renamed),
        })?;
        assert!(
            alice
                .append(&reference(&renamed), "Delayed", "Reply")
                .is_err()
        );
        assert_eq!(alice.apply(Command::List)?["chats"], json!([]));
        Ok(())
    }

    #[test]
    fn retention_and_recent_model_context_are_independently_bounded() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let config = temp.path().join("lauren.toml");
        let store = Store {
            config: &config,
            profile: "personal",
            username: "alice",
            installation: [1; 16],
        };
        let mut active = store.apply(Command::Create {
            title: "New conversation".into(),
        })?;
        for turn in 0..31 {
            active = store.append(&reference(&active), &format!("Question {turn}"), "answer")?;
        }
        let id = active["id"].as_str().unwrap().to_owned();
        let reopened = store.apply(Command::Read { id: id.clone() })?;
        assert_eq!(reopened["turns"].as_array().unwrap().len(), 30);
        assert_eq!(reopened["turns"][0][0], "Question 1");
        assert_eq!(reopened["omitted"], true);
        assert_eq!(store.context(&reference(&active), true)?.len(), 2);
        let large = store.append(&reference(&active), "Oversize", &"😀".repeat(8 * 1024))?;
        assert!(
            large["retained"]
                .as_str()
                .unwrap()
                .ends_with("[Reply shortened in saved history.]")
        );
        assert_eq!(store.context(&reference(&large), true)?, vec![]);
        let reopened = store.apply(Command::Read { id })?;
        assert!(reopened["turns"].as_array().unwrap().len() <= TURN_LIMIT);
        for _ in 1..CHAT_LIMIT {
            store.apply(Command::Create {
                title: "Another".into(),
            })?;
        }
        assert!(matches!(
            store
                .apply(Command::Create {
                    title: "Too many".into()
                })
                .unwrap_err()
                .downcast_ref(),
            Some(Rejected::Full)
        ));
        Ok(())
    }
}
