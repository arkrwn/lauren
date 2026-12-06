//! Owner-only persisted conversations. Never the source of model context.
use super::private_sql;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const NAMESPACE: &str = "chat-sync-v1";
pub(super) const REQUEST_LIMIT: usize = 300 * 1024;
const CHAT_LIMIT: i64 = 12;
const TURN_LIMIT: usize = 40;
const DATA_LIMIT: usize = 256 * 1024;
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
            Self::Missing => "That server chat is no longer available.",
            Self::Conflict => {
                "Another device changed this server chat. Your local version was kept."
            }
            Self::Full => "12 server chats are already saved. Remove one before saving another.",
            Self::Invalid => "Invalid server chat data or storage limit reached.",
        })
    }
}
impl std::error::Error for Rejected {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    name: String,
    command: Command,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    List,
    Read {
        id: String,
    },
    Save {
        id: String,
        revision: Option<i64>,
        chat: Chat,
    },
    Delete {
        id: String,
        revision: i64,
    },
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Chat {
    title: String,
    turns: Vec<(String, String)>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
            }
        })
}

fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chats (
        id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL, revision INTEGER NOT NULL,
        turns TEXT NOT NULL, updated INTEGER NOT NULL
    );",
    )?;
    Ok(())
}

fn valid_chat(chat: &Chat) -> bool {
    !chat.title.trim().is_empty()
        && chat.title.len() <= 256
        && !chat.title.chars().any(|c| c.is_control())
        && !chat.turns.is_empty()
        && chat.turns.len() <= TURN_LIMIT
        && chat.turns.iter().all(|(prompt, reply)| {
            !prompt.trim().is_empty()
                && prompt.len() <= 8192
                && !reply.trim().is_empty()
                && reply.len() <= DATA_LIMIT
        })
}

fn apply(db: &mut Connection, command: Command) -> Result<Value> {
    schema(db)?;
    match command {
        Command::List => {
            let mut q = db
                .prepare("SELECT id,title,revision FROM chats ORDER BY updated DESC,id LIMIT ?1")?;
            let chats = q
                .query_map([CHAT_LIMIT], |row| {
                    let id: String = row.get(0)?;
                    let title: String = row.get(1)?;
                    let revision: i64 = row.get(2)?;
                    Ok(json!({"id": id, "title": title, "revision": revision}))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(json!({"chats": chats}))
        }
        Command::Read { id } => {
            ensure!(valid_id(&id), Rejected::Invalid);
            let (title, revision, turns): (String, i64, String) = db
                .query_row(
                    "SELECT title,revision,turns FROM chats WHERE id=?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or(Rejected::Missing)?;
            let turns: Vec<(String, String)> = serde_json::from_str(&turns)?;
            Ok(json!({"id": id, "revision": revision, "chat": Chat {title,turns}}))
        }
        Command::Save { id, revision, chat } => {
            ensure!(valid_id(&id) && valid_chat(&chat), Rejected::Invalid);
            let turns = serde_json::to_string(&chat.turns)?;
            ensure!(turns.len() <= DATA_LIMIT, Rejected::Invalid);
            let tx = db.transaction_with_behavior(Immediate)?;
            let next = if let Some(revision) = revision {
                ensure!((1..MAX_REVISION).contains(&revision), Rejected::Invalid);
                let changed = tx.execute(
                    "UPDATE chats SET title=?1,turns=?2,revision=revision+1,updated=unixepoch()
                     WHERE id=?3 AND revision=?4",
                    params![chat.title, turns, id, revision],
                )?;
                ensure!(changed == 1, Rejected::Conflict);
                revision + 1
            } else {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM chats WHERE id=?1)",
                    [&id],
                    |r| r.get(0),
                )?;
                ensure!(!exists, Rejected::Conflict);
                let count: i64 = tx.query_row("SELECT count(*) FROM chats", [], |r| r.get(0))?;
                ensure!(count < CHAT_LIMIT, Rejected::Full);
                tx.execute(
                    "INSERT INTO chats(id,title,revision,turns,updated) VALUES(?1,?2,1,?3,unixepoch())",
                    params![id, chat.title, turns],
                )?;
                1
            };
            tx.commit()?;
            Ok(json!({"revision": next}))
        }
        Command::Delete { id, revision } => {
            ensure!(
                valid_id(&id) && (1..=MAX_REVISION).contains(&revision),
                Rejected::Invalid
            );
            let changed = db.execute(
                "DELETE FROM chats WHERE id=?1 AND revision=?2",
                params![id, revision],
            )?;
            ensure!(changed == 1, Rejected::Conflict);
            Ok(json!({"ok": true}))
        }
    }
}

pub(super) fn dispatch(config: &Path, value: Value) -> Result<Value> {
    let Request { name, command } = serde_json::from_value(value).map_err(|_| Rejected::Invalid)?;
    let (_, cfg) = crate::settings_store::snapshot(config)?;
    ensure!(cfg.profiles.contains_key(&name), Rejected::Missing);
    let create = matches!(&command, Command::Save { revision: None, .. });
    let Some(mut db) = private_sql::open(config, &name, NAMESPACE, create)? else {
        return if matches!(&command, Command::List) {
            Ok(json!({"chats": []}))
        } else {
            Err(Rejected::Missing.into())
        };
    };
    apply(&mut db, command)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "3e33cab0-8d55-4687-a035-ec71eb1f30dd";
    fn save(db: &mut Connection, revision: Option<i64>, reply: &str) -> Result<Value> {
        apply(
            db,
            Command::Save {
                id: ID.into(),
                revision,
                chat: Chat {
                    title: "Fixture".into(),
                    turns: vec![("Question".into(), reply.into())],
                },
            },
        )
    }

    #[test]
    fn reads_after_reopen_and_stale_client_cannot_overwrite_delete_or_recreate() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let file = scratch.path().join("fixture.sqlite3");
        assert_eq!(
            save(&mut Connection::open(&file)?, None, "Original")?["revision"],
            1
        );
        let mut db = Connection::open(&file)?;
        assert_eq!(save(&mut db, Some(1), "Newest")?["revision"], 2);
        for result in [
            save(&mut db, Some(1), "Stale"),
            save(&mut db, None, "Duplicate"),
            apply(
                &mut db,
                Command::Delete {
                    id: ID.into(),
                    revision: 1,
                },
            ),
        ] {
            assert!(matches!(
                result.unwrap_err().downcast_ref::<Rejected>(),
                Some(Rejected::Conflict)
            ));
        }
        assert_eq!(apply(&mut db, Command::List)?["chats"][0]["revision"], 2);
        assert_eq!(
            apply(&mut db, Command::Read { id: ID.into() })?["chat"]["turns"][0][1],
            "Newest"
        );
        apply(
            &mut db,
            Command::Delete {
                id: ID.into(),
                revision: 2,
            },
        )?;
        assert!(save(&mut db, Some(2), "Resurrect").is_err());
        assert_eq!(apply(&mut db, Command::List)?["chats"], json!([]));
        Ok(())
    }

    #[test]
    fn excludes_browser_drafts_and_rejects_oversized_payloads() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        assert!(save(&mut db, None, &"é".repeat(DATA_LIMIT)).is_err());
        assert!(
            serde_json::from_value::<Request>(json!({"name":"personal","command":{
                "op":"save","id":ID,"chat":{"title":"Fixture","turns":[["a","b"]],"draft":"unsent"}
            }}))
            .is_err()
        );
        assert_eq!(apply(&mut db, Command::List)?["chats"], json!([]));
        Ok(())
    }
}
