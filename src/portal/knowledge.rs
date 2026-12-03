//! Explicit, profile-scoped Markdown indexing and lexical RAG.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior::Immediate, params};
use rustix::fs::{Dir, Mode, OFlags, open, openat};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    os::{fd::AsFd, unix::fs::MetadataExt},
    path::Path,
};

use super::{knowledge_models as local_model, private_sql};
use rusqlite::OptionalExtension;
const NAMESPACE: &str = "knowledge-v1";
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_FILE: usize = 256 * 1024;
const MAX_CHUNKS: usize = 40_000;
const MAX_ENTRIES: usize = 8192;
const CHUNK_BYTES: usize = 1000;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Debug, PartialEq, Serialize)]
pub(super) struct Hit {
    pub source: String,
    pub start_line: i64,
    pub end_line: i64,
    pub excerpt: String,
}

fn walk(dir: &impl AsFd, prefix: &str, depth: usize, corpus: &mut Corpus) -> Result<()> {
    let uid = rustix::process::geteuid().as_raw();
    let mut names = Vec::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        corpus.remaining = corpus
            .remaining
            .checked_sub(1)
            .context("Corpus has more than 8192 entries.")?;
        if !name.starts_with('.') && !name.chars().any(char::is_control) {
            names.push(name.to_owned());
        }
    }
    names.sort_unstable();
    for name in names {
        let source = format!("{prefix}{name}");
        if let Ok(child) = openat(dir, name.as_str(), DIRECTORY, Mode::empty()) {
            let meta = File::from(child.try_clone()?).metadata()?;
            if depth > 0 && meta.uid() == uid && meta.mode() & 0o022 == 0 {
                walk(&child, &format!("{source}/"), depth - 1, corpus)?;
            }
            continue;
        }
        if !matches!(
            Path::new(&name).extension().and_then(|e| e.to_str()),
            Some("md" | "markdown")
        ) {
            continue;
        }
        let Ok(fd) = openat(
            dir,
            name.as_str(),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) else {
            continue;
        };
        let file = File::from(fd);
        let m = file.metadata()?;
        if !m.is_file() || m.uid() != uid || m.nlink() != 1 || m.mode() & 0o022 != 0 {
            continue;
        }
        ensure!(
            m.len() <= MAX_FILE as u64,
            "A Markdown document exceeds 256 KiB."
        );
        let cap = corpus.bytes.min(MAX_FILE);
        let mut bytes = Vec::new();
        file.take(cap as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= cap,
            "Corpus read limit exceeded (32 MiB total, 256 KiB per file)."
        );
        corpus.bytes -= bytes.len();
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        {
            continue;
        }
        corpus.documents += 1;
        corpus.add(&source, &text)?;
    }
    Ok(())
}

struct Corpus {
    bytes: usize,
    remaining: usize,
    documents: usize,
    chunks: Vec<Hit>,
}

impl Corpus {
    fn add(&mut self, source: &str, text: &str) -> Result<()> {
        let mut chunk = String::new();
        let mut start = 1;
        let mut end = 1;
        for (i, line) in text.lines().enumerate() {
            let line_number = i + 1;
            let mut tail = line;
            loop {
                if chunk.is_empty() {
                    start = line_number
                }
                let capacity = CHUNK_BYTES - chunk.len();
                let split = tail.floor_char_boundary(capacity.min(tail.len()));
                if split == tail.len() {
                    chunk.push_str(tail);
                    end = line_number;
                    if chunk.len() < CHUNK_BYTES {
                        chunk.push('\n');
                    } else {
                        self.push(source, start, end, &mut chunk)?;
                    }
                    break;
                }
                if split > 0 {
                    chunk.push_str(&tail[..split]);
                    tail = &tail[split..];
                    end = line_number;
                }
                self.push(source, start, end, &mut chunk)?;
            }
        }
        self.push(source, start, end, &mut chunk)
    }

    fn push(&mut self, source: &str, start: usize, end: usize, chunk: &mut String) -> Result<()> {
        let text = std::mem::take(chunk);
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        ensure!(
            self.chunks.len() < MAX_CHUNKS,
            "Corpus has too many chunks."
        );
        self.chunks.push(Hit {
            source: source.to_string(),
            start_line: start as i64,
            end_line: end as i64,
            excerpt: text.to_string(),
        });
        Ok(())
    }
}

fn scan(config: &Path, profile: &str) -> Result<Corpus> {
    ensure!(
        config.file_name().is_some_and(|name| name == "lauren.toml"),
        "Knowledge folders are available with the standard lauren.toml configuration."
    );
    let mut corpus = Corpus {
        bytes: MAX_BYTES,
        remaining: MAX_ENTRIES,
        documents: 0,
        chunks: Vec::new(),
    };
    let mut directory = open(
        config
            .parent()
            .context("Missing configuration directory.")?,
        DIRECTORY,
        Mode::empty(),
    )?;
    for component in ["profiles", profile, "knowledge"] {
        match openat(&directory, component, DIRECTORY, Mode::empty()) {
            Ok(dir) => {
                let m = File::from(dir.try_clone()?).metadata()?;
                ensure!(
                    m.uid() == rustix::process::geteuid().as_raw() && m.mode() & 0o077 == 0,
                    "Knowledge folder must be private."
                );
                directory = dir;
            }
            Err(rustix::io::Errno::NOENT) => return Ok(corpus),
            Err(_) => anyhow::bail!("Cannot open private knowledge folder."),
        }
    }
    walk(&directory, "", 5, &mut corpus)?;
    Ok(corpus)
}

fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS chunks USING fts5(
            excerpt, source UNINDEXED, start_line UNINDEXED, end_line UNINDEXED, tokenize='unicode61'
         );
         CREATE TABLE IF NOT EXISTS stat(id INTEGER PRIMARY KEY CHECK(id=1), documents INTEGER NOT NULL,
           chunks INTEGER NOT NULL, indexed_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY CHECK(id=1), models TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS vectors(chunk_id INTEGER PRIMARY KEY, model TEXT NOT NULL, embedding BLOB NOT NULL);",
    )?;
    Ok(())
}

fn lexical(db: &Connection, query: &str) -> Result<Vec<Hit>> {
    let q = crate::local_context::terms(query)
        .take(16)
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare(
        "SELECT source,start_line,end_line,excerpt FROM chunks WHERE chunks MATCH ?1
         ORDER BY bm25(chunks), source, start_line LIMIT 4",
    )?;
    Ok(stmt
        .query_map([q], |row| {
            Ok(Hit {
                source: row.get(0)?,
                start_line: row.get(1)?,
                end_line: row.get(2)?,
                excerpt: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn model_options(db: &Connection) -> Result<local_model::Options> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='settings' AND type='table')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(local_model::Options::default());
    }
    let value: Option<String> = db
        .query_row("SELECT models FROM settings WHERE id=1", [], |r| r.get(0))
        .optional()?;
    value
        .map(|plain| serde_json::from_str(&plain).context("Invalid stored local model settings."))
        .unwrap_or_else(|| Ok(local_model::Options::default()))
}

fn semantic(db: &Connection, model: &local_model::Model, query: &str) -> Result<Vec<Hit>> {
    let mut statement = db.prepare(
        "SELECT c.source,c.start_line,c.end_line,c.excerpt,v.embedding
         FROM vectors v JOIN chunks c ON c.rowid=v.chunk_id
         WHERE v.model=?1 ORDER BY v.chunk_id LIMIT 128",
    )?;
    let items = statement
        .query_map([model.identity()], |row| {
            Ok((
                Hit {
                    source: row.get(0)?,
                    start_line: row.get(1)?,
                    end_line: row.get(2)?,
                    excerpt: row.get(3)?,
                },
                row.get::<_, Vec<u8>>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let getting =
        tokio::runtime::Handle::current().block_on(local_model::embed(model, &[query]))?;
    let needle = &getting[0];
    let mut scored = items
        .into_iter()
        .filter_map(|(hit, vector)| {
            // Reject marginal matches. Scores are advisory because model scales differ.
            local_model::cosine(&vector, needle)
                .filter(|score| *score >= 0.25)
                .map(|score| (hit, score))
        })
        .collect::<Vec<_>>();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(scored.into_iter().take(4).map(|(hit, _)| hit).collect())
}

#[derive(Default)]
struct Selection {
    hits: Vec<Hit>,
    semantic_hits: bool,
    reranked: bool,
}

// This is called only in the portal's blocking database worker, not an async worker.
fn retrieve(db: &Connection, query: &str, options: &local_model::Options) -> Result<Selection> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Selection::default());
    }
    let query = &query[..query.floor_char_boundary(512.min(query.len()))];
    let mut keyword = lexical(db, query)?.into_iter();
    let semantic = options
        .embedding
        .as_ref()
        .and_then(|model| semantic(db, model, query).ok())
        .unwrap_or_default();
    let semantic_hits = !semantic.is_empty();
    let mut semantic = semantic.into_iter();
    let mut hits = Vec::new();
    for _ in 0..4 {
        for candidate in [keyword.next(), semantic.next()].into_iter().flatten() {
            if !hits.contains(&candidate) {
                hits.push(candidate);
            }
        }
    }
    let mut reranked = false;
    if let Some(model) = &options.reranker
        && hits.len() >= 2
    {
        let documents = hits.iter().map(|h| h.excerpt.as_str()).collect::<Vec<_>>();
        if let Ok(order) = tokio::runtime::Handle::current()
            .block_on(local_model::rerank(model, query, &documents))
        {
            let mut slots = hits.drain(..).map(Some).collect::<Vec<_>>();
            hits = order.into_iter().filter_map(|i| slots[i].take()).collect();
            reranked = true;
        }
    }
    hits.truncate(4);
    Ok(Selection {
        hits,
        semantic_hits,
        reranked,
    })
}

pub(super) fn search(config: &Path, profile: &str, query: &str) -> Result<Vec<Hit>> {
    let Some(db) = private_sql::open(config, profile, NAMESPACE, false)? else {
        return Ok(Vec::new());
    };
    let options = model_options(&db)?;
    let has_index = db.query_row("SELECT EXISTS(SELECT 1 FROM stat WHERE id=1)", [], |r| {
        r.get::<_, bool>(0)
    })?;
    if has_index {
        Ok(retrieve(&db, query, &options)?.hits)
    } else {
        Ok(Vec::new())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    name: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    rebuild: bool,
    #[serde(default)]
    models: Option<local_model::Options>,
}

pub(super) fn dispatch(config: &Path, request: Request) -> Result<Value> {
    let (revision, cfg) = crate::settings_store::snapshot(config)?;
    ensure!(
        cfg.profiles.contains_key(&request.name),
        "Choose a saved profile."
    );
    ensure!(request.query.len() <= 512, "Knowledge query is too long.");
    ensure!(
        !(request.rebuild && request.models.is_some()),
        "Save local model settings before rebuilding."
    );
    if (request.rebuild || request.models.is_some()) && request.revision != revision {
        return Err(crate::settings_store::Stale.into());
    }
    if let Some(options) = request.models {
        options.validate()?;
        let mut db = private_sql::open(config, &request.name, NAMESPACE, true)?
            .context("Cannot save local model settings.")?;
        let tx = db.transaction_with_behavior(Immediate)?;
        initialize(&tx)?;
        let prior = model_options(&tx)?;
        if prior.embedding.as_ref().map(local_model::Model::identity)
            != options.embedding.as_ref().map(local_model::Model::identity)
        {
            tx.execute("DELETE FROM vectors", [])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings VALUES(1,?1)",
            [serde_json::to_string(&options)?],
        )?;
        tx.commit()?;
    }
    if request.rebuild {
        let corpus = scan(config, &request.name)?;
        let current = private_sql::open(config, &request.name, NAMESPACE, false)?;
        let before = current
            .as_ref()
            .map(model_options)
            .transpose()?
            .unwrap_or_default();
        let model_id = before.embedding.as_ref().map(local_model::Model::identity);
        let mut vectors = Vec::new();
        if let Some(model) = &before.embedding
            && !corpus.chunks.is_empty()
        {
            ensure!(
                corpus.chunks.len() <= local_model::MAX_VECTORS,
                "Semantic indexing supports up to 128 excerpts. Disable embeddings for larger corpora."
            );
            let documents = corpus
                .chunks
                .iter()
                .map(|entry| entry.excerpt.as_str())
                .collect::<Vec<_>>();
            vectors = tokio::runtime::Handle::current()
                .block_on(local_model::embed(model, &documents))
                .map_err(|_| {
                    anyhow::anyhow!(
                        "The local embedding service failed. The previous index was not replaced."
                    )
                })?;
        }
        let mut db = private_sql::open(config, &request.name, NAMESPACE, true)?
            .context("Cannot create knowledge index.")?;
        let tx = db.transaction_with_behavior(Immediate)?;
        initialize(&tx)?;
        ensure!(
            model_options(&tx)?
                .embedding
                .as_ref()
                .map(local_model::Model::identity)
                == model_id,
            "Embedding settings changed during indexing. Rebuild again."
        );
        tx.execute("DELETE FROM vectors", [])?;
        tx.execute("DELETE FROM chunks", [])?;
        {
            let mut insert_chunk = tx.prepare(
                "INSERT INTO chunks(excerpt,source,start_line,end_line) VALUES(?1,?2,?3,?4)",
            )?;
            for (index, chunk) in corpus.chunks.iter().enumerate() {
                insert_chunk.execute(params![
                    chunk.excerpt,
                    chunk.source,
                    chunk.start_line,
                    chunk.end_line
                ])?;
                if let Some(vector) = vectors.get(index) {
                    let bytes = vector
                        .iter()
                        .flat_map(|value| value.to_le_bytes())
                        .collect::<Vec<_>>();
                    tx.execute(
                        "INSERT INTO vectors VALUES(?1,?2,?3)",
                        params![tx.last_insert_rowid(), model_id, bytes],
                    )?;
                }
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO stat VALUES(1,?1,?2,unixepoch())",
            params![corpus.documents as i64, corpus.chunks.len() as i64],
        )?;
        tx.commit()?;
    }
    let Some(db) = private_sql::open(config, &request.name, NAMESPACE, false)? else {
        return Ok(
            json!({"documents":0,"chunks":0,"last_indexed_at":null,"hits":[],"models":local_model::Options::default(),"semantic_hits":false,"reranked":false}),
        );
    };
    let descriptor = db.query_row(
        "SELECT documents,chunks,indexed_at FROM stat WHERE id=1",
        [],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    );
    let options = model_options(&db)?;
    let (documents, chunks, indexed_at) = descriptor
        .optional()?
        .map_or((0, 0, None), |(d, c, t)| (d, c, Some(t)));
    let found = if indexed_at.is_some() {
        retrieve(&db, &request.query, &options)?
    } else {
        Selection::default()
    };
    Ok(
        json!({"documents":documents,"chunks":chunks,"last_indexed_at":indexed_at,"hits":found.hits,
        "models":options,"semantic_hits":found.semantic_hits,"reranked":found.reranked}),
    )
}
