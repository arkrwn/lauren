use anyhow::{Context, Result, ensure};
use lauren::stream::Usage;
use rusqlite::{Connection, params};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::Semaphore;

const DAYS: i64 = 30;
const MAX_TOKEN_REPORT: u32 = 1_000_000_000;
static WRITERS: Semaphore = Semaphore::const_new(4);

fn today() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() / 86_400,
    )?)
}

fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS daily(
            day INTEGER PRIMARY KEY, chat INTEGER NOT NULL, tasks INTEGER NOT NULL,
            input INTEGER NOT NULL, output INTEGER NOT NULL,
            input_reports INTEGER NOT NULL, output_reports INTEGER NOT NULL);",
    )?;
    Ok(())
}

pub(super) fn note(path: PathBuf, name: String, task: bool, usage: Option<Usage>) {
    let Ok(slot) = WRITERS.try_acquire() else {
        return;
    };
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let _ = (|| record(&path, &name, today()?, task, usage))();
    });
}

fn record(path: &Path, name: &str, day: i64, task: bool, usage: Option<Usage>) -> Result<()> {
    let mut db = super::private_sql::open(path, name, "usage", true)?
        .context("Usage database unavailable.")?;
    schema(&db)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM daily WHERE day < ?1 OR day > ?2",
        [day - DAYS + 1, day],
    )?;
    let valid = |n: Option<u32>| n.filter(|n| *n <= MAX_TOKEN_REPORT).map(|n| n as i64);
    let input = valid(usage.as_ref().and_then(|v| v.input_tokens));
    let output = valid(usage.as_ref().and_then(|v| v.output_tokens));
    tx.execute(
        "INSERT INTO daily VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(day) DO UPDATE SET
           chat=chat+excluded.chat, tasks=tasks+excluded.tasks, input=input+excluded.input,
           output=output+excluded.output, input_reports=input_reports+excluded.input_reports,
           output_reports=output_reports+excluded.output_reports",
        params![
            day,
            !task,
            task,
            input.unwrap_or(0),
            output.unwrap_or(0),
            input.is_some(),
            output.is_some()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Default, Serialize)]
pub(super) struct Totals {
    chat: i64,
    tasks: i64,
    input: i64,
    output: i64,
    input_reports: i64,
    output_reports: i64,
    chat_days: Vec<i64>,
}

fn totals(path: &Path, name: &str, day: i64) -> Result<Totals> {
    let mut result = Totals {
        chat_days: vec![0; 7],
        ..Default::default()
    };
    let Some(db) = super::private_sql::open(path, name, "usage", false)? else {
        return Ok(result);
    };
    // An empty file after an interrupted initial write is treated as unavailable, not as a fabricated zero.
    let mut query = db.prepare("SELECT day,chat,tasks,input,output,input_reports,output_reports FROM daily WHERE day BETWEEN ?1 AND ?2")?;
    let mut rows = query.query([day - 6, day])?;
    while let Some(row) = rows.next()? {
        let ordinal: i64 = row.get(0)?;
        let chat: i64 = row.get(1)?;
        result.chat_days[usize::try_from(ordinal - day + 6)?] = chat;
        result.chat += chat;
        result.tasks += row.get::<_, i64>(2)?;
        result.input += row.get::<_, i64>(3)?;
        result.output += row.get::<_, i64>(4)?;
        result.input_reports += row.get::<_, i64>(5)?;
        result.output_reports += row.get::<_, i64>(6)?;
    }
    Ok(result)
}

pub(super) fn summary(path: &Path, name: &str) -> Result<Totals> {
    let (_, settings) = crate::settings_store::snapshot(path)?;
    ensure!(settings.profiles.contains_key(name), "Unknown profile.");
    totals(path, name, today()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_scoped_and_counts_only_reported_tokens() -> Result<()> {
        let base = tempfile::tempdir()?;
        let path = base.path().join("config.toml");
        assert_eq!(totals(&path, "personal", 100)?.chat, 0);
        record(&path, "personal", 93, false, None)?;
        record(&path, "personal", 94, false, None)?;
        record(
            &path,
            "personal",
            100,
            false,
            Some(Usage {
                input_tokens: Some(18),
                output_tokens: Some(3),
            }),
        )?;
        record(&path, "personal", 100, true, None)?;
        record(&path, "work", 100, false, None)?;
        let t = totals(&path, "personal", 100)?;
        assert_eq!(
            (
                t.chat,
                t.tasks,
                t.input,
                t.output,
                t.input_reports,
                t.output_reports
            ),
            (2, 1, 18, 3, 1, 1)
        );
        assert_eq!(t.chat_days, [1, 0, 0, 0, 0, 0, 1]);
        assert_eq!(totals(&path, "work", 100)?.chat, 1);
        Ok(())
    }
}
