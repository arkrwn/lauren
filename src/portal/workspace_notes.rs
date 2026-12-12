//! Private notes storage. The portal must authenticate and authorize the actor
//! before opening this store. No route, browser state or Knowledge reader lives here.
use anyhow::{Context, Result, bail, ensure};
use ring::{
    aead, hmac,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};
use zeroize::{Zeroize, Zeroizing};

const DB: &str = "notes.sqlite3";
const KEY: &str = "notes.key";
const TITLE_MAX: usize = 256;
const BODY_MAX: usize = 65_536;
const ORIGIN_MAX: usize = 1_024;
const NONCE: usize = 12;
const TAG: usize = 16;
const PAGE_LIMIT: i64 = 75;
const NOTE_LIMIT: i64 = 1_000;
const TAG_MAX: usize = 32;
const TAGS_PER_NOTE: usize = 16;
const QUERY_MAX: usize = 256;
const QUERY_TERMS: usize = 8;
const SNIPPET_CHARS: usize = 160;
const EXPORT_PAGE: i64 = 25;
const TAG_SUMMARY_LIMIT: usize = 200;

pub(super) struct Notes {
    db: Connection,
    seal: aead::LessSafeKey,
    scope: [u8; 32],
    link_key: Zeroizing<[u8; 32]>,
}

/// Optional provenance must be a verified, already authorized Knowledge ID,
/// not a path to open. It is sealed alongside title and Markdown.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Content {
    pub title: String,
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_source: Option<String>,
    /// Normalized with `normalize_tags`. Sealed with the rest of the note.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

impl Search<'_> {
    /// Checks the filters and returns the lowercased terms and tag.
    pub(super) fn parse(&self) -> Result<(Vec<Zeroizing<String>>, Option<String>)> {
        ensure!(
            self.query.len() <= QUERY_MAX && !self.query.chars().any(char::is_control),
            "Search for up to 256 characters."
        );
        let terms: Vec<Zeroizing<String>> = self
            .query
            .split_whitespace()
            .map(|term| Zeroizing::new(term.to_lowercase()))
            .collect();
        ensure!(terms.len() <= QUERY_TERMS, "Search for up to 8 words.");
        let tag = self
            .tag
            .map(|tag| {
                let tag = tag.trim().trim_start_matches('#').to_lowercase();
                ensure!(tag_valid(&tag), "Invalid tag.");
                Ok(tag)
            })
            .transpose()?;
        Ok((terms, tag))
    }
}

impl Drop for Content {
    fn drop(&mut self) {
        self.title.zeroize();
        self.markdown.zeroize();
        if let Some(source) = &mut self.knowledge_source {
            source.zeroize();
        }
        self.tags.zeroize();
    }
}

#[derive(Serialize)]
pub(super) struct Note {
    pub id: String,
    pub revision: u64,
    pub content: Content,
}

#[derive(Serialize)]
pub(super) struct Summary {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub tags: Vec<String>,
    pub pinned: bool,
}

impl Summary {
    fn from_content(id: String, revision: u64, mut content: Content) -> Self {
        Self {
            id,
            revision,
            title: std::mem::take(&mut content.title),
            tags: std::mem::take(&mut content.tags),
            pinned: content.pinned,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Hit {
    #[serde(flatten)]
    pub summary: Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Serialize)]
pub(super) struct TagCount {
    pub tag: String,
    pub count: usize,
}

#[derive(Serialize)]
pub(super) struct Found {
    pub notes: Vec<Hit>,
    /// Matches before the page limit was applied.
    pub total: usize,
    /// Every tag in this scope with its note count, most used first.
    pub tags: Vec<TagCount>,
}

#[derive(Serialize)]
pub(super) struct Export {
    pub notes: Vec<Note>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<u32>,
}

/// Search filters. `query` is matched case-insensitively against the title,
/// the Markdown and the tags; every whitespace-separated term must match.
#[derive(Default)]
pub(super) struct Search<'a> {
    pub query: &'a str,
    pub tag: Option<&'a str>,
    pub pinned_only: bool,
}

#[derive(Debug)]
pub(super) struct Conflict;
impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Note changed. Reopen it before saving or deleting.")
    }
}
impl std::error::Error for Conflict {}

pub(super) fn owned_private(meta: &fs::Metadata, is_directory: bool) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw()
        && if is_directory {
            meta.is_dir() && meta.permissions().mode() & 0o777 == 0o700
        } else {
            meta.is_file() && meta.permissions().mode() & 0o777 == 0o600 && meta.nlink() == 1
        }
}

