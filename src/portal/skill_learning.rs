//! Owner-labeled evidence can suggest reviewable procedures, never activate them.
use super::private_sql;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const STORE: &str = "skill-learning-v1";
const MAX_WORKFLOWS: i64 = 32;
const MAX_RUNS: i64 = 16;
const MAX_VERSIONS: i64 = 6;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Success,
    Counterexample,
}
impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Counterexample => "counterexample",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {
        name: String,
    },
    Inspect {
        name: String,
        workflow: String,
    },
    Observe {
        name: String,
        workflow: String,
        run: String,
        outcome: Outcome,
        steps: Vec<String>,
    },
    Review {
        name: String,
        workflow: String,
        revision: String,
    },
    Evaluate {
        name: String,
        workflow: String,
        revision: String,
        positive: Vec<String>,
        negative: Vec<String>,
    },
    Rollback {
        name: String,
        workflow: String,
        revision: String,
        version: String,
    },
    Forget {
        name: String,
        workflow: String,
        run: String,
        revision: String,
    },
}
impl Request {
    fn name(&self) -> &str {
        match self {
            Self::List { name }
            | Self::Inspect { name, .. }
            | Self::Observe { name, .. }
            | Self::Review { name, .. }
            | Self::Evaluate { name, .. }
            | Self::Rollback { name, .. }
            | Self::Forget { name, .. } => name,
        }
    }
}

#[derive(Serialize)]
struct Observation {
    run: String,
    outcome: String,
    steps: Vec<String>,
    recorded_at: i64,
}

fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE IF NOT EXISTS workflows (
            id TEXT PRIMARY KEY,
            revision TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
            reviewed INTEGER NOT NULL DEFAULT 0 CHECK(reviewed IN (0,1))
         );
         CREATE TABLE IF NOT EXISTS observations (
            workflow TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
            run TEXT NOT NULL,
            outcome TEXT NOT NULL CHECK(outcome IN ('success','counterexample')),
            steps TEXT NOT NULL,
            recorded_at INTEGER NOT NULL DEFAULT (unixepoch()),
            PRIMARY KEY(workflow,run)
         );
         CREATE TABLE IF NOT EXISTS evaluations (
            workflow TEXT PRIMARY KEY REFERENCES workflows(id) ON DELETE CASCADE,
            revision TEXT NOT NULL, cases TEXT NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS reviewed_versions (
            workflow TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
            revision TEXT NOT NULL, steps TEXT NOT NULL, evaluated TEXT NOT NULL,
            reviewed_at INTEGER NOT NULL DEFAULT (unixepoch()),
            PRIMARY KEY(workflow,revision)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS review_reference (
            workflow TEXT PRIMARY KEY REFERENCES workflows(id) ON DELETE CASCADE,
            revision TEXT NOT NULL
         ) STRICT;",
    )?;
    Ok(())
}

fn identifier(value: &str, limit: usize) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    ensure!(
        (1..=limit).contains(&normalized.len())
            && normalized
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
        "Use letters, digits, dots, dashes or underscores in workflow and run IDs."
    );
    Ok(normalized)
}

fn normalize_steps(raw: Vec<String>, outcome: Outcome) -> Result<Vec<String>> {
    let min = if outcome == Outcome::Success { 2 } else { 0 };
    ensure!(
        (min..=8).contains(&raw.len()),
        "Use two to eight steps for a successful run."
    );
    let mut steps = Vec::new();
    for step in raw {
        ensure!(
            step.len() <= 160 && !step.chars().any(char::is_control),
            "Use short, single-line steps."
        );
        let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
        ensure!(
            !step.is_empty() && !steps.contains(&step),
            "Steps must be nonempty and distinct within a run."
        );
        steps.push(step);
    }
    Ok(steps)
}

