mod cli;
mod learning;
mod storage;

use anyhow::{Context, Result, ensure};
pub(crate) use cli::run;
use learning::Learning;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use storage::Store;

const DAY: u64 = 86_400;
const MAX_ENTRIES: usize = 2048;

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
struct Scope {
    actor: String,
    conversation: String,
}

fn field(value: &str, max: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value.len() <= max
            && !value
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
        "invalid or oversized text field"
    );
    Ok(())
}

impl Scope {
    fn new(actor: &str, conversation: &str) -> Result<Self> {
        let scope = Self {
            actor: actor.into(),
            conversation: conversation.into(),
        };
        scope.validate()?;
        Ok(scope)
    }
    fn validate(&self) -> Result<()> {
        for value in [&self.actor, &self.conversation] {
            field(value, 384)?;
            ensure!(
                !value.chars().any(char::is_whitespace),
                "invalid scope identifier"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Work,
    Daily,
    Curated,
}

impl Kind {
    fn ttl(self) -> Option<u64> {
        match self {
            Kind::Work => Some(3600),
            Kind::Daily => Some(DAY),
            Kind::Curated => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    id: u64,
    scope: Scope,
    source: String,
    text: String,
    created: u64,
}

impl Note {
    fn validate(&self) -> Result<()> {
        self.scope.validate()?;
        field(&self.source, 192)?;
        field(&self.text, 1600)?;
        ensure!(self.id > 0, "invalid record ID");
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Memory {
    kind: Kind,
    note: Note,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Article {
    key: String,
    version: u32,
    note: Note,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    format: u8,
    profile: String,
    next_id: u64,
    memories: Vec<Memory>,
    knowledge: Vec<Article>,
    learning: Learning,
}

impl Data {
    fn new(profile: &str) -> Self {
        Self {
            format: 1,
            profile: profile.into(),
            next_id: 1,
            memories: Vec::new(),
            knowledge: Vec::new(),
            learning: Learning::default(),
        }
    }
    fn allocate(&mut self) -> Result<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).context("record IDs exhausted")?;
        Ok(id)
    }
    fn validate(&self, profile: &str) -> Result<()> {
        ensure!(
            self.format == 1 && self.profile == profile && self.next_id > 0,
            "state format or profile mismatch"
        );
        let mut ids = BTreeSet::new();
        ensure!(
            self.memories.len() + self.knowledge.len() + self.learning.len() <= MAX_ENTRIES,
            "profile state full"
        );
        for note in self
            .memories
            .iter()
            .map(|m| &m.note)
            .chain(self.knowledge.iter().map(|a| &a.note))
        {
            note.validate()?;
            ensure!(ids.insert(note.id), "duplicate record ID");
        }
        let mut versions = BTreeMap::new();
        for article in &self.knowledge {
            field(&article.key, 96)?;
            let version = versions
                .entry((
                    &article.note.scope.actor,
                    &article.note.scope.conversation,
                    &article.key,
                ))
                .or_insert(0u32);
            *version += 1;
            ensure!(article.version == *version, "invalid knowledge version");
        }
        self.learning.validate(&mut ids)?;
        ensure!(
            ids.last().is_none_or(|id| *id < self.next_id),
            "invalid next ID"
        );
        Ok(())
    }
    fn prune(&mut self, now: u64) -> bool {
        let len = self.memories.len();
        self.memories.retain(|m| {
            m.kind
                .ttl()
                .is_none_or(|ttl| now.saturating_sub(m.note.created) < ttl)
        });
        self.memories.len() != len
    }
    fn put(
        &mut self,
        scope: Scope,
        target: Target,
        source: String,
        text: String,
        now: u64,
    ) -> Result<u64> {
        let id = self.allocate()?;
        let note = Note {
            id,
            scope,
            source,
            text,
            created: now,
        };
        note.validate()?;
        match target {
            Target::Memory(kind) => self.memories.push(Memory { kind, note }),
            Target::Knowledge(key) => {
                field(&key, 96)?;
                let version = self
                    .knowledge
                    .iter()
                    .rev()
                    .find(|a| a.key == key && a.note.scope == note.scope)
                    .map_or(1, |a| a.version + 1);
                self.knowledge.push(Article { key, version, note });
            }
        }
        Ok(id)
    }
    fn lookup(&self, scope: &Scope, mode: Lookup, query: &str) -> Result<Option<String>> {
        field(query, 512)?;
        if matches!(mode, Lookup::Learned) {
            return Ok(self.learning.answer(scope, query).map(str::to_owned));
        }
        // Index only the current revisions in this audience. Provenance remains attached to hits.
        let mut postings: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        let mut documents = BTreeMap::new();
        let mut index = |note: &Note, title: &str| {
            for term in terms(&format!("{title} {}", note.text)) {
                postings.entry(term).or_default().insert(note.id);
            }
            documents.insert(
                note.id,
                format!("[{} | {}{}] {}", note.id, note.source, title, note.text),
            );
        };
        match mode {
            Lookup::Knowledge => {
                let mut seen = BTreeSet::new();
                for article in self
                    .knowledge
                    .iter()
                    .rev()
                    .filter(|a| &a.note.scope == scope)
                {
                    if seen.insert(&article.key) {
                        index(
                            &article.note,
                            &format!(" | {} v{}", article.key, article.version),
                        );
                    }
                }
            }
            Lookup::Memory => {
                for m in self.memories.iter().filter(|m| &m.note.scope == scope) {
                    index(&m.note, "");
                }
            }
            Lookup::Learned => unreachable!(),
        }
        let words = terms(query);
        ensure!(!words.is_empty(), "search needs a word");
        let mut hits: Option<BTreeSet<u64>> = None;
        for word in words {
            let Some(posting) = postings.get(&word) else {
                return Ok(None);
            };
            hits = Some(match hits {
                None => posting.clone(),
                Some(prior) => prior.intersection(posting).copied().collect(),
            });
        }
        let mut output = String::new();
        for id in hits.unwrap_or_default().iter().rev().take(5) {
            let hit = &documents[id];
            if output.len() + hit.len() + 1 > 3000 {
                break;
            }
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(hit);
        }
        Ok((!output.is_empty()).then_some(output))
    }
}

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

enum Target {
    Memory(Kind),
    Knowledge(String),
}
pub(crate) enum Lookup {
    Memory,
    Knowledge,
    Learned,
}

pub(crate) fn chat_lookup(
    config_path: &Path,
    profile: &str,
    actor: &str,
    conversation: &str,
    mode: Lookup,
    query: &str,
) -> Result<Option<String>> {
    let scope = Scope::new(actor, conversation)?;
    let store = Store::open(config_path, profile)?;
    let data = store.load(storage::now()?)?;
    data.lookup(&scope, mode, query)
}

#[cfg(test)]
pub(crate) fn fixture_note(config: &Path, profile: &str) -> Result<()> {
    let store = Store::open(config, profile)?;
    let now = storage::now()?;
    let mut data = store.load(now)?;
    data.put(
        Scope::new("telegram:10", "telegram:10")?,
        Target::Memory(Kind::Curated),
        "fixture".into(),
        "fixture note".into(),
        now,
    )?;
    store.save(&data)
}

const TERMINAL_ACTOR: &str = "local-owner";
const TERMINAL_CONVERSATION: &str = "terminal";

pub(crate) fn terminal_remember(settings: &Path, profile: &str, text: &str) -> Result<u64> {
    let scope = Scope::new(TERMINAL_ACTOR, TERMINAL_CONVERSATION)?;
    let store = Store::open(settings, profile)?;
    let now = storage::now()?;
    let mut data = store.load(now)?;
    let id = data.put(
        scope,
        Target::Memory(Kind::Curated),
        "terminal".into(),
        text.into(),
        now,
    )?;
    store.save(&data)?;
    Ok(id)
}

pub(crate) fn terminal_references(settings: &Path, profile: &str) -> Result<Vec<(String, String)>> {
    let scope = Scope::new(TERMINAL_ACTOR, TERMINAL_CONVERSATION)?;
    let Some(store) = Store::existing(settings, profile)? else {
        return Ok(Vec::new());
    };
    let data = store.load(storage::now()?)?;
    let mut references = Vec::new();
    for memory in data.memories.into_iter().filter(|m| m.note.scope == scope) {
        references.push((format!("memory #{}", memory.note.id), memory.note.text));
    }
    let mut seen = BTreeSet::new();
    for article in data
        .knowledge
        .into_iter()
        .rev()
        .filter(|a| a.note.scope == scope)
    {
        if seen.insert(article.key) {
            references.push((
                format!("knowledge #{} v{}", article.note.id, article.version),
                article.note.text,
            ));
        }
    }
    Ok(references)
}

#[derive(Serialize)]
pub(crate) struct OwnerRecord {
    id: u64,
    kind: &'static str,
    key: Option<String>,
    version: Option<u32>,
    text: String,
}

#[derive(Serialize)]
pub(crate) struct OwnerPage {
    records: Vec<OwnerRecord>,
    page: usize,
    page_size: usize,
    total: usize,
}
pub(crate) fn owner_records(
    settings: &Path,
    profile: &str,
    page: u64,
    kind: &str,
    query: &str,
) -> Result<OwnerPage> {
    const PAGE_SIZE: usize = 10;
    ensure!(
        (1..=(MAX_ENTRIES as u64)).contains(&page),
        "Invalid reference page."
    );
    ensure!(
        matches!(kind, "" | "work" | "daily" | "curated" | "knowledge"),
        "Unknown reference filter."
    );
    ensure!(query.len() <= 256, "Search is too long.");
    let empty = OwnerPage {
        records: Vec::new(),
        page: 1,
        page_size: PAGE_SIZE,
        total: 0,
    };
    let scope = Scope::new(TERMINAL_ACTOR, TERMINAL_CONVERSATION)?;
    let Some(store) = Store::existing(settings, profile)? else {
        return Ok(empty);
    };
    let data = store.load(storage::now()?)?;
    let mut records: Vec<_> = data
        .memories
        .into_iter()
        .filter(|m| m.note.scope == scope)
        .map(|m| {
            let kind = match m.kind {
                Kind::Work => "work",
                Kind::Daily => "daily",
                Kind::Curated => "curated",
            };
            OwnerRecord {
                id: m.note.id,
                kind,
                key: None,
                version: None,
                text: m.note.text,
            }
        })
        .collect();
    let mut seen = BTreeSet::new();
    for a in data
        .knowledge
        .into_iter()
        .rev()
        .filter(|a| a.note.scope == scope)
    {
        if seen.insert(a.key.clone()) {
            records.push(OwnerRecord {
                id: a.note.id,
                kind: "knowledge",
                key: Some(a.key),
                version: Some(a.version),
                text: a.note.text,
            });
        }
    }
    records.sort_unstable_by_key(|r| std::cmp::Reverse(r.id));
    let query = query.trim().to_lowercase();
    records.retain(|r| {
        (kind.is_empty() || kind == r.kind)
            && (query.is_empty()
                || r.text.to_lowercase().contains(&query)
                || r.key
                    .as_ref()
                    .is_some_and(|k| k.to_lowercase().contains(&query)))
    });
    let total = records.len();
    let page = (page as usize).min(total.div_ceil(PAGE_SIZE).max(1));
    let records = records
        .into_iter()
        .skip((page - 1) * PAGE_SIZE)
        .take(PAGE_SIZE)
        .collect();
    Ok(OwnerPage {
        records,
        page,
        page_size: PAGE_SIZE,
        total,
    })
}

pub(crate) fn put_owner_record(
    settings: &Path,
    profile: &str,
    kind: &str,
    key: Option<&str>,
    text: &str,
) -> Result<u64> {
    let scope = Scope::new(TERMINAL_ACTOR, TERMINAL_CONVERSATION)?;
    field(text, 1600)?;
    let target = match kind {
        "work" => Target::Memory(Kind::Work),
        "daily" => Target::Memory(Kind::Daily),
        "curated" => Target::Memory(Kind::Curated),
        "knowledge" => {
            let key = key.context("Enter a knowledge key.")?;
            ensure!(
                !key.is_empty()
                    && key.len() <= 96
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
                "Use up to 96 letters, digits, dots, dashes or underscores for the knowledge key."
            );
            Target::Knowledge(key.into())
        }
        _ => anyhow::bail!("Unknown reference type."),
    };
    let store = Store::open(settings, profile)?;
    let now = storage::now()?;
    let mut data = store.load(now)?;
    let id = data.put(scope, target, "portal".into(), text.into(), now)?;
    store.save(&data)?;
    Ok(id)
}
