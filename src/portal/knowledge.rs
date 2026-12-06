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
// New rebuilds use explicit negative rowids sorted by provenance. Legacy
// rebuilds use auto-assigned positive rowids; their order is not guaranteed
// to match provenance. The data itself marks the layout, so switching back
// to an older binary and rebuilding cannot leave a stale schema flag.
const FIRST_SORTED_ROWID: i64 = -(MAX_CHUNKS as i64);
const LEGACY_LEXICAL_SQL: &str = "SELECT source,start_line,end_line,excerpt
    FROM chunks WHERE chunks MATCH ?1
    ORDER BY bm25(chunks), source, start_line, rowid LIMIT 4";
const FAST_LEXICAL_SQL: &str = "WITH top AS MATERIALIZED (
    SELECT rowid AS chunk_id, bm25(chunks) AS score FROM chunks
    WHERE chunks MATCH ?1 ORDER BY score, chunk_id LIMIT 4
) SELECT c.source,c.start_line,c.end_line,c.excerpt
  FROM top CROSS JOIN chunks AS c WHERE c.rowid=top.chunk_id
  ORDER BY top.score,top.chunk_id";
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

// Rust string order and SQLite BINARY order both compare UTF-8 bytes.
// Stable sorting retains the original order of chunks split over one line.
fn sort_for_lexical(chunks: &mut [Hit]) {
    chunks.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then(a.start_line.cmp(&b.start_line))
    });
}

fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS chunks USING fts5(
            excerpt, source UNINDEXED, start_line UNINDEXED, end_line UNINDEXED, tokenize='unicode61'
         );
         CREATE TABLE IF NOT EXISTS stat(id INTEGER PRIMARY KEY CHECK(id=1), documents INTEGER NOT NULL,
           chunks INTEGER NOT NULL, indexed_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY CHECK(id=1), models TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS vectors(chunk_id INTEGER PRIMARY KEY, model TEXT NOT NULL, embedding BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS portal_documents(name TEXT PRIMARY KEY, body TEXT NOT NULL,
             revision TEXT NOT NULL);",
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
    // Keep layout detection and retrieval in one snapshot; a rebuild can
    // replace all chunks between queries on another database connection.
    let snapshot = db.unchecked_transaction()?;
    let sorted: bool = snapshot.query_row(
        "SELECT EXISTS(SELECT rowid FROM chunks WHERE rowid<0)
            AND NOT EXISTS(SELECT rowid FROM chunks WHERE rowid>=0)",
        [],
        |row| row.get(0),
    )?;
    let sql = if sorted {
        FAST_LEXICAL_SQL
    } else {
        LEGACY_LEXICAL_SQL
    };
    let hits = lexical_matches(&snapshot, &q, sql)?;
    snapshot.commit()?;
    Ok(hits)
}

fn lexical_matches(db: &Connection, q: &str, sql: &str) -> Result<Vec<Hit>> {
    let mut stmt = db.prepare(sql)?;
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

/// A member can only search exact, explicitly shared source names. Use the
/// local lexical index directly: the owner's embedding or reranking service
/// will not receive a member query or unshared excerpts.
pub(super) fn search_shared(
    config: &Path,
    profile: &str,
    query: &str,
    sources: &[String],
) -> Result<Vec<Hit>> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let q = crate::local_context::terms(query)
        .take(16)
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let Some(db) = private_sql::open(config, profile, NAMESPACE, false)? else {
        return Ok(Vec::new());
    };
    let mut stmt = db.prepare(
        "SELECT source,start_line,end_line,excerpt FROM chunks
         WHERE chunks MATCH ?1 AND source IN (SELECT value FROM json_each(?2))
         ORDER BY bm25(chunks), source, start_line, rowid LIMIT 4",
    )?;
    let hits = stmt
        .query_map(params![q, serde_json::to_string(sources)?], |row| {
            Ok(Hit {
                source: row.get(0)?,
                start_line: row.get(1)?,
                end_line: row.get(2)?,
                excerpt: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(hits)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Document {
    List,
    Graph {
        page: usize,
    },
    Read {
        title: String,
    },
    Save {
        title: String,
        text: String,
        expected: Option<String>,
    },
    Delete {
        title: String,
        expected: String,
    },
}

// A graph page is deliberately smaller than the corpus and is independent of the
// normal best-four retrieval path. One stored excerpt per source is sufficient
// for a preview and exact-word connecting lines, with no model calls.
const GRAPH_PAGE_SIZE: usize = 24;

fn graph_page(db: &Connection, page: usize, query: &str) -> Result<Value> {
    let words = crate::local_context::terms(query)
        .take(8)
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(" AND ");
    let query = query.trim().to_lowercase();
    let query_filter = if query.is_empty() {
        ""
    } else if words.is_empty() {
        "WHERE instr(lower(source), ?1)>0"
    } else {
        "WHERE instr(lower(source), ?1)>0
         OR source IN (SELECT source FROM chunks WHERE chunks MATCH ?2)"
    };
    let sql = format!(
        "WITH picked AS MATERIALIZED (
           SELECT source, min(rowid) AS chunk_id FROM chunks {query_filter}
           GROUP BY source ORDER BY source COLLATE BINARY LIMIT ?3 OFFSET ?4
         ) SELECT c.source,c.start_line,c.end_line,c.excerpt
         FROM picked CROSS JOIN chunks AS c WHERE c.rowid=picked.chunk_id
         ORDER BY picked.source COLLATE BINARY"
    );
    let mut stmt = db.prepare(&sql)?;
    let mut hits = stmt
        .query_map(
            params![
                query,
                words,
                (GRAPH_PAGE_SIZE + 1) as i64,
                (page * GRAPH_PAGE_SIZE) as i64
            ],
            |row| {
                Ok(Hit {
                    source: row.get(0)?,
                    start_line: row.get(1)?,
                    end_line: row.get(2)?,
                    excerpt: row.get(3)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = hits.len() > GRAPH_PAGE_SIZE;
    hits.truncate(GRAPH_PAGE_SIZE);
    Ok(json!({"sources": hits,"more":more}))
}

fn check_title(title: &str) -> Result<()> {
    ensure!(
        !title.is_empty()
            && title.len() <= 96
            && title.trim() == title
            && !title.starts_with('.')
            && title
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
            && matches!(title.rsplit_once('.'), Some((_, "md" | "markdown" | "txt"))),
        "Use a Markdown or text filename (up to 96 bytes, no folders)."
    );
    Ok(())
}

fn apply_document(db: &Connection, document: Document) -> Result<()> {
    match document {
        Document::Save {
            title,
            text,
            expected,
        } => {
            check_title(&title)?;
            ensure!(
                !text.trim().is_empty()
                    && text.len() <= MAX_FILE
                    && !text
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')),
                "Enter valid Markdown or text (up to 256 KiB)."
            );
            let revision: String =
                db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
            if let Some(expected) = expected {
                ensure!(db.execute("UPDATE portal_documents SET body=?2,revision=?3 WHERE name=?1 AND revision=?4",
                    params![title,text,revision,expected])? == 1, "Document changed. Reopen it before saving.");
            } else {
                let count: i64 =
                    db.query_row("SELECT count(*) FROM portal_documents", [], |r| r.get(0))?;
                ensure!(count < 128, "Profile document limit reached (128).");
                ensure!(
                    db.execute(
                        "INSERT OR IGNORE INTO portal_documents VALUES(?1,?2,?3)",
                        params![title, text, revision]
                    )? == 1,
                    "A document with this filename already exists."
                );
            }
        }
        Document::Delete { title, expected } => {
            check_title(&title)?;
            ensure!(
                db.execute(
                    "DELETE FROM portal_documents WHERE name=?1 AND revision=?2",
                    params![title, expected]
                )? == 1,
                "Document changed. Reopen it before deleting."
            );
        }
        _ => anyhow::bail!("Invalid document change."),
    }
    Ok(())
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
    document: Option<Document>,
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
    let document = match request.document {
        Some(Document::Graph { page }) => {
            ensure!(
                page <= MAX_ENTRIES / GRAPH_PAGE_SIZE
                    && !request.rebuild
                    && request.models.is_none(),
                "Invalid graph page."
            );
            let Some(db) = private_sql::open(config, &request.name, NAMESPACE, false)? else {
                return Ok(json!({"sources":[],"more":false}));
            };
            return graph_page(&db, page, &request.query);
        }
        Some(Document::List) => {
            let Some(db) = private_sql::open(config, &request.name, NAMESPACE, false)? else {
                return Ok(json!({"files":[]}));
            };
            let exists: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='portal_documents')",
                [],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok(json!({"files":[]}));
            }
            let mut stmt = db.prepare("SELECT name FROM portal_documents ORDER BY name")?;
            let names = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            return Ok(json!({"files":names}));
        }
        Some(Document::Read { title }) => {
            check_title(&title)?;
            let db = private_sql::open(config, &request.name, NAMESPACE, false)?
                .context("Document not found.")?;
            let row = db
                .query_row(
                    "SELECT body,revision FROM portal_documents WHERE name=?1",
                    [&title],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
                .context("Document not found.")?;
            return Ok(json!({"title":title,"text":row.0,"revision":row.1}));
        }
        change => change,
    };
    ensure!(
        document.is_none()
            || (request.models.is_none() && !request.rebuild && request.query.is_empty()),
        "Change one document at a time."
    );
    if (request.rebuild || request.models.is_some() || document.is_some())
        && request.revision != revision
    {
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
    if request.rebuild || document.is_some() {
        let mut corpus = scan(config, &request.name)?;
        let mut db = private_sql::open(config, &request.name, NAMESPACE, true)?
            .context("Cannot create knowledge index.")?;
        // A rejected first import leaves an empty, readable index.
        initialize(&db)?;
        let tx = db.transaction_with_behavior(Immediate)?;
        if let Some(change) = document {
            apply_document(&tx, change)?;
        }
        {
            let mut stmt = tx.prepare("SELECT name,body FROM portal_documents ORDER BY name")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let title: String = row.get(0)?;
                let text: String = row.get(1)?;
                corpus.bytes = corpus
                    .bytes
                    .checked_sub(text.len())
                    .context("Corpus exceeds 32 MiB.")?;
                corpus.remaining = corpus
                    .remaining
                    .checked_sub(1)
                    .context("Corpus exceeds 8192 entries.")?;
                corpus.documents += 1;
                corpus.add(&format!("/portal/{title}"), &text)?;
            }
        }
        sort_for_lexical(&mut corpus.chunks);
        let options = model_options(&tx)?;
        let model_id = options.embedding.as_ref().map(local_model::Model::identity);
        let mut vectors = Vec::new();
        if let Some(model) = &options.embedding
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
                .map_err(|_| anyhow::anyhow!(
                    "The local embedding service failed. The previous documents and index were not replaced."
                ))?;
        }
        tx.execute("DELETE FROM vectors", [])?;
        tx.execute("DELETE FROM chunks", [])?;
        {
            let mut insert_chunk = tx.prepare(
                "INSERT INTO chunks(rowid,excerpt,source,start_line,end_line) VALUES(?1,?2,?3,?4,?5)",
            )?;
            for (index, chunk) in corpus.chunks.iter().enumerate() {
                let rowid = FIRST_SORTED_ROWID + index as i64;
                insert_chunk.execute(params![
                    rowid,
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
                        params![rowid, model_id, bytes],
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_hit(source: &str, start_line: i64, excerpt: &str) -> Hit {
        Hit {
            source: source.into(),
            start_line,
            end_line: start_line + 1,
            excerpt: excerpt.into(),
        }
    }

    fn rows(db: &mut Connection, hits: &[Hit], sorted: bool) -> Result<()> {
        let tx = db.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO chunks(rowid,source,start_line,end_line,excerpt) VALUES(?1,?2,?3,?4,?5)",
            )?;
            for (idx, h) in hits.iter().enumerate() {
                let rowid = sorted.then_some(FIRST_SORTED_ROWID + idx as i64);
                stmt.execute(params![
                    rowid,
                    h.source,
                    h.start_line,
                    h.end_line,
                    h.excerpt
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn ranked_search_matches_legacy_ties_and_keeps_provenance() -> Result<()> {
        let mut hits = vec![
            make_hit("z.md", 1, "test sorted route alpha"),
            make_hit("doc/a.md", 5, "test sorted route beta"),
            make_hit("doc/a.md", 3, "test sorted route delta"),
            make_hit("doc-.md", 2, "test sorted route gamma"),
            make_hit("doc/a.md", 3, "test sorted route theta"),
            make_hit("doc/a.md", 3, "test sorted route sigma"),
            make_hit("ä.md", 1, "test sorted route eta"),
        ];
        let mut original = Connection::open_in_memory()?;
        initialize(&original)?;
        rows(&mut original, &hits, false)?;
        sort_for_lexical(&mut hits);
        let mut new = Connection::open_in_memory()?;
        initialize(&new)?;
        rows(&mut new, &hits, true)?;
        for q in ["test", "alpha theta", "delta", "missing", "what"] {
            assert_eq!(lexical(&original, q)?, lexical(&new, q)?, "{q}");
        }
        let found = lexical(&new, "test")?;
        assert_eq!(found[0].source, "doc-.md");
        assert_eq!(found[1].start_line, 3);
        assert_eq!(found[1].end_line, 4);
        assert!(found[1].excerpt.ends_with("delta"));
        assert!(found[2].excerpt.ends_with("theta"));

        // An older binary can rebuild the same DB in arbitrary traversal
        // order using its positive auto-rowids. No stale migration flag.
        new.execute("DELETE FROM chunks", [])?;
        hits.reverse();
        rows(&mut new, &hits, false)?;
        let actual = lexical(&new, "test")?;
        assert_eq!(actual, lexical_matches(&new, "test", LEGACY_LEXICAL_SQL)?);
        assert_eq!(actual[0].source, "doc-.md");
        assert!(actual[1].excerpt.ends_with("sigma"));
        Ok(())
    }

    #[test]
    #[ignore = "performance benchmark: run optimized, single-threaded"]
    fn benchmark_lexical_40000_chunks() -> Result<()> {
        use std::{hint::black_box, time::Instant};
        let dir = tempfile::tempdir()?;
        let mut db = Connection::open(dir.path().join("knowledge.sqlite3"))?;
        initialize(&db)?;
        let common = (0..100)
            .map(|i| format!("note{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let hits = (0..40_000)
            .map(|i| {
                make_hit(
                    &format!("notes/{:06}.md", i / 5),
                    i % 5 + 1,
                    &format!("common quarter{} entry{i:06} {common}", i % 4),
                )
            })
            .collect::<Vec<_>>();
        rows(&mut db, &hits, true)?;
        for (class, queries) in [
            (
                "broad",
                vec![
                    "common".to_string(),
                    "quarter1 quarter2".to_string(),
                    "note10 quarter0".to_string(),
                ],
            ),
            (
                "selective",
                (0..100).map(|i| format!("entry{:06}", i * 397)).collect(),
            ),
            ("miss", vec!["notincorpus".to_string()]),
        ] {
            let mut before = Vec::new();
            let mut after = Vec::new();
            for i in 0..120 {
                let q = &queries[i % queries.len()];
                let terms = crate::local_context::terms(q)
                    .map(|word| format!("\"{word}\""))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                // Alternate order to reduce page-cache bias between layouts.
                let measure = |fast: bool, times: &mut Vec<f64>| -> Result<Vec<Hit>> {
                    let start = Instant::now();
                    let hits = if fast {
                        lexical(&db, black_box(q))?
                    } else {
                        lexical_matches(&db, black_box(&terms), LEGACY_LEXICAL_SQL)?
                    };
                    if i >= 20 {
                        times.push(start.elapsed().as_secs_f64() * 1000.0);
                    }
                    Ok(hits)
                };
                let (old, new) = if i % 2 == 0 {
                    (measure(false, &mut before)?, measure(true, &mut after)?)
                } else {
                    let new = measure(true, &mut after)?;
                    (measure(false, &mut before)?, new)
                };
                assert_eq!(old, new, "{q}");
            }
            before.sort_by(f64::total_cmp);
            after.sort_by(f64::total_cmp);
            println!(
                "{class}: 40,000 chunks / 8,000 synthetic documents, 100 warm queries, p50/p95 ms: legacy {:.3}/{:.3}; candidate {:.3}/{:.3}",
                before[49], before[94], after[49], after[94]
            );
        }
        Ok(())
    }
}