/// Longest chain in the intersection of every run's precedence relations.
/// If two equally good chains exist, abstain instead of guessing the order.
fn derive(rows: &[Observation]) -> (&'static str, Vec<String>) {
    if rows.iter().any(|r| r.outcome == "counterexample") {
        return ("counterexample", Vec::new());
    }
    if rows.len() < 3 {
        return ("insufficient", Vec::new());
    }
    let first = &rows[0].steps;
    let positions: Vec<Vec<Option<usize>>> = first
        .iter()
        .map(|step| {
            rows.iter()
                .map(|r| r.steps.iter().position(|s| s == step))
                .collect()
        })
        .collect();
    let mut len = [0usize; 8];
    let mut ways = [0u8; 8];
    let mut prev = [None; 8];
    for i in 0..first.len() {
        if positions[i].iter().any(Option::is_none) {
            continue;
        }
        len[i] = 1;
        ways[i] = 1;
        for j in 0..i {
            if len[j] == 0 || !positions[j].iter().zip(&positions[i]).all(|(a, b)| a < b) {
                continue;
            }
            let candidate = len[j] + 1;
            if len[i] < candidate {
                len[i] = candidate;
                ways[i] = ways[j];
                prev[i] = Some(j);
            } else if len[i] == candidate {
                ways[i] = (ways[i] + ways[j]).min(2);
            }
        }
    }
    let best = len.into_iter().max().unwrap_or(0);
    if best < 2 || rows.iter().any(|r| best * 3 < r.steps.len() * 2) {
        return ("inconsistent", Vec::new());
    }
    let endpoints: Vec<usize> = (0..first.len()).filter(|i| len[*i] == best).collect();
    if endpoints.len() != 1 || ways[endpoints[0]] != 1 {
        return ("inconsistent", Vec::new());
    }
    let mut chain = Vec::with_capacity(best);
    let mut node = Some(endpoints[0]);
    while let Some(i) = node {
        chain.push(first[i].clone());
        node = prev[i];
    }
    chain.reverse();
    ("ready", chain)
}

