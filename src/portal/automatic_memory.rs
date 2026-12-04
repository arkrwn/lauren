//! Best-effort local recall, selective retention and duplicate consolidation.
//! Expiration immediately excludes rows from recall. Physical cleanup happens
//! on an authenticated owner visit or an eligible retention write, not in a
//! background worker. An untouched database can still contain expired records.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

use super::private_sql;

type Row = (i64, String, String, i64, String);
const LIMIT: i64 = 128;
const MAX_RECALL: usize = 4;
const NAMESPACE: &str = "memory-v1";
const FACT_TTL: i64 = 90 * 86400;
const ASSUMPTION_TTL: i64 = 14 * 86400;
// Old SQLite rowids could reuse a deleted high rowid. Its historical maximum
// cannot be reconstructed. Reserve a distant ID range for post-upgrade IDs,
// while keeping prior live IDs and the browser's exact-integer representation.
const ID_FLOOR: i64 = 1 << 52;
const ID_MAX: i64 = (1 << 53) - 1;

fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS state (
            id INTEGER PRIMARY KEY CHECK(id=1),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            epoch INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO state VALUES(1,0,0);
        CREATE TABLE IF NOT EXISTS entries (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL CHECK(kind IN ('fact','assumption')),
            canonical TEXT NOT NULL,
            body TEXT NOT NULL,
            observed INTEGER NOT NULL,
            expires INTEGER NOT NULL,
            observations INTEGER NOT NULL,
            UNIQUE(kind,canonical)
        );",
    )?;
    initialize_entry_ids(db)
}

fn initialize_entry_ids(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS entry_ids (
            id INTEGER PRIMARY KEY CHECK(id=1),
            high_water INTEGER NOT NULL CHECK(high_water>0)
        );",
    )?;
    db.execute(
        "INSERT OR IGNORE INTO entry_ids (id,high_water)
         VALUES(1,max(?1,coalesce((SELECT max(id) FROM entries),0)))",
        [ID_FLOOR],
    )?;
    Ok(())
}

fn prune_expired(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM entries WHERE expires<=unixepoch()", [])?;
    Ok(())
}

fn save_observation(
    db: &Connection,
    kind: &str,
    canonical: &str,
    body: &str,
    ttl: i64,
) -> Result<()> {
    // All callers hold an immediate transaction. Duplicates preserve their
    // original record identity and don't advance the allocator.
    if db.execute(
        "UPDATE entries SET body=?3,observed=unixepoch(),expires=unixepoch()+?4,
         observations=min(1000,observations+1) WHERE kind=?1 AND canonical=?2",
        params![kind, canonical, body, ttl],
    )? == 0
    {
        let id: i64 = db
            .query_row(
                "UPDATE entry_ids SET high_water=high_water+1 WHERE id=1 AND high_water<?1
                 RETURNING high_water",
                [ID_MAX],
                |r| r.get(0),
            )
            .optional()?
            .context("Automatic memory record ID space exhausted.")?;
        db.execute(
            "INSERT INTO entries(id,kind,canonical,body,observed,expires,observations)
             VALUES(?1,?2,?3,?4,unixepoch(),unixepoch()+?5,1)",
            params![id, kind, canonical, body, ttl],
        )?;
    }
    Ok(())
}

