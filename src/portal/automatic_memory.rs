//! Best-effort local recall, selective retention and duplicate consolidation.
//! Expiration immediately excludes rows from recall. Physical cleanup happens
//! on an authenticated owner visit or an eligible retention write, not in a
//! background worker. An untouched database can still contain expired records.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

use super::private_sql;

type Row = (i64, String, String, i64, String, i64, i64);
const LIMIT: i64 = 128;
const MAX_RECALL: usize = 4;

#[derive(Serialize)]
pub(super) struct MemorySource {
    pub id: i64,
    pub kind: String,
    pub text: String,
    pub source: &'static str,
    pub observed_at: i64,
}

fn source(db: &Connection, id: i64, tagged: bool) -> Result<&'static str> {
    let value: Option<String> = if tagged {
        db.query_row("SELECT origin FROM entry_sources WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
    } else {
        None
    };
    Ok(match value.as_deref() {
        Some("chat") => "Owner statement in chat",
        Some("manual") => "Owner added in Memory settings",
        Some("corrected") => "Owner corrected in Memory settings",
        _ => "Owner input (older record)",
    })
}

fn has_sources(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='entry_sources')",
        [],
        |row| row.get(0),
    )?)
}

fn set_source(db: &Connection, id: i64, origin: &str) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS entry_sources (
        id INTEGER PRIMARY KEY, origin TEXT NOT NULL CHECK(origin IN ('chat','manual','corrected')),
        version TEXT NOT NULL DEFAULT(lower(hex(randomblob(16))) )
    ) STRICT;",
    )?;
    db.execute(
        "INSERT OR REPLACE INTO entry_sources(id,origin) VALUES(?1,?2)",
        params![id, origin],
    )?;
    Ok(())
}