fn current(db: &Connection, key: &str) -> Result<(String, bool)> {
    db.query_row(
        "SELECT revision,reviewed FROM workflows WHERE id=?1",
        [key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .context("Unknown workflow.")
}

fn scan(db: &Connection, key: &str) -> Result<Vec<Observation>> {
    let mut stmt = db.prepare(
        "SELECT run,outcome,steps,recorded_at FROM observations
                              WHERE workflow=?1 ORDER BY recorded_at,run LIMIT 17",
    )?;
    let mut rows = stmt.query([key])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let outcome: String = row.get(1)?;
        let kind = match outcome.as_str() {
            "success" => Outcome::Success,
            "counterexample" => Outcome::Counterexample,
            _ => bail!("Invalid stored feedback."),
        };
        let raw = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let steps = normalize_steps(raw, kind)?;
        result.push(Observation {
            run: row.get(0)?,
            outcome,
            steps,
            recorded_at: row.get(3)?,
        });
    }
    ensure!(
        result.len() <= MAX_RUNS as usize,
        "Too many stored examples."
    );
    Ok(result)
}

#[derive(Deserialize, Serialize)]
struct Cases {
    positive: Vec<String>,
    negative: Vec<String>,
}

fn contains_steps(sequence: &[String], expected: &[String]) -> bool {
    let mut remaining = sequence.iter();
    expected
        .iter()
        .all(|wanted| remaining.by_ref().any(|step| step == wanted))
}

fn matching_cases(proposal: &[String], cases: &Cases) -> (bool, bool) {
    (
        !proposal.is_empty() && contains_steps(&cases.positive, proposal),
        !proposal.is_empty() && !contains_steps(&cases.negative, proposal),
    )
}

fn evaluated(db: &Connection, key: &str, revision: &str) -> Result<Option<Cases>> {
    let saved: Option<String> = db
        .query_row(
            "SELECT cases FROM evaluations WHERE workflow=?1 AND revision=?2",
            params![key, revision],
            |r| r.get(0),
        )
        .optional()?;
    saved.map(|raw| Ok(serde_json::from_str(&raw)?)).transpose()
}

fn inspect(db: &Connection, key: &str) -> Result<Value> {
    let (revision, marked_reviewed) = current(db, key)?;
    let observations = scan(db, key)?;
    let (state, proposal) = derive(&observations);
    let evaluation = evaluated(db, key, &revision)?.map(|cases| {
        let (positive_ok, negative_ok) = matching_cases(&proposal, &cases);
        json!({"positive":cases.positive,"negative":cases.negative,"positive_ok":positive_ok,
               "negative_ok":negative_ok,"passed":positive_ok&&negative_ok})
    });
    let reviewed = marked_reviewed
        && evaluation
            .as_ref()
            .is_some_and(|value| value["passed"] == true);
    let mut stmt = db.prepare(
        "SELECT revision,steps,reviewed_at FROM reviewed_versions
        WHERE workflow=?1 ORDER BY reviewed_at DESC,rowid DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![key, MAX_VERSIONS], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut versions = Vec::new();
    for row in rows {
        let (saved_revision, steps, at) = row?;
        let steps: Vec<String> = serde_json::from_str(&steps)?;
        versions.push(json!({"revision":saved_revision,"steps":steps,"reviewed_at":at}));
    }
    let reference: Option<String> = db
        .query_row(
            "SELECT revision FROM review_reference WHERE workflow=?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(
        json!({"workflow":key,"revision":revision,"reviewed":reviewed,"state":state,
        "proposal":proposal,"observations":observations,"source":"owner_labeled_runs",
        "evaluation":evaluation,"versions":versions,"reference":reference}),
    )
}

fn update_revision(db: &Connection, key: &str) -> Result<()> {
    db.execute(
        "UPDATE workflows SET revision=lower(hex(randomblob(16))),reviewed=0 WHERE id=?1",
        [key],
    )?;
    Ok(())
}

fn operation(db: &mut Connection, req: Request) -> Result<Value> {
    initialize(db)?;
    match req {
        Request::List { .. } => {
            let mut stmt = db.prepare(
                "SELECT id,revision,reviewed AND EXISTS(SELECT 1 FROM evaluations
                    WHERE workflow=workflows.id AND revision=workflows.revision)
                    FROM workflows ORDER BY id LIMIT 32",
            )?;
            let workflows = stmt
                .query_map([], |r| {
                    Ok(
                        json!({"workflow":r.get::<_,String>(0)?,"revision":r.get::<_,String>(1)?,
                    "reviewed":r.get::<_,bool>(2)?}),
                    )
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(json!({"workflows":workflows}))
        }
        Request::Inspect { workflow, .. } => {
            let tx = db.transaction()?;
            inspect(&tx, &identifier(&workflow, 48)?)
        }
        Request::Observe {
            workflow,
            run,
            outcome,
            steps,
            ..
        } => {
            let key = identifier(&workflow, 48)?;
            let run = identifier(&run, 96)?;
            let steps = serde_json::to_string(&normalize_steps(steps, outcome)?)?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflows WHERE id=?1)",
                [&key],
                |r| r.get::<_, bool>(0),
            )? {
                let count: i64 =
                    tx.query_row("SELECT COUNT(*) FROM workflows", [], |r| r.get(0))?;
                ensure!(
                    count < MAX_WORKFLOWS,
                    "Workflow limit reached. Forget unused examples first."
                );
                tx.execute("INSERT INTO workflows(id) VALUES(?1)", [&key])?;
            }
            let prior: Option<(String, String)> = tx
                .query_row(
                    "SELECT outcome,steps FROM observations WHERE workflow=?1 AND run=?2",
                    params![key, run],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((old_outcome, old_steps)) = prior {
                ensure!(
                    old_outcome == outcome.label() && old_steps == steps,
                    "That run ID already has different evidence. Inspect and forget it before replacement."
                );
            } else {
                let count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM observations WHERE workflow=?1",
                    [&key],
                    |r| r.get(0),
                )?;
                ensure!(
                    count < MAX_RUNS,
                    "Evidence limit reached for this workflow."
                );
                tx.execute(
                    "INSERT INTO observations(workflow,run,outcome,steps) VALUES(?1,?2,?3,?4)",
                    params![key, run, outcome.label(), steps],
                )?;
                update_revision(&tx, &key)?;
            }
            let value = inspect(&tx, &key)?;
            tx.commit()?;
            Ok(value)
        }
        Request::Evaluate {
            workflow,
            revision,
            positive,
            negative,
            ..
        } => {
            let key = identifier(&workflow, 48)?;
            let cases = Cases {
                positive: normalize_steps(positive, Outcome::Success)?,
                negative: normalize_steps(negative, Outcome::Success)?,
            };
            ensure!(
                cases.positive != cases.negative,
                "Use distinct positive and negative fixtures."
            );
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (actual, reviewed) = current(&tx, &key)?;
            if actual != revision {
                return Err(crate::settings_store::Stale.into());
            }
            ensure!(
                !reviewed || evaluated(&tx, &key, &actual)?.is_none(),
                "Roll back the review before replacing its fixtures."
            );
            let evidence = scan(&tx, &key)?;
            ensure!(
                derive(&evidence).0 == "ready",
                "There is no stable proposal to evaluate."
            );
            ensure!(
                evidence
                    .iter()
                    .all(|row| row.steps != cases.positive && row.steps != cases.negative),
                "Use held-out fixtures, not an already recorded observation."
            );
            // A new fixture run invalidates an earlier result, even for the
            // same observations. A stale tab cannot review different tests.
            update_revision(&tx, &key)?;
            let (new_revision, _) = current(&tx, &key)?;
            tx.execute(
                "INSERT OR REPLACE INTO evaluations(workflow,revision,cases) VALUES(?1,?2,?3)",
                params![key, new_revision, serde_json::to_string(&cases)?],
            )?;
            let value = inspect(&tx, &key)?;
            tx.commit()?;
            Ok(value)
        }
        Request::Review {
            workflow, revision, ..
        } => {
            let key = identifier(&workflow, 48)?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if current(&tx, &key)?.0 != revision {
                return Err(crate::settings_store::Stale.into());
            }
            let (state, proposal) = derive(&scan(&tx, &key)?);
            ensure!(
                state == "ready",
                "The workflow does not have a stable draft."
            );
            let cases = evaluated(&tx, &key, &revision)?
                .context("Evaluate a positive and a negative fixture first.")?;
            ensure!(
                matching_cases(&proposal, &cases) == (true, true),
                "Both offline fixtures must pass before review."
            );
            tx.execute("UPDATE workflows SET reviewed=1 WHERE id=?1", [&key])?;
            tx.execute(
                "INSERT OR IGNORE INTO reviewed_versions(workflow,revision,steps,evaluated)
                VALUES(?1,?2,?3,?4)",
                params![
                    key,
                    revision,
                    serde_json::to_string(&proposal)?,
                    serde_json::to_string(&cases)?
                ],
            )?;
            tx.execute(
                "DELETE FROM reviewed_versions WHERE workflow=?1 AND revision IN (
                SELECT revision FROM reviewed_versions WHERE workflow=?1
                ORDER BY reviewed_at DESC,rowid DESC LIMIT -1 OFFSET ?2)",
                params![key, MAX_VERSIONS],
            )?;
            tx.execute("DELETE FROM review_reference WHERE workflow=?1", [&key])?;
            let value = inspect(&tx, &key)?;
            tx.commit()?;
            Ok(value)
        }
        Request::Rollback {
            workflow,
            revision,
            version,
            ..
        } => {
            let key = identifier(&workflow, 48)?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if current(&tx, &key)?.0 != revision {
                return Err(crate::settings_store::Stale.into());
            }
            ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM reviewed_versions WHERE workflow=?1 AND revision=?2)",
                params![key,version], |r| r.get::<_,bool>(0))?, "That reviewed version is unavailable.");
            // Restoring a candidate is for comparison only. Never reinstate
            // an older approval, erase contradictory runs, or enable a skill.
            update_revision(&tx, &key)?;
            tx.execute("DELETE FROM evaluations WHERE workflow=?1", [&key])?;
            tx.execute(
                "INSERT OR REPLACE INTO review_reference(workflow,revision) VALUES(?1,?2)",
                params![key, version],
            )?;
            let value = inspect(&tx, &key)?;
            tx.commit()?;
            Ok(value)
        }
        Request::Forget {
            workflow,
            run,
            revision,
            ..
        } => {
            let key = identifier(&workflow, 48)?;
            let run = identifier(&run, 96)?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if current(&tx, &key)?.0 != revision {
                return Err(crate::settings_store::Stale.into());
            }
            ensure!(
                tx.execute(
                    "DELETE FROM observations WHERE workflow=?1 AND run=?2",
                    params![key, run]
                )? == 1,
                "Unknown run."
            );
            let value = if tx.execute(
                "DELETE FROM workflows WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM observations WHERE workflow=?1)",
                [&key],
            )? == 1 {
                json!({"workflow":key,"deleted":true})
            } else {
                update_revision(&tx, &key)?;
                inspect(&tx, &key)?
            };
            tx.commit()?;
            Ok(value)
        }
    }
}