pub(super) fn inspect_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                owned_private(&meta, false),
                "Notes storage file permissions are unsafe."
            );
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => bail!("Notes storage file unavailable."),
    }
}

pub(super) fn read_key(path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    use rustix::fs::{Mode, OFlags};
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .context("Notes key unavailable.")?;
    let mut file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        owned_private(&meta, false) && meta.len() == 32,
        "Notes key is invalid."
    );
    let mut key = Zeroizing::new([0_u8; 32]);
    file.read_exact(&mut *key)?;
    Ok(key)
}

pub(super) fn create_key(dir: &Path, path: &Path) -> Result<()> {
    let mut key = Zeroizing::new([0_u8; 32]);
    random(&mut *key)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temp.write_all(&*key)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => File::open(dir)?.sync_all()?,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => bail!("Could not initialize private Notes key."),
    }
    Ok(())
}

fn create_db(dir: &Path, path: &Path) -> Result<()> {
    // Avoid a umask-dependent mode window or an SQLite create on a symlink.
    let temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => File::open(dir)?.sync_all()?,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => bail!("Could not initialize private Notes database."),
    }
    ensure!(inspect_file(path)?, "Notes database did not initialize.");
    Ok(())
}

pub(super) fn random(buffer: &mut [u8]) -> Result<()> {
    SystemRandom::new()
        .fill(buffer)
        .map_err(|_| anyhow::anyhow!("Secure randomness unavailable."))
}

fn identity(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

fn note_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "Invalid note identifier."
    );
    Ok(())
}

fn tag_valid(tag: &str) -> bool {
    !tag.is_empty()
        && tag.chars().count() <= TAG_MAX
        && tag.chars().all(|c| {
            (c.is_alphanumeric() && !c.is_uppercase()) || matches!(c, '-' | '_' | '/' | '.')
        })
}

/// Trims, drops a leading `#`, lowercases, sorts and removes duplicates.
pub(super) fn normalize_tags(tags: Vec<String>) -> Result<Vec<String>> {
    ensure!(tags.len() <= TAGS_PER_NOTE * 2, "Use up to 16 tags.");
    let mut out = std::collections::BTreeSet::new();
    for tag in tags {
        let tag = Zeroizing::new(tag);
        let value = tag.trim().trim_start_matches('#').to_lowercase();
        ensure!(
            tag_valid(&value),
            "Tags use up to 32 letters, digits, '-', '_', '/' or '.'."
        );
        out.insert(value);
    }
    ensure!(out.len() <= TAGS_PER_NOTE, "Use up to 16 tags.");
    Ok(out.into_iter().collect())
}

/// Lowercases `text` and keeps, for each byte of the result, the byte offset
/// of the original character, so a match can be shown in the original case.
fn folded(text: &str) -> (Zeroizing<String>, Vec<usize>) {
    let mut lower = Zeroizing::new(String::with_capacity(text.len()));
    let mut origin = Vec::with_capacity(text.len());
    for (index, c) in text.char_indices() {
        for l in c.to_lowercase() {
            lower.push(l);
            origin.extend(std::iter::repeat_n(index, l.len_utf8()));
        }
    }
    (lower, origin)
}

fn snippet(text: &str, at: usize) -> String {
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(SNIPPET_CHARS / 3)
        .map_or(0, |(i, _)| i);
    let mut out: String = text[start..]
        .split_whitespace()
        .flat_map(|word| [" ", word])
        .skip(1)
        .collect::<String>()
        .chars()
        .take(SNIPPET_CHARS)
        .collect();
    if start > 0 {
        out.insert(0, '\u{2026}');
    }
    if text[start..]
        .split_whitespace()
        .map(|w| w.chars().count() + 1)
        .sum::<usize>()
        > SNIPPET_CHARS + 1
    {
        out.push('\u{2026}');
    }
    out
}

fn validate(content: &Content) -> Result<()> {
    ensure!(
        !content.title.trim().is_empty()
            && content.title.len() <= TITLE_MAX
            && !content.title.chars().any(char::is_control),
        "Enter a note title of up to 256 bytes."
    );
    ensure!(
        content.markdown.len() <= BODY_MAX && !content.markdown.as_bytes().contains(&0),
        "Enter up to 64 KiB of Markdown without NUL bytes."
    );
    ensure!(
        content
            .knowledge_source
            .as_ref()
            .is_none_or(|s| !s.is_empty()
                && s.len() <= ORIGIN_MAX
                && !s.chars().any(char::is_control)),
        "Invalid Knowledge reference."
    );
    ensure!(
        content.tags.len() <= TAGS_PER_NOTE
            && content.tags.iter().all(|t| tag_valid(t))
            && content.tags.windows(2).all(|w| w[0] < w[1]),
        "Invalid note tags."
    );
    Ok(())
}

