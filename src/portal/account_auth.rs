//! Optional single-owner login, a second gate in front of the existing portal.
//!
//! Keep the DB on private local storage, behind the existing network/Access
//! boundary. In particular, a permanent three-strike lockout on an exposed
//! login form would let anyone who knew the username disable the owner. The
//! HTTP layer must validate Origin and bound concurrency before scheduling
//! password work. No portal route can re-enable a locked account.
//!
//! Linux operator recovery (with the portal stopped, in the private account DB):
//! UPDATE owner SET enabled=1, failed_attempts=0 WHERE id=1;
//! This never restores prior sessions. Do not reset the owner or import its DB
//! as part of profile backup/restore; it protects the entire portal workspace.

use anyhow::{Context, Result, ensure};
use rand::SecureRandom;
use ring::{digest, hmac, pbkdf2, rand};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    num::NonZeroU32,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub(super) const SESSION_MAX_AGE_SECS: u64 = 8 * 60 * 60;
const MAX_SESSIONS: i64 = 32;
const MAX_FAILED_ATTEMPTS: i64 = 3;
// Version 1: PBKDF2-HMAC-SHA256, 600,000 iterations, 128-bit random salt,
// 256-bit digest. Version is schema-owned, never taken from HTTP input.
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const MAX_PASSWORD_BYTES: usize = 512;
const BOOTSTRAP_DOMAIN: &[u8] = b"lauren/owner-enrollment/v1";

pub(super) struct BootstrapKey(hmac::Tag);