pub(super) fn dispatch(config: &Path, body: Value) -> Result<Value> {
    let req: Request =
        serde_json::from_value(body).context("Invalid workflow learning request.")?;
    let (_, settings) = crate::settings_store::snapshot(config)?;
    ensure!(
        settings.profiles.contains_key(req.name()),
        "Choose a saved profile."
    );
    let create = matches!(&req, Request::Observe { .. });
    let Some(mut db) = private_sql::open(config, req.name(), STORE, create)? else {
        if matches!(req, Request::List { .. }) {
            return Ok(json!({"workflows":[]}));
        }
        bail!("Unknown workflow.");
    };
    operation(&mut db, req)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, steps: &[&str]) -> Observation {
        Observation {
            run: id.into(),
            outcome: "success".into(),
            steps: steps.iter().map(|s| (*s).to_owned()).collect(),
            recorded_at: 0,
        }
    }

    fn input(db: &mut Connection, body: Value) -> Result<Value> {
        operation(db, serde_json::from_value(body)?)
    }

    #[test]
    fn derives_the_same_invariant_chain_regardless_of_example_order() {
        let mut runs = vec![
            run(
                "one",
                &["Read the report", "Count pending items", "Check cover text"],
            ),
            run(
                "two",
                &[
                    "Open the approved folder",
                    "Read the report",
                    "Count pending items",
                ],
            ),
            run("three", &["Read the report", "Count pending items"]),
        ];
        let expected = (
            "ready",
            vec![
                "Read the report".to_owned(),
                "Count pending items".to_owned(),
            ],
        );
        assert_eq!(derive(&runs), expected);
        runs.reverse();
        assert_eq!(derive(&runs), expected);
    }

    #[test]
    fn refuses_ambiguous_order_or_unrepresentative_shared_steps() {
        assert_eq!(
            derive(&[
                run("a", &["A", "B", "C"]),
                run("b", &["B", "A", "C"]),
                run("c", &["A", "B", "C"]),
            ])
            .0,
            "inconsistent"
        );
        assert_eq!(
            derive(&[
                run("a", &["U", "V", "A", "B"]),
                run("b", &["W", "X", "A", "B"]),
                run("c", &["Y", "Z", "A", "B"]),
            ])
            .0,
            "inconsistent"
        );
    }

    #[test]
    fn persists_deduplicated_feedback_and_invalidates_reviews_on_counterexamples() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let file = fixture.path().join("skills.sqlite");
        let mut db = Connection::open(&file)?;
        let example = |run: &str| {
            json!({"name":"personal","action":"observe","workflow":"daily_report",
            "run":run,"outcome":"success","steps":["Read the report","Count pending items"]})
        };
        let first = input(&mut db, example("RUN-1"))?;
        assert_eq!(first["state"], "insufficient");
        let duplicate = input(&mut db, example("run-1"))?;
        assert_eq!(duplicate, first);
        assert_eq!(duplicate["observations"].as_array().unwrap().len(), 1);
        input(&mut db, example("run-2"))?;
        let draft = input(&mut db, example("run-3"))?;
        assert_eq!(draft["state"], "ready");
        assert_eq!(draft["reviewed"], false);
        let review = |revision: &Value| {
            json!({"name":"personal","action":"review","workflow":"daily_report",
            "revision":revision})
        };
        assert!(input(&mut db, review(&draft["revision"])).is_err());
        let cases = |revision: &Value, negative: &[&str]| {
            json!({
                "name":"personal","action":"evaluate","workflow":"daily_report","revision":revision,
                "positive":["Read the report","Count pending items","Add heading"],"negative":negative
            })
        };
        let failed = input(
            &mut db,
            cases(
                &draft["revision"],
                &["Scan cover", "Read the report", "Count pending items"],
            ),
        )?;
        assert_eq!(failed["evaluation"]["negative_ok"], false);
        assert!(input(&mut db, review(&failed["revision"])).is_err());
        let checked = input(
            &mut db,
            cases(
                &failed["revision"],
                &["Count pending items", "Read the report"],
            ),
        )?;
        let reviewed = input(&mut db, review(&checked["revision"]))?;
        assert_eq!(reviewed["versions"].as_array().map(Vec::len), Some(1));
        assert_eq!(reviewed["reviewed"], true);
        drop(db);
        let mut db = Connection::open(file)?;
        let persisted = input(
            &mut db,
            json!({"name":"personal","action":"inspect","workflow":"daily_report"}),
        )?;
        assert_eq!(persisted, reviewed);
        let rolled = input(
            &mut db,
            json!({"name":"personal","action":"rollback","workflow":"daily_report",
            "revision":reviewed["revision"],"version":reviewed["revision"]}),
        )?;
        assert_eq!(rolled["reference"], reviewed["revision"]);
        assert_eq!(rolled["reviewed"], false);
        assert!(rolled["evaluation"].is_null());
        assert_eq!(rolled["observations"], reviewed["observations"]);
        assert!(input(&mut db, review(&rolled["revision"])).is_err());
        let negative = input(
            &mut db,
            json!({"name":"personal","action":"observe","workflow":"daily_report",
            "run":"different-case","outcome":"counterexample","steps":[] }),
        )?;
        assert_eq!(negative["state"], "counterexample");
        assert_eq!(negative["reviewed"], false);
        assert!(
            input(&mut db, review(&draft["revision"]))
                .unwrap_err()
                .is::<crate::settings_store::Stale>()
        );
        assert!(input(&mut db, review(&negative["revision"])).is_err());
        let forgotten = input(
            &mut db,
            json!({"name":"personal","action":"forget","workflow":"daily_report",
            "run":"different-case","revision":negative["revision"] }),
        )?;
        assert_eq!(forgotten["state"], "ready");
        assert_eq!(forgotten["reviewed"], false);
        assert_ne!(forgotten["revision"], draft["revision"]);
        Ok(())
    }

    #[test]
    fn rejects_unrecognized_authority_fields_before_store_access() {
        assert!(
            serde_json::from_value::<Request>(json!({"name":"personal","action":"review",
            "workflow":"daily_report","revision":"old","enable_skill":true}))
            .is_err()
        );
    }
}