pub(super) fn derive(root: &[u8], purpose: &[u8], fields: &[&[u8]]) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, root);
    let mut ctx = hmac::Context::with_key(&key);
    ctx.update(purpose);
    for field in fields {
        ctx.update(&(field.len() as u64).to_be_bytes());
        ctx.update(field);
    }
    ctx.sign()
        .as_ref()
        .try_into()
        .expect("HMAC-SHA256 yields 32 bytes")
}

impl Notes {
    /// dir is an existing, trusted private installation directory (0700).
    /// actor_id must be the immutable server-derived account ID; profile must
    /// be the server-authorized profile slug. Never use an asserted body actor.
    pub(super) fn open(dir: &Path, actor_id: &str, profile: &str) -> Result<Self> {
        ensure!(
            identity(actor_id) && identity(profile),
            "Notes scope unavailable."
        );
        ensure!(
            owned_private(&fs::symlink_metadata(dir)?, true),
            "Notes storage directory permissions are unsafe."
        );
        let db_path = dir.join(DB);
        let key_path = dir.join(KEY);
        let existing = inspect_file(&db_path)?;
        if !inspect_file(&key_path)? {
            ensure!(!existing, "Notes key is missing; restore the original key.");
            create_key(dir, &key_path)?;
        }
        let root = read_key(&key_path)?;
        if !existing {
            create_db(dir, &db_path)?;
        }
        let verifier = derive(&*root, b"lauren/notes/v1/key-verifier", &[]);
        let fields = [actor_id.as_bytes(), profile.as_bytes()];
        let scope = derive(&*root, b"lauren/notes/v1/index", &fields);
        let link_key = Zeroizing::new(derive(&*root, b"lauren/notes/v1/link-key", &fields));
        let bytes = Zeroizing::new(derive(&*root, b"lauren/notes/v1/seal", &fields));
        let seal = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &*bytes)
            .map_err(|_| anyhow::anyhow!("Notes encryption unavailable."))?;
        let db = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
             PRAGMA synchronous=FULL;
             PRAGMA secure_delete=ON;
             PRAGMA temp_store=MEMORY;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS private_notes(
               scope BLOB NOT NULL, id TEXT NOT NULL, rev INTEGER NOT NULL CHECK(rev>0),
               touched INTEGER NOT NULL, sealed BLOB NOT NULL, PRIMARY KEY(scope,id)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS private_notes_recent ON private_notes(scope,touched DESC,id);
             CREATE TABLE IF NOT EXISTS private_note_titles(
               scope BLOB NOT NULL, id TEXT NOT NULL, tag BLOB NOT NULL, PRIMARY KEY(scope,id),
               FOREIGN KEY(scope,id) REFERENCES private_notes(scope,id) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS private_note_title_tag ON private_note_titles(scope,tag,id);
             CREATE TABLE IF NOT EXISTS private_note_links(
               scope BLOB NOT NULL, source TEXT NOT NULL, tag BLOB NOT NULL,
               PRIMARY KEY(scope,source,tag),
               FOREIGN KEY(scope,source) REFERENCES private_notes(scope,id) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS private_note_target ON private_note_links(scope,tag,source);
             CREATE TABLE IF NOT EXISTS private_notes_auth(
               version INTEGER PRIMARY KEY CHECK(version=1), marker BLOB NOT NULL
             );",
        )?;
        // An interrupted initial setup may leave an empty database. Do not
        // accept a replacement key or rebuild detection metadata after notes exist.
        db.execute(
            "INSERT OR IGNORE INTO private_notes_auth(version,marker)
             SELECT 1,?1 WHERE NOT EXISTS(SELECT 1 FROM private_notes)",
            [verifier],
        )?;
        let valid = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM private_notes_auth WHERE version=1 AND marker=?1)",
            [verifier],
            |row| row.get::<_, bool>(0),
        )?;
        ensure!(valid, "Notes key does not match this database.");
        Ok(Self {
            db,
            seal: aead::LessSafeKey::new(seal),
            scope,
            link_key,
        })
    }

    fn aad(&self, id: &str, revision: u64) -> Vec<u8> {
        let mut aad = b"lauren/notes/v1/row".to_vec();
        aad.extend(self.scope);
        aad.extend(id.as_bytes());
        aad.extend(revision.to_be_bytes());
        aad
    }

    fn encrypt(&self, id: &str, revision: u64, content: &Content) -> Result<Vec<u8>> {
        validate(content)?;
        let mut nonce = [0; NONCE];
        random(&mut nonce)?;
        let mut payload = Zeroizing::new(serde_json::to_vec(content)?);
        self.seal
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(self.aad(id, revision)),
                &mut *payload,
            )
            .map_err(|_| anyhow::anyhow!("Could not encrypt note."))?;
        let mut sealed = Vec::with_capacity(NONCE + payload.len());
        sealed.extend(nonce);
        sealed.extend_from_slice(&payload);
        Ok(sealed)
    }

    fn decrypt(&self, id: &str, revision: u64, sealed: Vec<u8>) -> Result<Content> {
        ensure!(
            sealed.len() >= NONCE + TAG && sealed.len() <= 410_000,
            "Invalid encrypted note."
        );
        note_id(id)?;
        let mut buffer = Zeroizing::new(sealed);
        let (nonce, payload) = buffer.split_at_mut(NONCE);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce)
            .map_err(|_| anyhow::anyhow!("Invalid encrypted note."))?;
        let plain = self
            .seal
            .open_in_place(nonce, aead::Aad::from(self.aad(id, revision)), payload)
            .map_err(|_| anyhow::anyhow!("Could not authenticate note."))?;
        let content =
            serde_json::from_slice(plain).map_err(|_| anyhow::anyhow!("Invalid note data."))?;
        validate(&content)?;
        Ok(content)
    }

    fn title_tag(&self, title: &str) -> [u8; 32] {
        derive(
            &*self.link_key,
            b"lauren/notes/v1/title",
            &[title.as_bytes()],
        )
    }

    fn set_links(&self, tx: &rusqlite::Transaction<'_>, id: &str, content: &Content) -> Result<()> {
        tx.execute(
            "INSERT INTO private_note_titles(scope,id,tag) VALUES (?1,?2,?3)
             ON CONFLICT(scope,id) DO UPDATE SET tag=excluded.tag",
            params![self.scope, id, self.title_tag(&content.title)],
        )?;
        tx.execute(
            "DELETE FROM private_note_links WHERE scope=?1 AND source=?2",
            params![self.scope, id],
        )?;
        let links = content.markdown.split("[[").skip(1).filter_map(|part| {
            let (title, _) = part.split_once("]]")?;
            (!title.is_empty()
                && title.len() <= TITLE_MAX
                && !title.chars().any(|c| matches!(c, '[' | ']' | '\n' | '\r')))
            .then_some(title)
        });
        for title in links.take(50).collect::<std::collections::BTreeSet<_>>() {
            tx.execute(
                "INSERT INTO private_note_links(scope,source,tag) VALUES (?1,?2,?3)",
                params![self.scope, id, self.title_tag(title)],
            )?;
        }
        Ok(())
    }

    pub(super) fn backlinks(&self, note: &Note) -> Result<Vec<Summary>> {
        let tag = self.title_tag(&note.content.title);
        let mut query = self.db.prepare(
            "SELECT n.id,n.rev,n.sealed
             FROM private_note_links l
             JOIN private_notes n ON n.scope=l.scope AND n.id=l.source
             WHERE l.scope=?1 AND l.tag=?2 AND l.source<>?3
               AND (SELECT count(*) FROM private_note_titles WHERE scope=?1 AND tag=?2)=1
               AND EXISTS(SELECT 1 FROM private_note_titles WHERE scope=?1 AND tag=?2 AND id=?3)
             ORDER BY n.touched DESC,n.id LIMIT 50",
        )?;
        let rows = query.query_map(params![self.scope, tag, note.id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get(2)?))
        })?;
        rows.map(|row| {
            let (id, revision, sealed) = row?;
            let revision = u64::try_from(revision).context("Invalid stored note revision.")?;
            let content = self.decrypt(&id, revision, sealed)?;
            Ok(Summary::from_content(id, revision, content))
        })
        .collect()
    }

    pub(super) fn create(&self, content: Content) -> Result<Note> {
        let mut random_id = [0; 16];
        random(&mut random_id)?;
        let id: String = random_id.iter().map(|b| format!("{b:02x}")).collect();
        let revision = 1;
        let sealed = self.encrypt(&id, revision, &content)?;
        let tx = self.db.unchecked_transaction()?;
        let added = tx.execute(
            "INSERT INTO private_notes(scope,id,rev,touched,sealed)
             SELECT ?1,?2,1,unixepoch(),?3 WHERE
             (SELECT count(*) FROM private_notes WHERE scope=?1) < ?4",
            params![self.scope, id, sealed, NOTE_LIMIT],
        )?;
        ensure!(added == 1, "This profile has reached its notes limit.");
        self.set_links(&tx, &id, &content)?;
        tx.commit()?;
        Ok(Note {
            id,
            revision,
            content,
        })
    }

    pub(super) fn get(&self, id: &str) -> Result<Option<Note>> {
        note_id(id)?;
        let row = self
            .db
            .query_row(
                "SELECT rev,sealed FROM private_notes WHERE scope=?1 AND id=?2",
                params![self.scope, id],
                |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)),
            )
            .optional()?;
        row.map(|(revision, sealed)| {
            let revision = u64::try_from(revision).context("Invalid stored note revision.")?;
            Ok(Note {
                id: id.into(),
                revision,
                content: self.decrypt(id, revision, sealed)?,
            })
        })
        .transpose()
    }

    // Query results are bounded. Titles are authenticated and decrypted for
    // this request, not indexed in plaintext on disk.
    pub(super) fn list(&self, offset: u32) -> Result<Vec<Summary>> {
        ensure!(i64::from(offset) < NOTE_LIMIT, "Invalid notes offset.");
        let mut query = self.db.prepare(
            "SELECT id,rev,sealed FROM private_notes WHERE scope=?1
             ORDER BY touched DESC,id LIMIT ?2 OFFSET ?3",
        )?;
        let rows = query.query_map(params![self.scope, PAGE_LIMIT, offset], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get(2)?))
        })?;
        rows.map(|row| {
            let (id, revision, sealed) = row?;
            let revision = u64::try_from(revision).context("Invalid stored note revision.")?;
            let content = self.decrypt(&id, revision, sealed)?;
            Ok(Summary::from_content(id, revision, content))
        })
        .collect()
    }

    /// Decrypts every note in this scope for one request; nothing is indexed
    /// in plaintext on disk. The scope holds at most 1,000 notes.
    pub(super) fn search(&self, filter: &Search<'_>) -> Result<Found> {
        let (terms, tag) = filter.parse()?;
        let mut query = self.db.prepare(
            "SELECT id,rev,sealed FROM private_notes WHERE scope=?1
             ORDER BY touched DESC,id LIMIT ?2",
        )?;
        let rows = query.query_map(params![self.scope, NOTE_LIMIT], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get(2)?))
        })?;
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        let mut hits = Vec::new();
        for row in rows {
            let (id, revision, sealed) = row?;
            let revision = u64::try_from(revision).context("Invalid stored note revision.")?;
            let content = self.decrypt(&id, revision, sealed)?;
            for t in &content.tags {
                *counts.entry(t.clone()).or_default() += 1;
            }
            if (filter.pinned_only && !content.pinned)
                || tag.as_ref().is_some_and(|tag| !content.tags.contains(tag))
            {
                continue;
            }
            let title = Zeroizing::new(content.title.to_lowercase());
            let (body, origin) = folded(&content.markdown);
            let mut first_body = None;
            let matched = terms.iter().all(|term| {
                let in_body = body.find(term.as_str());
                if let Some(at) = in_body {
                    first_body.get_or_insert(at);
                }
                title.contains(term.as_str())
                    || in_body.is_some()
                    || content.tags.iter().any(|t| t.contains(term.as_str()))
            });
            if !matched {
                continue;
            }
            let snippet = first_body.map(|at| snippet(&content.markdown, origin[at]));
            hits.push(Hit {
                summary: Summary::from_content(id, revision, content),
                snippet,
            });
        }
        // Stable: pinned first, then most recently changed.
        hits.sort_by_key(|hit| !hit.summary.pinned);
        let total = hits.len();
        hits.truncate(PAGE_LIMIT as usize);
        let mut tags: Vec<TagCount> = counts
            .into_iter()
            .map(|(tag, count)| TagCount { tag, count })
            .collect();
        tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        tags.truncate(TAG_SUMMARY_LIMIT);
        Ok(Found {
            notes: hits,
            total,
            tags,
        })
    }

    /// One page of full notes for a Markdown export, most recent first.
    pub(super) fn export(&self, offset: u32) -> Result<Export> {
        ensure!(i64::from(offset) < NOTE_LIMIT, "Invalid notes offset.");
        let mut query = self.db.prepare(
            "SELECT id,rev,sealed FROM private_notes WHERE scope=?1
             ORDER BY touched DESC,id LIMIT ?2 OFFSET ?3",
        )?;
        let rows = query.query_map(params![self.scope, EXPORT_PAGE + 1, offset], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get(2)?))
        })?;
        let mut notes = Vec::new();
        let mut more = false;
        for row in rows {
            let (id, revision, sealed) = row?;
            if notes.len() == EXPORT_PAGE as usize {
                more = true;
                break;
            }
            let revision = u64::try_from(revision).context("Invalid stored note revision.")?;
            let content = self.decrypt(&id, revision, sealed)?;
            notes.push(Note {
                id,
                revision,
                content,
            });
        }
        Ok(Export {
            next: more.then(|| offset + EXPORT_PAGE as u32),
            notes,
        })
    }

    pub(super) fn update(&self, id: &str, expected: u64, content: Content) -> Result<Note> {
        note_id(id)?;
        ensure!(
            expected > 0 && expected < i64::MAX as u64,
            "Invalid note revision."
        );
        let revision = expected + 1;
        let sealed = self.encrypt(id, revision, &content)?;
        let tx = self.db.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE private_notes SET rev=?1,touched=unixepoch(),sealed=?2
             WHERE scope=?3 AND id=?4 AND rev=?5",
            params![revision as i64, sealed, self.scope, id, expected as i64],
        )?;
        if changed != 1 {
            return Err(Conflict.into());
        }
        self.set_links(&tx, id, &content)?;
        tx.commit()?;
        Ok(Note {
            id: id.into(),
            revision,
            content,
        })
    }

    pub(super) fn delete(&self, id: &str, expected: u64) -> Result<()> {
        note_id(id)?;
        ensure!(
            expected > 0 && expected <= i64::MAX as u64,
            "Invalid note revision."
        );
        let changed = self.db.execute(
            "DELETE FROM private_notes WHERE scope=?1 AND id=?2 AND rev=?3",
            params![self.scope, id, expected as i64],
        )?;
        if changed != 1 {
            return Err(Conflict.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        let path = tempfile::tempdir().unwrap();
        fs::set_permissions(path.path(), fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
    fn content(title: &str) -> Content {
        Content {
            title: title.into(),
            markdown: "secret plaintext body 24e81a".into(),
            knowledge_source: Some("secret corpus link 5d8".into()),
            tags: Vec::new(),
            pinned: false,
        }
    }

    #[test]
    fn backlinks_are_scoped_unambiguous_and_revision_safe() -> Result<()> {
        let temp = temp();
        let notes = Notes::open(temp.path(), "alice", "same-profile")?;
        let other = Notes::open(temp.path(), "bob", "same-profile")?;
        let target = notes.create(content("private linkage target 473"))?;
        let mut source = content("private linkage source 105");
        source.markdown = "references [[private linkage target 473]]".into();
        let origin = notes.create(source)?;
        let mut unrelated = content("other account");
        unrelated.markdown = "references [[private linkage target 473]]".into();
        other.create(unrelated)?;
        assert_eq!(notes.backlinks(&target)?.len(), 1);
        assert_eq!(notes.backlinks(&target)?[0].id, origin.id);
        assert!(other.backlinks(&target)?.is_empty());

        let duplicate = notes.create(content("private linkage target 473"))?;
        assert!(notes.backlinks(&target)?.is_empty());
        notes.delete(&duplicate.id, duplicate.revision)?;
        assert_eq!(notes.backlinks(&target)?.len(), 1);
        notes.update(&origin.id, origin.revision, content("no links now"))?;
        assert!(notes.backlinks(&target)?.is_empty());
        let raw = fs::read(temp.path().join(DB))?;
        let needle = b"private linkage target";
        assert!(!raw.windows(needle.len()).any(|w| w == needle));
        Ok(())
    }

    #[test]
    fn persists_ciphertext_and_namespaces_revisions() {
        let temp = temp();
        let dir = temp.path();
        let notes = Notes::open(dir, "private-actor-a", "personal").unwrap();
        let created = notes.create(content("private note title 902")).unwrap();
        assert_eq!(created.revision, 1);
        assert_eq!(notes.list(0).unwrap()[0].title, "private note title 902");
        let id = created.id;
        for (actor, profile) in [
            ("private-actor-a", "other"),
            ("private-actor-b", "personal"),
        ] {
            let other = Notes::open(dir, actor, profile).unwrap();
            assert!(other.list(0).unwrap().is_empty());
            assert!(other.get(&id).unwrap().is_none());
            assert!(
                matches!(other.update(&id, 1, content("not allowed")), Err(e) if e.is::<Conflict>())
            );
            assert!(other.delete(&id, 1).unwrap_err().is::<Conflict>());
        }
        let changed = notes.update(&id, 1, content("private update 71")).unwrap();
        assert_eq!(changed.revision, 2);
        assert!(matches!(notes.update(&id, 1, content("stale")), Err(e) if e.is::<Conflict>()));
        assert!(notes.delete(&id, 1).unwrap_err().is::<Conflict>());
        drop(notes);
        let file = fs::read(dir.join(DB)).unwrap();
        for needle in [
            "private-actor-a",
            "personal",
            "private update 71",
            "secret plaintext body 24e81a",
            "secret corpus link 5d8",
        ] {
            assert!(!file.windows(needle.len()).any(|v| v == needle.as_bytes()));
        }
        let notes = Notes::open(dir, "private-actor-a", "personal").unwrap();
        assert_eq!(
            notes.get(&id).unwrap().unwrap().content.title,
            "private update 71"
        );
        notes.delete(&id, 2).unwrap();
        assert!(notes.get(&id).unwrap().is_none());
    }

    fn tagged(title: &str, markdown: &str, tags: &[&str], pinned: bool) -> Content {
        Content {
            title: title.into(),
            markdown: markdown.into(),
            knowledge_source: None,
            tags: normalize_tags(tags.iter().map(|t| (*t).to_owned()).collect()).unwrap(),
            pinned,
        }
    }

    #[test]
    fn tags_are_normalized_and_bounded() {
        assert_eq!(
            normalize_tags(vec![" #Work ".into(), "work".into(), "infra/gcp".into()]).unwrap(),
            ["infra/gcp", "work"]
        );
        for bad in ["", "#", "two words", "a\nb", "semi;colon", &"x".repeat(33)] {
            assert!(normalize_tags(vec![bad.into()]).is_err(), "{bad:?}");
        }
        let many = (0..17).map(|i| format!("t{i}")).collect();
        assert!(normalize_tags(many).is_err());
        let notes_dir = temp();
        let notes = Notes::open(notes_dir.path(), "owner", "personal").unwrap();
        let mut raw = tagged("raw", "body", &[], false);
        raw.tags = vec!["Upper".into()];
        assert!(notes.create(raw).is_err());
        let mut unsorted = tagged("raw", "body", &[], false);
        unsorted.tags = vec!["b".into(), "a".into()];
        assert!(notes.create(unsorted).is_err());
    }

    #[test]
    fn search_filters_ranks_pinned_and_stays_encrypted() -> Result<()> {
        let temp = temp();
        let notes = Notes::open(temp.path(), "owner", "personal")?;
        let other = Notes::open(temp.path(), "member", "personal")?;
        // Created first, so only the pin can put it ahead of the runbook.
        let pinned = notes.create(tagged(
            "Groceries",
            "eggs and RANSOMWARE jokes",
            &["home"],
            true,
        ))?;
        notes
            .db
            .execute("UPDATE private_notes SET touched=touched-60", [])?;
        let runbook = notes.create(tagged(
            "Wazuh rollout",
            "Step one.\n\nTune the ruleset for ransomware detections, then restart the manager.",
            &["security", "wazuh"],
            false,
        ))?;
        notes.create(tagged("Unrelated", "nothing here", &["security"], false))?;
        other.create(tagged("Other account ransomware", "x", &["security"], true))?;

        let found = notes.search(&Search {
            query: "Ransomware",
            ..Search::default()
        })?;
        assert_eq!(found.total, 2);
        assert_eq!(
            found.notes[0].summary.id, pinned.id,
            "pinned notes come first"
        );
        assert_eq!(found.notes[1].summary.id, runbook.id);
        let snippet = found.notes[1].snippet.as_deref().unwrap();
        assert!(snippet.contains("ransomware detections"), "{snippet}");
        assert_eq!(found.tags.len(), 3);
        assert_eq!(
            (found.tags[0].tag.as_str(), found.tags[0].count),
            ("security", 2)
        );

        let both = notes.search(&Search {
            query: "wazuh manager",
            ..Search::default()
        })?;
        assert_eq!(both.total, 1);
        let none = notes.search(&Search {
            query: "wazuh groceries",
            ..Search::default()
        })?;
        assert_eq!(none.total, 0);
        let by_tag = notes.search(&Search {
            tag: Some("#Security"),
            ..Search::default()
        })?;
        assert_eq!(by_tag.total, 2);
        let tag_term = notes.search(&Search {
            query: "home",
            ..Search::default()
        })?;
        assert_eq!(tag_term.notes[0].summary.id, pinned.id);
        let only_pinned = notes.search(&Search {
            pinned_only: true,
            ..Search::default()
        })?;
        assert_eq!(only_pinned.total, 1);
        assert!(
            notes
                .search(&Search {
                    query: &"a ".repeat(9),
                    ..Search::default()
                })
                .is_err()
        );
        assert!(
            notes
                .search(&Search {
                    tag: Some("bad tag"),
                    ..Search::default()
                })
                .is_err()
        );

        let unicode = notes.create(tagged(
            "Unicode",
            "\u{130}stanbul İzmir caf\u{e9} ÉCOLE",
            &[],
            false,
        ))?;
        let hit = notes.search(&Search {
            query: "école",
            ..Search::default()
        })?;
        assert_eq!(hit.notes[0].summary.id, unicode.id);
        assert!(hit.notes[0].snippet.as_deref().unwrap().contains("ÉCOLE"));

        let raw = fs::read(temp.path().join(DB))?;
        for needle in ["wazuh", "security", "ransomware", "Groceries"] {
            assert!(
                !raw.windows(needle.len()).any(|w| w == needle.as_bytes()),
                "{needle}"
            );
        }
        Ok(())
    }

    #[test]
    fn export_pages_and_old_rows_still_decrypt() -> Result<()> {
        let temp = temp();
        let notes = Notes::open(temp.path(), "owner", "personal")?;
        for i in 0..30 {
            notes.create(tagged(&format!("note {i}"), "body", &["bulk"], i == 3))?;
        }
        let first = notes.export(0)?;
        assert_eq!(first.notes.len(), 25);
        assert_eq!(first.next, Some(25));
        let rest = notes.export(25)?;
        assert_eq!(rest.notes.len(), 5);
        assert!(rest.next.is_none());
        assert!(notes.export(1000).is_err());

        // A row written before tags existed has neither field in its payload.
        let id = "0123456789abcdef0123456789abcdef";
        let legacy = serde_json::json!({"title":"legacy","markdown":"old body"});
        let mut payload = serde_json::to_vec(&legacy)?;
        let nonce = [7_u8; NONCE];
        notes
            .seal
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(notes.aad(id, 1)),
                &mut payload,
            )
            .unwrap();
        let sealed = [nonce.as_slice(), &payload].concat();
        notes.db.execute(
            "INSERT INTO private_notes(scope,id,rev,touched,sealed) VALUES (?1,?2,1,0,?3)",
            params![notes.scope, id, sealed],
        )?;
        let note = notes.get(id)?.unwrap();
        assert!(note.content.tags.is_empty() && !note.content.pinned);
        let json = serde_json::to_value(&note.content)?;
        assert!(json.get("tags").is_none() && json.get("pinned").is_none());
        Ok(())
    }

    #[test]
    fn authenticates_row_and_rejects_missing_or_unsafe_key() {
        let temp = temp();
        let dir = temp.path();
        let notes = Notes::open(dir, "owner", "personal").unwrap();
        let first = notes.create(content("first")).unwrap();
        let second = notes.create(content("second")).unwrap();
        notes.db.execute(
            "UPDATE private_notes SET sealed=(SELECT sealed FROM private_notes WHERE id=?1) WHERE id=?2",
            params![first.id, second.id],
        ).unwrap();
        assert!(notes.get(&second.id).is_err());
        assert_eq!(
            notes.get(&first.id).unwrap().unwrap().content.title,
            "first"
        );
        drop(notes);
        let key = dir.join(KEY);
        let original = fs::read(&key).unwrap();
        fs::write(&key, [0_u8; 32]).unwrap();
        assert!(Notes::open(dir, "owner", "personal").is_err());
        fs::write(&key, original).unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Notes::open(dir, "owner", "personal").is_err());
        fs::remove_file(&key).unwrap();
        assert!(Notes::open(dir, "owner", "personal").is_err());
        assert!(!key.exists());
    }
}