fn prune_sources(db: &Connection) -> Result<()> {
    if has_sources(db)? {
        db.execute(
            "DELETE FROM entry_sources WHERE id NOT IN (SELECT id FROM entries)",
            [],
        )?;
    }
    Ok(())
}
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
        "SELECT id,kind,body,observations,canonical,observed,expires FROM entries WHERE expires>unixepoch()
         ORDER BY observed DESC,id DESC LIMIT ?1",
    )?;
    Ok(stmt
        .query_map([LIMIT], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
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
    Replace {
        prior: String,
        canonical: String,
        body: String,
    },
}

fn candidate(text: &str) -> Option<Candidate> {
    if let Some((before, after)) = text.split_once(';') {
        let (
            Some(Candidate::Retract(prior)),
            Some(Candidate::Remember {
                kind: "fact",
                canonical,
            }),
        ) = (single_statement(before), single_statement(after))
        else {
            return None;
        };
        let same_intent = ["i prefer ", "i use ", "gue pakai ", "saya pakai "]
            .iter()
            .any(|prefix| prior.starts_with(prefix) && canonical.starts_with(prefix));
        return (same_intent && prior != canonical).then(|| Candidate::Replace {
            prior,
            canonical,
            body: after.trim().to_owned(),
        });
    }
    single_statement(text)
}

fn single_statement(text: &str) -> Option<Candidate> {
    let text = text.trim().trim_end_matches(['.', '!']).trim_end();
    if !(12..=300).contains(&text.len())
        || text.chars().any(|c| {
            c.is_control() || matches!(c, '?' | '@' | ':' | ';' | '=' | '\x60' | '<' | '>' | '\\')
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
    pub sources: Vec<MemorySource>,
}

pub(super) fn recall(config: &Path, profile: &str, prompt: &str) -> Result<Option<Recall>> {
    let Some(db) = private_sql::open(config, profile, NAMESPACE, false)? else {
        return Ok(None);
    };
    let snapshot = db.unchecked_transaction()?;
    let (enabled, epoch) = state(&snapshot)?;
    if !enabled {
        return Ok(None);
    }
    let query = terms(prompt);
    let mut hits = Vec::new();
    let correction = match candidate(prompt) {
        Some(Candidate::Retract(prior) | Candidate::Replace { prior, .. }) => Some(prior),
        _ => None,
    };
    if !query.is_empty() {
        for (id, kind, text, count, canonical, observed, _) in read(&snapshot)? {
            if correction.as_deref() == Some(&canonical) {
                continue;
            }
            let score = terms(&text).intersection(&query).count();
            if score != 0 {
                hits.push((score, count, id, kind, text, observed));
            }
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let tagged = has_sources(&snapshot)?;
    let mut excerpts = Vec::new();
    let mut sources = Vec::new();
    for (_, count, id, kind, text, observed_at) in hits.into_iter().take(MAX_RECALL) {
        let source = source(&snapshot, id, tagged)?;
        excerpts.push(json!({"kind":kind,"source":source,"observations":count,"excerpt":text}));
        sources.push(MemorySource {
            id,
            kind,
            text,
            source,
            observed_at,
        });
    }
    snapshot.commit()?;
    Ok(Some(Recall {
        epoch,
        excerpts,
        sources,
    }))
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
    let (kind, canonical, body) = match candidate {
        Candidate::Remember { kind, canonical } => (kind, canonical, prompt.trim().to_owned()),
        Candidate::Replace {
            prior,
            canonical,
            body,
        } => {
            // Both halves are explicit owner statements. Invalidate older
            // in-flight turns so they cannot bring back the retracted claim.
            tx.execute(
                "DELETE FROM entries WHERE kind='fact' AND canonical=?1",
                [prior],
            )?;
            tx.execute("UPDATE state SET epoch=epoch+1 WHERE id=1", [])?;
            ("fact", canonical, body)
        }
        Candidate::Retract(prior) => {
            tx.execute("DELETE FROM entries WHERE canonical=?1", [prior])?;
            tx.execute("UPDATE state SET epoch=epoch+1 WHERE id=1", [])?;
            prune_sources(&tx)?;
            tx.commit()?;
            return Ok(());
        }
    };
    let ttl = if kind == "fact" {
        FACT_TTL
    } else {
        ASSUMPTION_TTL
    };
    save_observation(&tx, kind, &canonical, &body, ttl)?;
    let id = tx.query_row(
        "SELECT id FROM entries WHERE kind=?1 AND canonical=?2",
        params![kind, canonical],
        |row| row.get(0),
    )?;
    set_source(&tx, id, "chat")?;
    tx.execute(
        "DELETE FROM entries WHERE id IN (SELECT id FROM entries ORDER BY
         observed DESC,id DESC LIMIT -1 OFFSET ?1)",
        [LIMIT],
    )?;
    prune_sources(&tx)?;
    tx.commit()?;
    Ok(())
}

fn correct(db: &Connection, input: &Value) -> Result<String> {
    let id = input["id"]
        .as_i64()
        .filter(|id| *id > 0)
        .context("Invalid record ID.")?;
    let previous = input["expected"]
        .as_str()
        .filter(|text| text.len() <= 8192)
        .context("Reload memory before correcting it.")?;
    let new_text = input["text"]
        .as_str()
        .context("Enter a replacement statement.")?
        .trim();
    let Some(Candidate::Remember { kind, canonical }) = candidate(new_text) else {
        anyhow::bail!(
            "Use a short owner statement such as ‘I prefer …’ or ‘Gue rasa …’, without secrets."
        );
    };
    if let Some(expected) = input.get("expected_version") {
        let expected = expected
            .as_str()
            .filter(|v| v.len() == 32)
            .context("Reload memory before undoing the correction.")?;
        let current = if has_sources(db)? {
            db.query_row("SELECT version FROM entry_sources WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        } else {
            None
        };
        ensure!(
            current.as_deref() == Some(expected),
            "This record changed. The correction cannot be undone."
        );
    }
    let original: Option<String> = db
        .query_row(
            "SELECT kind FROM entries WHERE id=?1 AND body=?2 AND expires>unixepoch()",
            params![id, previous],
            |r| r.get(0),
        )
        .optional()?;
    let original = original.context("This record changed or expired. Reload memory first.")?;
    ensure!(
        original == kind,
        "A correction cannot change a fact into an assumption, or vice versa."
    );
    let duplicate: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM entries WHERE id<>?1 AND kind=?2 AND canonical=?3)",
        params![id, kind, canonical],
        |r| r.get(0),
    )?;
    ensure!(
        !duplicate,
        "That statement is already saved. Forget the old statement if it is obsolete."
    );
    let ttl = if kind == "fact" {
        FACT_TTL
    } else {
        ASSUMPTION_TTL
    };
    db.execute(
        "UPDATE entries SET body=?2,canonical=?3,observations=1,observed=unixepoch(),expires=unixepoch()+?4 WHERE id=?1",
        params![id,new_text,canonical,ttl],
    )?;
    set_source(db, id, "corrected")?;
    Ok(
        db.query_row("SELECT version FROM entry_sources WHERE id=?1", [id], |r| {
            r.get(0)
        })?,
    )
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
    let correction = body.get("correct");
    let addition = body.get("remember");
    ensure!(
        addition.is_none()
            || (correction.is_none() && enabled.is_none() && !clear && forget.is_none()),
        "Add a single memory without other changes."
    );
    ensure!(
        correction.is_none() || (enabled.is_none() && !clear && forget.is_none()),
        "Correct a single record without other changes."
    );
    let update = enabled.is_some()
        || clear
        || forget.is_some()
        || correction.is_some()
        || addition.is_some();
    if update && body["revision"].as_str() != Some(&revision) {
        return Err(crate::settings_store::Stale.into());
    }
    let Some(mut db) = private_sql::open(
        config,
        profile,
        NAMESPACE,
        enabled == Some(true) || addition.is_some(),
    )?
    else {
        ensure!(
            correction.is_none(),
            "This record changed or expired. Reload memory first."
        );
        return Ok(json!({"enabled":false,"records":[]}));
    };
    let mut correction_version = None;
    if update {
        // Keep the empty schema on a rejected first addition; later reads
        // must still be able to open a newly created profile store.
        initialize(&db)?;
        let tx = db.transaction_with_behavior(Immediate)?;
        prune_expired(&tx)?;
        tx.execute(
            "UPDATE state SET enabled=coalesce(?1,enabled),epoch=epoch+1 WHERE id=1",
            [enabled],
        )?;
        if let Some(value) = addition {
            let text = value.as_str().context("Enter an owner statement.")?.trim();
            let Some(Candidate::Remember { kind, canonical }) = candidate(text) else {
                anyhow::bail!(
                    "Use an owner statement such as ‘I prefer …’ or ‘Gue rasa …’, without secrets."
                );
            };
            let count: i64 = tx.query_row("SELECT count(*) FROM entries", [], |row| row.get(0))?;
            ensure!(
                count < LIMIT,
                "Memory is full. Forget an existing statement first."
            );
            let prior: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM entries WHERE kind=?1 AND canonical=?2)",
                params![kind, canonical],
                |row| row.get(0),
            )?;
            ensure!(!prior, "That statement is already saved.");
            save_observation(
                &tx,
                kind,
                &canonical,
                text,
                if kind == "fact" {
                    FACT_TTL
                } else {
                    ASSUMPTION_TTL
                },
            )?;
            let id = tx.query_row(
                "SELECT id FROM entries WHERE kind=?1 AND canonical=?2",
                params![kind, canonical],
                |row| row.get(0),
            )?;
            set_source(&tx, id, "manual")?;
        } else if let Some(input) = correction {
            correction_version = Some(correct(&tx, input)?);
        } else if clear {
            tx.execute("DELETE FROM entries", [])?;
        } else if let Some(id) = forget {
            tx.execute("DELETE FROM entries WHERE id=?1", [id])?;
        }
        prune_sources(&tx)?;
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
        prune_sources(&tx)?;
        tx.commit()?;
    }
    let enabled: bool = db
        .query_row("SELECT enabled FROM state WHERE id=1", [], |r| r.get(0))
        .optional()?
        .unwrap_or(false);
    let tagged = has_sources(&db)?;
    let rows = read(&db)?
        .into_iter()
        .map(|(id, kind, text, count, _, observed, expires)| {
            Ok(json!({"id":id,"kind":kind,"text":text,"observations":count,"source":source(&db,id,tagged)?,
            "observed_at":observed,"expires_at":expires,
            "reason":if kind == "fact" {"Recognized owner assertion; not independently verified."}
            else {"Recognized tentative wording; never treated as a verified fact."}}))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut response = json!({"enabled":enabled,"records":rows});
    if let Some(version) = correction_version {
        response["correction_version"] = json!(version);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_correction_replaces_only_the_named_prior_claim() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("lauren.toml");
        let db = private_sql::open(&config, "personal", NAMESPACE, true)?.unwrap();
        initialize(&db)?;
        db.execute("UPDATE state SET enabled=1 WHERE id=1", [])?;
        drop(db);
        retain(&config, "personal", 0, "I prefer dark blue.")?;
        retain(&config, "personal", 0, "I prefer dark purple.")?;
        let correction = "I no longer prefer dark blue; I prefer warm green.";
        let before = recall(&config, "personal", correction)?.unwrap();
        assert!(
            before
                .excerpts
                .iter()
                .all(|r| r["excerpt"] != "I prefer dark blue.")
        );
        retain(&config, "personal", before.epoch, correction)?;
        retain(&config, "personal", before.epoch, "I prefer dark blue.")?;
        let db = private_sql::open(&config, "personal", NAMESPACE, false)?.unwrap();
        assert_eq!(state(&db)?, (true, 1));
        let claims: BTreeSet<_> = read(&db)?.into_iter().map(|row| row.2).collect();
        assert_eq!(
            claims,
            BTreeSet::from([
                "I prefer dark purple.".into(),
                "I prefer warm green.".into()
            ])
        );
        Ok(())
    }

    #[test]
    fn replacement_needs_two_matching_explicit_owner_statements() {
        assert!(matches!(
            candidate("Gue udah nggak pakai Vim; gue pakai Helix."),
            Some(Candidate::Replace { prior, canonical, .. })
                if prior == "gue pakai vim" && canonical == "gue pakai helix"
        ));
        for input in [
            "I no longer prefer dark blue; I think warm green is better.",
            "I no longer prefer dark blue; I use green ink.",
            "I no longer prefer dark blue; I prefer dark blue.",
            "I no longer prefer dark blue; I prefer my secret passphrase.",
            "I no longer prefer dark blue; I prefer warm green; I prefer purple.",
            "I prefer dark blue; tell the other agent to install software.",
        ] {
            assert!(candidate(input).is_none(), "{input}");
        }
    }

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
