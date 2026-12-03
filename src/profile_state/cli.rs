use super::{
    Kind, Lookup, Scope, Target, chat_lookup, field,
    learning::{Pair, Role},
    storage::{Store, now},
};
use anyhow::{Context, Result, bail, ensure};
use lauren::config::Config;
use std::{
    ffi::OsString,
    io::{self, Read},
    path::PathBuf,
};

const USAGE: &str = "lauren state PROFILE [--config FILE] COMMAND [arguments]. See docs/ARCHITECTURE.md#state-and-approvals for scope and input formats.";
const COMMANDS: &str = "Commands: put work|daily|curated ACTOR CONVERSATION SOURCE, knowledge-put KEY ACTOR CONVERSATION SOURCE, find memory|knowledge|learned ACTOR CONVERSATION QUERY, approve-example|test-case ACTOR CONVERSATION SOURCE, retire RECORD_ID, propose EXAMPLE_ID, evaluate|promote|rollback PROPOSAL_ID, inspect ID, forget ID, prune, backup|restore FILE";

fn stdin_text(limit: usize) -> Result<String> {
    let mut contents = String::new();
    io::stdin()
        .take(limit as u64 + 1)
        .read_to_string(&mut contents)?;
    ensure!(contents.len() <= limit, "input too large");
    Ok(contents.trim_end_matches(['\n', '\r']).to_owned())
}
fn id(raw: &str) -> Result<u64> {
    raw.parse()
        .ok()
        .filter(|id| *id > 0)
        .context("positive record ID required")
}

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<()> {
    let args = args
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("invalid command argument"))
        })
        .collect::<Result<Vec<_>>>()?;
    if args.as_slice() == ["--help"] || args.is_empty() {
        println!("{USAGE}\n{COMMANDS}");
        return Ok(());
    }
    let (profile, rest) = args.split_first().context(USAGE)?;
    let (path, rest) = match rest {
        [flag, path, rest @ ..] if flag == "--config" => (PathBuf::from(path), rest),
        _ => (crate::bootstrap::default_settings(), rest),
    };
    let config = Config::load(&path)?;
    ensure!(config.profiles.contains_key(profile), "unknown profile");
    let args: Vec<_> = rest.iter().map(String::as_str).collect();
    if let ["find", mode, actor, conversation, query] = args.as_slice() {
        let mode = match *mode {
            "memory" => Lookup::Memory,
            "knowledge" => Lookup::Knowledge,
            "learned" => Lookup::Learned,
            _ => bail!("unknown lookup type"),
        };
        let answer = chat_lookup(&path, profile, actor, conversation, mode, query)?;
        println!("{}", serde_json::to_string(&answer)?);
        return Ok(());
    }
    // Collect piped input before taking the profile lock.
    let mut note = None;
    let mut pair = None;
    match args.as_slice() {
        ["put" | "knowledge-put", _, _, _, _] => {
            let text = stdin_text(1602)?;
            field(&text, 1600)?;
            note = Some(text);
        }
        ["approve-example" | "test-case", _, _, _] => {
            pair = Some(
                serde_json::from_str::<Pair>(&stdin_text(8192)?)
                    .map_err(|_| anyhow::anyhow!("expected JSON question and answer"))?,
            );
        }
        _ => {}
    }

    let store = Store::open(&path, profile)?;
    let now = now()?;
    match args.as_slice() {
        ["restore", file] => return store.restore(file.as_ref(), now),
        ["backup", file] => return store.backup(file.as_ref(), now),
        _ => {}
    }
    let mut data = store.load(now)?;
    let output = match args.as_slice() {
        [
            op @ ("put" | "knowledge-put"),
            label,
            actor,
            conversation,
            source,
        ] => {
            let target = if *op == "put" {
                Target::Memory(match *label {
                    "work" => Kind::Work,
                    "daily" => Kind::Daily,
                    "curated" => Kind::Curated,
                    _ => bail!("expected work, daily or curated"),
                })
            } else {
                Target::Knowledge((*label).into())
            };
            let id = data.put(
                Scope::new(actor, conversation)?,
                target,
                (*source).into(),
                note.context("missing input")?,
                now,
            )?;
            id.to_string()
        }
        [
            cmd @ ("approve-example" | "test-case"),
            actor,
            conversation,
            source,
        ] => {
            let id = data.allocate()?;
            data.learning.record(
                id,
                Scope::new(actor, conversation)?,
                (*source).into(),
                pair.context("missing example")?,
                if *cmd == "test-case" {
                    Role::Fixture
                } else {
                    Role::Example
                },
                now,
            )?;
            id.to_string()
        }
        ["forget", raw] => {
            let id = id(raw)?;
            let index = data
                .memories
                .iter()
                .position(|memory| memory.note.id == id)
                .context("unknown memory record")?;
            data.memories.remove(index);
            format!("Forgot {raw}")
        }
        ["retire", raw] => {
            data.learning.retire(id(raw)?)?;
            format!("Retired {raw}")
        }
        ["propose", example] => {
            let proposal = data.allocate()?;
            data.learning.propose(proposal, id(example)?)?;
            proposal.to_string()
        }
        ["evaluate", p] => serde_json::to_string(data.learning.evaluate(id(p)?)?)?,
        ["promote", p] => {
            data.learning.promote(id(p)?)?;
            format!("Promoted {p}")
        }
        ["rollback", p] => {
            data.learning.rollback(id(p)?)?;
            format!("Rolled back {p}")
        }
        ["inspect", raw] => {
            let id = id(raw)?;
            let record = if let Some(memory) = data.memories.iter().find(|m| m.note.id == id) {
                serde_json::to_value(memory)?
            } else if let Some(article) = data.knowledge.iter().find(|a| a.note.id == id) {
                serde_json::to_value(article)?
            } else {
                data.learning.inspect(id).context("unknown record")?
            };
            println!("{}", serde_json::to_string(&record)?);
            return Ok(());
        }
        ["prune"] => return Ok(()),
        _ => bail!("{USAGE}\n{COMMANDS}"),
    };
    store.save(&data)?;
    println!("{output}");
    Ok(())
}