impl BootstrapKey {
    pub(super) fn from_file(path: &Path) -> Result<Self> {
        let path = private_path(path)?;
        use rustix::fs::{Mode, OFlags, open};
        let file = File::from(open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        check_file(&file.metadata()?)?;
        let mut contents = Zeroizing::new(Vec::with_capacity(67));
        file.take(67).read_to_end(&mut contents)?;
        let encoded = contents.strip_suffix(b"\n").unwrap_or(&contents);
        ensure!(
            decode_hex(encoded).is_some(),
            "Owner enrollment file must contain a random 32-byte hexadecimal code."
        );
        let key = hmac::Key::new(hmac::HMAC_SHA256, encoded);
        Ok(Self(hmac::sign(&key, BOOTSTRAP_DOMAIN)))
    }

    fn accepts(&self, supplied: &str) -> bool {
        if decode_hex(supplied.as_bytes()).is_none() {
            return false;
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, supplied.as_bytes());
        hmac::verify(&key, BOOTSTRAP_DOMAIN, self.0.as_ref()).is_ok()
    }
}

pub(super) struct AccountStore {
    path: PathBuf,
}

impl AccountStore {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let path = private_path(path)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => check_file(&file.metadata()?)?,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
        let store = Self { path };
        let mut conn = store.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        match version {
            0 => tx.execute_batch(
                "CREATE TABLE owner (
                    id INTEGER PRIMARY KEY CHECK(id=1),
                    username TEXT NOT NULL,
                    password_salt BLOB NOT NULL CHECK(length(password_salt)=16),
                    password_hash BLOB NOT NULL CHECK(length(password_hash)=32),
                    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
                    failed_attempts INTEGER NOT NULL DEFAULT 0 CHECK(failed_attempts BETWEEN 0 AND 3)
                ) STRICT;
                CREATE TABLE sessions (
                    digest BLOB PRIMARY KEY NOT NULL CHECK(length(digest)=32),
                    owner_id INTEGER NOT NULL CHECK(owner_id=1) REFERENCES owner(id),
                    expires INTEGER NOT NULL
                ) STRICT;
                PRAGMA user_version=1;",
            )?,
            1 => (),
            _ => anyhow::bail!("Unsupported owner account database version."),
        }
        tx.commit()?;
        Ok(store)
    }

    fn connect(&self) -> Result<Connection> {
        // Validate every open. Neither the DB nor its temporary journal is
        // ever shared with another account/namespace or public directory.
        ensure!(
            private_path(&self.path)? == self.path,
            "Account path changed."
        );
        check_file(&fs::symlink_metadata(&self.path)?)?;
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(250))?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;
             PRAGMA secure_delete=ON; PRAGMA temp_store=MEMORY;",
        )?;
        Ok(conn)
    }

    pub(super) fn has_owner(&self) -> Result<bool> {
        self.connect()?
            .query_row("SELECT EXISTS(SELECT 1 FROM owner WHERE id=1)", [], |row| {
                row.get(0)
            })
            .map_err(Into::into)
    }

    /// Returns a newly issued session only for successful one-time enrollment.
    /// Do not expose which part of enrollment failed on the wire.
    pub(super) fn register(
        &self,
        bootstrap: &BootstrapKey,
        supplied_setup_code: &str,
        username: &str,
        password: &str,
    ) -> Result<Option<String>> {
        let Some(username) = normalized_username(username) else {
            return Ok(None);
        };
        if !bootstrap.accepts(supplied_setup_code)
            || !valid_new_password(password)
            || self.has_owner()?
        {
            return Ok(None);
        }
        let salt = random::<16>()?;
        let mut hash = Zeroizing::new([0u8; 32]);
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &salt,
            password.as_bytes(),
            &mut *hash,
        );
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "INSERT INTO owner (id,username,password_salt,password_hash) VALUES(1,?1,?2,?3)
             ON CONFLICT(id) DO NOTHING",
            params![username, &salt[..], &hash[..]],
        )? != 1
        {
            return Ok(None);
        }
        let session = issue_session(&tx, epoch()?)?;
        tx.commit()?;
        Ok(Some(session))
    }

    /// Unknown, incorrect, and locked credentials all return None. Work is
    /// deliberately similar for unknown and known accounts, and the DB write
    /// lock is acquired only after the password KDF.
    pub(super) fn login(&self, username: &str, password: &str) -> Result<Option<String>> {
        let username = normalized_username(username);
        let mut conn = self.connect()?;
        let credential = conn
            .query_row(
                "SELECT password_salt,password_hash FROM owner WHERE id=1 AND username=?1",
                [username.as_deref()],
                |row| {
                    Ok((
                        row.get::<_, [u8; 16]>(0)?,
                        Zeroizing::new(row.get::<_, [u8; 32]>(1)?),
                    ))
                },
            )
            .optional()?;
        let dummy = ([0u8; 16], Zeroizing::new([0u8; 32]));
        let (salt, hash) = credential.as_ref().unwrap_or(&dummy);
        let bounded = if password.len() <= MAX_PASSWORD_BYTES {
            password.as_bytes()
        } else {
            b""
        };
        let matches = pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            salt,
            bounded,
            &hash[..],
        )
        .is_ok()
            && !bounded.is_empty();
        let (Some(username), Some((salt, hash))) = (username, credential) else {
            return Ok(None);
        };

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Compare the computed credential's row with the current row so an
        // operator changing state during the KDF never creates a stale session.
        let failed: Option<i64> = tx
            .query_row(
                "SELECT failed_attempts FROM owner WHERE id=1 AND username=?1 AND enabled=1
             AND password_salt=?2 AND password_hash=?3",
                params![username, &salt[..], &hash[..]],
                |row| row.get(0),
            )
            .optional()?;
        let Some(failed) = failed else {
            return Ok(None);
        };
        let session = if matches {
            tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
            Some(issue_session(&tx, epoch()?)?)
        } else {
            let failures = (failed + 1).min(MAX_FAILED_ATTEMPTS);
            let enabled = failures < MAX_FAILED_ATTEMPTS;
            tx.execute(
                "UPDATE owner SET failed_attempts=?1, enabled=?2 WHERE id=1",
                params![failures, enabled],
            )?;
            if !enabled {
                tx.execute("DELETE FROM sessions WHERE owner_id=1", [])?;
            }
            None
        };
        tx.commit()?;
        Ok(session)
    }

    pub(super) fn authenticate(&self, session: &str) -> Result<bool> {
        let Some(hash) = session_hash(session) else {
            return Ok(false);
        };
        self.connect()?
            .query_row(
                "SELECT EXISTS(
                SELECT 1 FROM sessions JOIN owner ON owner.id=sessions.owner_id
                WHERE sessions.digest=?1 AND sessions.expires > ?2 AND owner.enabled=1
            )",
                params![hash.as_ref(), epoch()?],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(super) fn logout(&self, session: &str) -> Result<()> {
        if let Some(hash) = session_hash(session) {
            self.connect()?
                .execute("DELETE FROM sessions WHERE digest=?1", [hash.as_ref()])?;
        }
        Ok(())
    }
}

fn issue_session(tx: &Transaction<'_>, now: i64) -> Result<String> {
    let token = Zeroizing::new(random::<32>()?);
    let hash = digest::digest(&digest::SHA256, &*token);
    tx.execute("DELETE FROM sessions WHERE expires <= ?1", [now])?;
    // Free a slot for the new login without an unbounded session table.
    tx.execute(
        "DELETE FROM sessions WHERE digest IN (
            SELECT digest FROM sessions ORDER BY expires DESC, digest DESC LIMIT -1 OFFSET ?1
         )",
        [MAX_SESSIONS - 1],
    )?;
    tx.execute(
        "INSERT INTO sessions(digest,owner_id,expires) VALUES(?1,1,?2)",
        params![
            hash.as_ref(),
            now.checked_add(SESSION_MAX_AGE_SECS as i64)
                .context("Invalid clock.")?
        ],
    )?;
    Ok(token.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn session_hash(session: &str) -> Option<digest::Digest> {
    let bytes = Zeroizing::new(decode_hex(session.as_bytes())?);
    Some(digest::digest(&digest::SHA256, &*bytes))
}

fn epoch() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("System randomness unavailable."))?;
    Ok(bytes)
}

