use crate::daemon::Session;
use anyhow::{Context, Result, ensure};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    digest,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};
use zeroize::Zeroizing;

const LIMIT: usize = 128;
const MAX_PAYLOAD: usize = 128 * 1024;

pub(crate) struct Archive {
    db: Connection,
    key: LessSafeKey,
    namespace: Vec<u8>,
    ttl: u64,
}

impl Archive {
    pub fn open(path: &Path, hex: &str, days: u8) -> Result<Self> {
        let filename = path.file_name().context("missing archive filename")?;
        Self::open_with_namespace(path, filename.as_encoded_bytes(), hex, days)
    }

    fn open_with_namespace(path: &Path, namespace: &[u8], hex: &str, days: u8) -> Result<Self> {
        ensure!(
            hex.len() == 64 && hex.is_ascii(),
            "history key requires 64 hex digits"
        );
        let mut key = Zeroizing::new([0u8; 32]);
        for (i, slot) in key.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
                .context("history key requires 64 hex digits")?;
        }
        let key = LessSafeKey::new(
            UnboundKey::new(&aead::CHACHA20_POLY1305, &*key)
                .map_err(|_| anyhow::anyhow!("invalid history key"))?,
        );
        if !path.exists() {
            let created = tempfile::NamedTempFile::new_in(
                path.parent().context("missing history directory")?,
            )?
            .persist_noclobber(path);
            if let Err(error) = created {
                ensure!(
                    error.error.kind() == std::io::ErrorKind::AlreadyExists,
                    "cannot create history archive"
                );
            }
        }
        let metadata = fs::symlink_metadata(path)?;
        ensure!(
            metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
            "history archive requires a private regular file"
        );
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS sessions (
                 scope BLOB PRIMARY KEY, updated INTEGER NOT NULL, encrypted BLOB NOT NULL
             );",
        )?;
        Ok(Self {
            db,
            key,
            namespace: namespace.to_vec(),
            ttl: u64::from(days) * 86400,
        })
    }

    fn scope(&self, scope: &(String, String)) -> Result<digest::Digest> {
        let mut hash = digest::Context::new(&digest::SHA256);
        hash.update(b"lauren/history/v1");
        hash.update(&self.namespace);
        hash.update(b"\0");
        hash.update(&serde_json::to_vec(scope)?);
        Ok(hash.finish())
    }

    pub fn load(&self, scope: &(String, String), now: u64) -> Result<Option<Session>> {
        let scope = self.scope(scope)?;
        let start = now.saturating_sub(self.ttl);
        let payload: Option<Vec<u8>> = self.db.query_row(
            "SELECT encrypted FROM sessions WHERE scope=?1 AND updated>?2 AND updated<=?3 AND length(encrypted)<=?4",
            params![scope.as_ref(), i64::try_from(start)?, i64::try_from(now)?, MAX_PAYLOAD as i64],
            |row| row.get(0),
        ).optional()?;
        let Some(mut payload) = payload.map(Zeroizing::new) else {
            return Ok(None);
        };
        let (nonce, data) = payload
            .split_at_mut_checked(aead::NONCE_LEN)
            .context("invalid history archive")?;
        let nonce = Nonce::try_assume_unique_for_key(nonce)
            .map_err(|_| anyhow::anyhow!("invalid history nonce"))?;
        let clear = self
            .key
            .open_in_place(nonce, Aad::from(scope.as_ref()), data)
            .map_err(|_| anyhow::anyhow!("cannot authenticate saved history"))?;
        Ok(Some(
            serde_json::from_slice(clear).map_err(|_| anyhow::anyhow!("invalid saved history"))?,
        ))
    }

    pub fn save(&self, scope: &(String, String), session: &Session, now: u64) -> Result<()> {
        let scope = self.scope(scope)?;
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("history entropy unavailable"))?;
        let mut encrypted = Zeroizing::new(serde_json::to_vec(session)?);
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(scope.as_ref()),
                &mut *encrypted,
            )
            .map_err(|_| anyhow::anyhow!("cannot encrypt history"))?;
        let payload = [nonce.as_slice(), encrypted.as_slice()].concat();
        ensure!(
            payload.len() <= MAX_PAYLOAD,
            "saved history exceeds size limit"
        );
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM sessions WHERE updated<=?1 OR updated>?2",
            params![
                i64::try_from(now.saturating_sub(self.ttl))?,
                i64::try_from(now)?
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO sessions VALUES (?1, ?2, ?3)",
            params![scope.as_ref(), i64::try_from(now)?, payload],
        )?;
        tx.execute(
            "DELETE FROM sessions WHERE scope IN (
                 SELECT scope FROM sessions ORDER BY (scope=?1) DESC, updated DESC, scope LIMIT -1 OFFSET ?2
             )",
            params![scope.as_ref(), LIMIT as i64],
        )?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn open_for(
    settings: &Path,
    name: &str,
    retention: &lauren::config::HistorySettings,
) -> Result<Archive> {
    let filename = settings.file_name().context("missing settings filename")?;
    let id_for = |input: &[u8]| -> String {
        digest::digest(&digest::SHA256, input)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let legacy_id = id_for(settings.as_os_str().as_encoded_bytes());
    let legacy = settings.with_file_name(format!(".lauren-history-{legacy_id}-{name}.sqlite"));
    let key = Zeroizing::new(lauren::config::credential(name, &retention.key_env)?);
    if legacy.exists() {
        return Archive::open_with_namespace(
            &legacy,
            legacy.as_os_str().as_encoded_bytes(),
            &key,
            retention.days,
        );
    }
    let id = id_for(filename.as_encoded_bytes());
    let path = settings.with_file_name(format!(".lauren-history-{id}-{name}.sqlite"));
    Archive::open(&path, &key, retention.days)
}