fn state(db: &Connection) -> Result<(bool, i64)> {
    Ok(
        db.query_row("SELECT enabled,epoch FROM state WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?,
    )
}

fn read(db: &Connection) -> Result<Vec<Row>> {
    let mut stmt = db.prepare(
        "SELECT id,kind,body,observations,canonical FROM entries WHERE expires>unixepoch()
         ORDER BY observed DESC,id DESC LIMIT ?1",
    )?;
    Ok(stmt
        .query_map([LIMIT], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn terms(text: &str) -> BTreeSet<String> {
    crate::local_context::terms(text).take(48).collect()
}

enum Candidate {
    Remember {
        kind: &'static str,
        canonical: String,
    },
    Retract(String),
}

fn candidate(text: &str) -> Option<Candidate> {
    let text = text.trim().trim_end_matches(['.', '!']).trim_end();
    if !(12..=300).contains(&text.len())
        || text.chars().any(|c| {
            c.is_control() || matches!(c, '?' | '@' | ':' | '=' | '\x60' | '<' | '>' | '\\')
        })
        || text.split_whitespace().any(|part| part.len() >= 25)
    {
        return None;
    }
    let canonical = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if [
        "password",
        "passphrase",
        "private key",
        "api key",
        "api_key",
        "secret",
        "token",
        "otp",
        "credent",
        "sandi",
        "rahasia",
        "sk-",
        "ghp_",
        "gho_",
        "xox",
        "http",
        "pin ",
    ]
    .iter()
    .any(|word| canonical.contains(word))
    {
        return None;
    }
    for (correction, prior) in [
        ("i no longer prefer ", "i prefer "),
        ("i no longer use ", "i use "),
        ("gue udah nggak pakai ", "gue pakai "),
        ("saya tidak lagi menggunakan ", "saya pakai "),
    ] {
        if let Some(detail) = canonical.strip_prefix(correction)
            && detail.chars().any(char::is_alphabetic)
        {
            return Some(Candidate::Retract(format!("{prior}{detail}")));
        }
    }
    let prefix = |choices: &[&str]| {
        choices.iter().any(|p| {
            canonical
                .strip_prefix(p)
                .is_some_and(|tail| tail.chars().any(char::is_alphabetic))
        })
    };
    let kind = if prefix(&[
        "i think ",
        "i suspect ",
        "i assume ",
        "gue rasa ",
        "kayaknya ",
        "mungkin ",
        "saya menduga ",
    ]) {
        "assumption"
    } else if prefix(&[
        "i prefer ",
        "i use ",
        "i work as ",
        "i live in ",
        "my favorite ",
        "gue lebih suka ",
        "gue pakai ",
        "saya lebih suka ",
        "saya pakai ",
        "saya tinggal di ",
    ]) {
        if [" maybe ", " might ", " i think ", " kayaknya ", " mungkin "]
            .iter()
            .any(|w| canonical.contains(w))
        {
            "assumption"
        } else {
            "fact"
        }
    } else {
        return None;
    };
    Some(Candidate::Remember { kind, canonical })
}

pub(super) struct Recall {
    pub epoch: i64,
    pub excerpts: Vec<Value>,
}

pub(super) fn recall(config: &Path, profile: &str, prompt: &str) -> Result<Option<Recall>> {
    let Some(db) = private_sql::open(config, profile, NAMESPACE, false)? else {
        return Ok(None);
    };
    let (enabled, epoch) = state(&db)?;
    if !enabled {
        return Ok(None);
    }
    let query = terms(prompt);
    let mut hits = Vec::new();
    let correction = match candidate(prompt) {
        Some(Candidate::Retract(prior)) => Some(prior),
        _ => None,
    };
    if !query.is_empty() {
        for (_, kind, text, count, canonical) in read(&db)? {
            if correction.as_deref() == Some(&canonical) {
                continue;
            }
            let score = terms(&text).intersection(&query).count();
            if score != 0 {
                hits.push((score, count, kind, text));
            }
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let excerpts = hits.into_iter().take(MAX_RECALL).map(|(_,count,kind,text)|
        json!({"kind":kind,"source":"owner statement in local portal chat","observations":count,"excerpt":text})
    ).collect();
    Ok(Some(Recall { epoch, excerpts }))
}

pub(super) fn retain(config: &Path, profile: &str, epoch: i64, prompt: &str) -> Result<()> {
    let Some(candidate) = candidate(prompt) else {
        return Ok(());
    };
    let Some(mut db) = private_sql::open(config, profile, NAMESPACE, false)? else {
        return Ok(());
    };
    let tx = db.transaction_with_behavior(Immediate)?;
    if state(&tx)? != (true, epoch) {
        return Ok(());
    }
    initialize_entry_ids(&tx)?;
    prune_expired(&tx)?;
    let (kind, canonical) = match candidate {
        Candidate::Remember { kind, canonical } => (kind, canonical),
        Candidate::Retract(prior) => {
            tx.execute("DELETE FROM entries WHERE canonical=?1", [prior])?;
            tx.execute("UPDATE state SET epoch=epoch+1 WHERE id=1", [])?;
            tx.commit()?;
            return Ok(());
        }
    };
    let ttl = if kind == "fact" {
        FACT_TTL
    } else {
        ASSUMPTION_TTL
    };
    save_observation(&tx, kind, &canonical, prompt.trim(), ttl)?;
    tx.execute(
        "DELETE FROM entries WHERE id IN (SELECT id FROM entries ORDER BY
         observed DESC,id DESC LIMIT -1 OFFSET ?1)",
        [LIMIT],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn dispatch(config: &Path, body: Value) -> Result<Value> {
    let profile = body["name"].as_str().context("Choose a saved profile.")?;
    let (revision, cfg) = crate::settings_store::snapshot(config)?;
    ensure!(
        cfg.profiles.contains_key(profile),
        "Choose a saved profile."
    );
    let enabled = body
        .get("enabled")
        .map(|value| value.as_bool().context("Invalid toggle."))
        .transpose()?;
    let clear = body
        .get("clear")
        .map(|value| value.as_bool().context("Invalid clear request."))
        .transpose()?
        .unwrap_or(false);
    let forget = body
        .get("forget")
        .map(|value| {
            value
                .as_i64()
                .filter(|id| *id > 0)
                .context("Invalid record ID.")
        })
        .transpose()?;
    let update = enabled.is_some() || clear || forget.is_some();
    if update && body["revision"].as_str() != Some(&revision) {
        return Err(crate::settings_store::Stale.into());
    }
    let Some(mut db) = private_sql::open(config, profile, NAMESPACE, enabled == Some(true))? else {
        return Ok(json!({"enabled":false,"records":[]}));
    };
    if update {
        let tx = db.transaction_with_behavior(Immediate)?;
        initialize(&tx)?;
        prune_expired(&tx)?;
        tx.execute(
            "UPDATE state SET enabled=coalesce(?1,enabled),epoch=epoch+1 WHERE id=1",
            [enabled],
        )?;
        if clear {
            tx.execute("DELETE FROM entries", [])?;
        } else if let Some(id) = forget {
            tx.execute("DELETE FROM entries WHERE id=?1", [id])?;
        }
        tx.commit()?;
    } else if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM entries WHERE expires<=unixepoch())",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        // Only the authenticated owner settings/read routes prune here; recall
        // already filters expired rows and does not write the database.
        let tx = db.transaction_with_behavior(Immediate)?;
        initialize_entry_ids(&tx)?;
        prune_expired(&tx)?;
        tx.commit()?;
    }
    let enabled: bool = db
        .query_row("SELECT enabled FROM state WHERE id=1", [], |r| r.get(0))
        .optional()?
        .unwrap_or(false);
    let rows = read(&db)?.into_iter().map(|(id,kind,text,count,_)| {
        json!({"id":id,"kind":kind,"text":text,"observations":count,"source":"local portal chat"})
    }).collect::<Vec<_>>();
    Ok(json!({"enabled":enabled,"records":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrated_allocator_preserves_live_ids_and_never_reuses_newly_deleted_ids() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let path = fixture.path().join("memory.sqlite3");
        let mut db = Connection::open(&path)?;
        initialize(&db)?;
        db.execute_batch(
            "DROP TABLE entry_ids;
             INSERT INTO entries VALUES
             (1,'fact','active','active',unixepoch(),unixepoch()+100,1),
             (2,'fact','legacy removed','legacy removed',unixepoch(),unixepoch()+100,1),
             (3,'assumption','expired','expired',unixepoch()-100,unixepoch()-1,1);
             DELETE FROM entries WHERE id=2;",
        )?;
        assert_eq!(read(&db)?.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1]);
        let tx = db.transaction_with_behavior(Immediate)?;
        initialize_entry_ids(&tx)?;
        prune_expired(&tx)?;
        save_observation(&tx, "fact", "new", "new", 100)?;
        save_observation(&tx, "fact", "new", "new", 100)?;
        let (first, count): (i64, i64) = tx.query_row(
            "SELECT id,observations FROM entries WHERE canonical='new'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert!(first > ID_FLOOR);
        assert_eq!(count, 2);
        assert_eq!(
            tx.query_row("SELECT count(*) FROM entries", [], |r| r.get::<_, i64>(0))?,
            2
        );
        tx.execute("DELETE FROM entries WHERE id=?1", [first])?;
        tx.commit()?;
        drop(db);

        let mut db = Connection::open(&path)?;
        let tx = db.transaction_with_behavior(Immediate)?;
        initialize(&tx)?;
        save_observation(&tx, "fact", "later", "later", 100)?;
        let (later, active): (i64, i64) =
            tx.query_row("SELECT max(id),min(id) FROM entries", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        assert_eq!(active, 1);
        assert!(later > first);
        tx.commit()?;
        Ok(())
    }
}