fn decode_hex(value: &[u8]) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut output = [0u8; 32];
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    for (i, pair) in value.chunks_exact(2).enumerate() {
        output[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(output)
}

fn normalized_username(input: &str) -> Option<String> {
    ((2..=48).contains(&input.len())
        && input.as_bytes()[0].is_ascii_alphanumeric()
        && input
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then(|| input.to_ascii_lowercase())
}

fn valid_new_password(input: &str) -> bool {
    input.len() <= MAX_PASSWORD_BYTES
        && (15..=128).contains(&input.chars().count())
        && !input.chars().any(char::is_control)
        && !input.trim().is_empty()
        && ![
            "123456789012345",
            "passwordpassword",
            "password123456789",
            "1234567890123456",
            "qwertyuiopasdfgh",
        ]
        .iter()
        .any(|weak| input.eq_ignore_ascii_case(weak))
}

fn private_path(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Owner account path must be absolute.");
    let original_parent = path.parent().context("Missing owner account directory.")?;
    let original_meta = fs::symlink_metadata(original_parent)?;
    let uid = rustix::process::geteuid().as_raw();
    ensure!(
        original_meta.is_dir() && original_meta.uid() == uid && original_meta.mode() & 0o077 == 0,
        "Owner account directory must be private and owned by the service."
    );
    let parent = original_parent.canonicalize()?;
    for ancestor in parent.ancestors() {
        let meta = fs::symlink_metadata(ancestor)?;
        ensure!(
            meta.is_dir() && (meta.uid() == 0 || meta.uid() == uid),
            "Owner account directory has an untrusted ancestor."
        );
        ensure!(
            meta.mode() & 0o022 == 0 || meta.mode() & 0o1000 != 0,
            "Owner account directory has a writable ancestor."
        );
    }
    Ok(parent.join(
        path.file_name()
            .context("Missing owner account filename.")?,
    ))
}

fn check_file(meta: &fs::Metadata) -> Result<()> {
    ensure!(
        meta.is_file()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0,
        "Owner account file must be private and owned by the service."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        sync::{Arc, Barrier},
        thread,
    };
    const CODE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const PASSWORD: &str = "fixture account passphrase";
    fn fixture() -> (tempfile::TempDir, AccountStore, BootstrapKey) {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let code = dir.path().join("bootstrap.key");
        fs::write(&code, format!("{CODE}\n")).unwrap();
        fs::set_permissions(&code, fs::Permissions::from_mode(0o600)).unwrap();
        let key = BootstrapKey::from_file(&code).unwrap();
        let store = AccountStore::open(&dir.path().join("owner.sqlite3")).unwrap();
        (dir, store, key)
    }

    fn state(store: &AccountStore) -> (bool, i64, i64) {
        store.connect().unwrap().query_row(
            "SELECT enabled, failed_attempts, (SELECT COUNT(*) FROM sessions) FROM owner WHERE id=1",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap()
    }

    #[test]
    fn owner_enrollment_lockout_restart_recovery_and_revocation() {
        let (dir, store, key) = fixture();
        assert!(!store.has_owner().unwrap());
        assert!(
            store
                .register(&key, &"0".repeat(64), "Owner", PASSWORD)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .register(&key, CODE, "bad\nname", PASSWORD)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .register(&key, CODE, "Owner", "passwordpassword")
                .unwrap()
                .is_none()
        );
        assert!(store.login("Owner", PASSWORD).unwrap().is_none());
        let first = store
            .register(&key, CODE, "Owner", PASSWORD)
            .unwrap()
            .unwrap();
        assert!(store.authenticate(&first).unwrap());
        let other = "other";
        assert!(
            store
                .register(&key, CODE, other, PASSWORD)
                .unwrap()
                .is_none()
        );
        assert!(store.login(other, PASSWORD).unwrap().is_none());
        assert_eq!(state(&store), (true, 0, 1));
        assert!(store.login("owner", "wrong password").unwrap().is_none());
        assert_eq!(state(&store), (true, 1, 1));
        let second = store.login("OWNER", PASSWORD).unwrap().unwrap();
        assert_ne!(first, second);
        assert_eq!(state(&store), (true, 0, 2));
        for failures in 1..=2 {
            assert!(store.login("owner", "wrong password").unwrap().is_none());
            assert_eq!(state(&store), (true, failures, 2));
        }
        assert!(store.authenticate(&first).unwrap());
        assert!(store.login("owner", "wrong password").unwrap().is_none());
        assert_eq!(state(&store), (false, 3, 0));
        assert!(store.login("owner", PASSWORD).unwrap().is_none());
        assert!(!store.authenticate(&first).unwrap());
        let store = AccountStore::open(&dir.path().join("owner.sqlite3")).unwrap();
        assert!(store.has_owner().unwrap());
        assert_eq!(state(&store), (false, 3, 0));
        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE owner SET enabled=1, failed_attempts=0 WHERE id=1",
                [],
            )
            .unwrap();
        assert!(!store.authenticate(&second).unwrap());
        let third = store.login("owner", PASSWORD).unwrap().unwrap();
        assert!(store.authenticate(&third).unwrap());
        store.logout(&third).unwrap();
        assert!(!store.authenticate(&third).unwrap());
        let fourth = store.login("owner", PASSWORD).unwrap().unwrap();
        let stored = store
            .connect()
            .unwrap()
            .query_row("SELECT digest FROM sessions", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .unwrap();
        assert_ne!(stored, decode_hex(fourth.as_bytes()).unwrap().to_vec());
        store
            .connect()
            .unwrap()
            .execute("UPDATE sessions SET expires=0", [])
            .unwrap();
        assert!(!store.authenticate(&fourth).unwrap());
    }

    #[test]
    fn concurrent_registration_and_wrong_passwords_cannot_skip_the_limit() {
        let (_dir, store, key) = fixture();
        let store = Arc::new(store);
        let key = Arc::new(key);
        let barrier = Arc::new(Barrier::new(2));
        let registrations = ["owner-one", "owner-two"].map(|username| {
            let (store, key, barrier) = (store.clone(), key.clone(), barrier.clone());
            thread::spawn(move || {
                barrier.wait();
                (
                    username,
                    store.register(&key, CODE, username, PASSWORD).unwrap(),
                )
            })
        });
        let accepted = registrations
            .into_iter()
            .filter_map(|t| {
                let (username, session) = t.join().unwrap();
                session.map(|s| (username, s))
            })
            .collect::<Vec<_>>();
        assert_eq!(accepted.len(), 1);
        assert_eq!(state(&store), (true, 0, 1));
        let username = accepted[0].0;
        let barrier = Arc::new(Barrier::new(3));
        let failures = std::array::from_fn::<_, 3, _>(|_| {
            let (store, barrier) = (store.clone(), barrier.clone());
            thread::spawn(move || {
                barrier.wait();
                store.login(username, "wrong password").unwrap()
            })
        });
        for result in failures {
            assert!(result.join().unwrap().is_none());
        }
        assert_eq!(state(&store), (false, 3, 0));
        assert!(!store.authenticate(&accepted[0].1).unwrap());
    }

    #[test]
    fn refuses_public_files_symlinks_hardlinks_and_bad_setup_codes() {
        let (dir, store, _) = fixture();
        let code = dir.path().join("bootstrap.key");
        let alias = dir.path().join("other.key");
        symlink(&code, &alias).unwrap();
        assert!(BootstrapKey::from_file(&alias).is_err());
        fs::remove_file(&alias).unwrap();
        fs::hard_link(&code, &alias).unwrap();
        assert!(BootstrapKey::from_file(&code).is_err());
        fs::remove_file(&alias).unwrap();
        fs::set_permissions(&code, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(BootstrapKey::from_file(&code).is_err());
        fs::set_permissions(&code, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&code, "not a code").unwrap();
        assert!(BootstrapKey::from_file(&code).is_err());
        let db_alias = dir.path().join("alias.sqlite3");
        symlink(&store.path, &db_alias).unwrap();
        assert!(AccountStore::open(&db_alias).is_err());
        fs::set_permissions(&store.path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.has_owner().is_err());
        fs::set_permissions(&store.path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(store.has_owner().is_err());
    }

    #[test]
    fn bounded_session_storage_reaps_expired_and_keeps_the_new_session() {
        let (_dir, store, key) = fixture();
        let first = store
            .register(&key, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        let mut conn = store.connect().unwrap();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let now = epoch().unwrap();
        let mut newest = first;
        for offset in 1..=(MAX_SESSIONS + 1) {
            newest = issue_session(&tx, now + offset).unwrap();
        }
        tx.commit().unwrap();
        assert_eq!(state(&store), (true, 0, MAX_SESSIONS));
        assert!(store.authenticate(&newest).unwrap());
        assert!(!store.authenticate(&"0".repeat(64)).unwrap());
    }
}
