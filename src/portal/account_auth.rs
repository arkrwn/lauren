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

#[path = "owner_totp.rs"]
mod owner_totp;

use anyhow::{Context, Result, ensure};
pub(super) use owner_totp::TotpKey;
#[path = "team_auth.rs"]
pub(super) mod team;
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
// A concurrent owner write can briefly make connection setup or an IMMEDIATE
// transaction wait. Bound the wait so normal contention does not surface as
// a server error, while a stuck database still fails closed.
const ACCOUNT_DB_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
// Version 1: PBKDF2-HMAC-SHA256, 600,000 iterations, 128-bit random salt,
// 256-bit digest. Version is schema-owned, never taken from HTTP input.
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const MAX_PASSWORD_BYTES: usize = 512;
const BOOTSTRAP_DOMAIN: &[u8] = b"lauren/owner-enrollment/v1";

/// Prepare keys for the default loopback first-run portal. Do not regenerate
/// an existing site's MFA key if it was lost.
pub(super) fn prepare_local_browser_accounts(
    settings: &Path,
) -> Result<(PathBuf, PathBuf, PathBuf)> {
    use std::io::Write as _;
    use std::os::unix::fs::DirBuilderExt;
    let state = settings
        .parent()
        .context("Settings directory unavailable.")?
        .canonicalize()?;
    let state_name = state
        .file_name()
        .context("Settings directory needs a name.")?;
    let mut name = state_name.to_os_string();
    name.push(".accounts");
    let dir = state.with_file_name(name);
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let dir = private_path(&dir.join("owners.sqlite3"))?
        .parent()
        .context("Missing account directory.")?
        .to_path_buf();
    let bootstrap = dir.join("owner-setup-code");
    let totp = dir.join("owner-totp-key");
    for file in [&bootstrap, &totp] {
        if file.symlink_metadata().is_err() {
            ensure!(
                !dir.join("owners.sqlite3").exists(),
                "Account key missing; restore the original private key."
            );
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(file)
            {
                Ok(mut opened) => {
                    let key = Zeroizing::new(random::<32>()?);
                    let encoded =
                        Zeroizing::new(key.iter().map(|b| format!("{b:02x}")).collect::<String>());
                    writeln!(opened, "{}", encoded.as_str())?;
                    opened.sync_all()?;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
        }
        let _ = Zeroizing::new(read_private_hex_secret(file)?);
    }
    Ok((dir, bootstrap, totp))
}

pub(super) fn browser_claim(path: &Path) -> Result<Zeroizing<String>> {
    let code = Zeroizing::new(read_private_hex_secret(path)?);
    Ok(Zeroizing::new(
        code.iter().map(|b| format!("{b:02x}")).collect(),
    ))
}

pub(super) struct BootstrapKey(hmac::Tag);

impl BootstrapKey {
    pub(super) fn from_file(path: &Path) -> Result<Self> {
        let material = Zeroizing::new(read_private_hex_secret(path)?);
        let key = hmac::Key::new(hmac::HMAC_SHA256, &*material);
        Ok(Self(hmac::sign(&key, BOOTSTRAP_DOMAIN)))
    }

    pub(super) fn accepts(&self, supplied: &str) -> bool {
        let Some(material) = decode_hex(supplied.as_bytes()).map(Zeroizing::new) else {
            return false;
        };
        let key = hmac::Key::new(hmac::HMAC_SHA256, &*material);
        hmac::verify(&key, BOOTSTRAP_DOMAIN, self.0.as_ref()).is_ok()
    }
}

fn read_private_hex_secret(path: &Path) -> Result<[u8; 32]> {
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
    decode_hex(encoded).context("Owner key file must contain a random 32-byte hexadecimal key.")
}

pub(super) struct MfaProof<'a> {
    pub(super) key: &'a TotpKey,
    pub(super) code: &'a str,
}

const ENROLLMENT_LIFETIME_SECS: i64 = 600;
type PasswordCredential = ([u8; 16], Zeroizing<[u8; 32]>);

const PASSKEY_CHALLENGE_SECS: i64 = 300;
const PASSKEY_CHALLENGE_CAP: i64 = 16;
const PASSKEY_CREDENTIAL_CAP: usize = 65_536;
const PASSKEY_ENROLLMENT: i64 = 1;
const PASSKEY_SIGN_IN: i64 = 2;

/// Owner's passkey state for the isolated WebAuthn verifier. Never send these
/// stored bytes or the database-bound challenge state out as raw credentials.
pub(super) struct PasskeyAccount {
    pub(super) owner_handle: [u8; 16],
    pub(super) credential: Option<Vec<u8>>,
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
            1..=5 => (),
            _ => anyhow::bail!("Unsupported owner account database version."),
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE owner_totp (
                    id INTEGER PRIMARY KEY CHECK(id=1) REFERENCES owner(id),
                    scope BLOB NOT NULL CHECK(length(scope)=16),
                    sealed BLOB NOT NULL CHECK(length(sealed)=49),
                    last_step INTEGER NOT NULL CHECK(last_step>=0)
                 ) STRICT;
                 CREATE TABLE owner_totp_pending (
                    id INTEGER PRIMARY KEY CHECK(id=1) REFERENCES owner(id),
                    session_digest BLOB NOT NULL REFERENCES sessions(digest) ON DELETE CASCADE,
                    scope BLOB NOT NULL CHECK(length(scope)=16),
                    sealed BLOB NOT NULL CHECK(length(sealed)=49),
                    expires INTEGER NOT NULL,
                    failed_attempts INTEGER NOT NULL DEFAULT 0 CHECK(failed_attempts BETWEEN 0 AND 2)
                 ) STRICT;
                 PRAGMA user_version=2;",
            )?;
        }
        if version < 3 {
            tx.execute_batch(
                "CREATE TABLE owner_passkey (
                    id INTEGER PRIMARY KEY CHECK(id=1) REFERENCES owner(id),
                    owner_handle BLOB NOT NULL CHECK(length(owner_handle)=16),
                    revision BLOB NOT NULL CHECK(length(revision)=32),
                    credential BLOB CHECK(length(credential) BETWEEN 2 AND 65536)
                 ) STRICT;
                 CREATE TABLE owner_passkey_challenges (
                    digest BLOB PRIMARY KEY NOT NULL CHECK(length(digest)=32),
                    kind INTEGER NOT NULL CHECK(kind IN (1,2)),
                    session_digest BLOB REFERENCES sessions(digest) ON DELETE CASCADE,
                    revision BLOB NOT NULL CHECK(length(revision)=32),
                    expires INTEGER NOT NULL,
                    CHECK((kind=1 AND session_digest IS NOT NULL)
                        OR (kind=2 AND session_digest IS NULL))
                 ) STRICT;
                 PRAGMA user_version=3;",
            )?;
            if tx.query_row("SELECT EXISTS(SELECT 1 FROM owner WHERE id=1)", [], |row| {
                row.get::<_, bool>(0)
            })? {
                create_passkey_identity(&tx)?;
            }
        }
        if version < 4 {
            team::migrate(&tx)?;
        }
        if version < 5 {
            team::migrate_permissions(&tx)?;
        }
        team::ensure_workspace_permissions(&tx)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS owner_password_audit (
                id INTEGER PRIMARY KEY CHECK(id=1),
                changed_at INTEGER NOT NULL CHECK(changed_at>0)
            ) STRICT;",
        )?;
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
        conn.busy_timeout(ACCOUNT_DB_BUSY_TIMEOUT)?;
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

    /// Read only for startup checks or an already authenticated owner.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn totp_enabled(&self) -> Result<bool> {
        self.connect()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM owner_totp WHERE id=1)",
                [],
                |row| row.get(0),
            )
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
        let (salt, hash) = hash_password(password)?;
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
        create_passkey_identity(&tx)?;
        let now = epoch()?;
        record_password_change(&tx, now)?;
        let session = issue_session(&tx, now)?;
        tx.commit()?;
        Ok(Some(session))
    }

    /// Unknown, incorrect, and locked credentials all return None. Work is
    /// deliberately similar for unknown and known accounts, and the DB write
    /// lock is acquired only after the password KDF.
    #[cfg(test)]
    pub(super) fn login(&self, username: &str, password: &str) -> Result<Option<String>> {
        self.login_with_totp(username, password, None)
    }

    /// Password-only adapters fail closed once MFA is enrolled. An adapter may
    /// supply both credentials in one request; no usable provisional session is issued.
    #[cfg(test)]
    pub(super) fn login_with_totp(
        &self,
        username: &str,
        password: &str,
        proof: Option<MfaProof<'_>>,
    ) -> Result<Option<String>> {
        Ok(
            match self.browser_password_login(username, password, proof, false, true)? {
                PasswordLogin::Session(token) => Some(token),
                _ => None,
            },
        )
    }
    pub(super) fn browser_password_login(
        &self,
        username: &str,
        password: &str,
        proof: Option<MfaProof<'_>>,
        use_passkey: bool,
        issue: bool,
    ) -> Result<PasswordLogin> {
        let username = normalized_username(username);
        let mut conn = self.connect()?;
        let credential = conn
            .query_row(
                "SELECT password_salt,password_hash FROM owner WHERE id=1 AND username=?1",
                [username.as_deref()],
                |row| Ok((row.get(0)?, Zeroizing::new(row.get(1)?))),
            )
            .optional()?;
        let dummy = ([0u8; 16], Zeroizing::new([0u8; 32]));
        let matches = verify_password(password, credential.as_ref().unwrap_or(&dummy));
        let (Some(username), Some(credential)) = (username, credential) else {
            return Ok(PasswordLogin::Rejected);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(failed) = current_failures(&tx, &username, &credential)? else {
            return Ok(PasswordLogin::Rejected);
        };
        let result = if !matches {
            record_failure(&tx, failed)?;
            PasswordLogin::Rejected
        } else {
            let totp = active_totp(&tx)?.is_some();
            let passkey = use_passkey && has_passkey(&tx)?;
            if !issue || ((totp || passkey) && (proof.is_none() || !totp)) {
                if totp || passkey {
                    PasswordLogin::Factor { totp, passkey }
                } else {
                    PasswordLogin::Rejected
                }
            } else if verify_active_totp(&tx, &username, proof, failed, now)? {
                tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
                PasswordLogin::Session(issue_session(&tx, now)?)
            } else {
                PasswordLogin::Rejected
            }
        };
        tx.commit()?;
        Ok(result)
    }

    /// Rotate the owner password after validating the session, a fresh current
    /// password and, when enabled, a fresh MFA code. Revoke every old session.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn change_password(
        &self,
        session: &str,
        current: &str,
        new: &str,
        proof: Option<MfaProof<'_>>,
    ) -> Result<Option<String>> {
        if !valid_new_password(new) || current == new {
            return Ok(None);
        }
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, current)? else {
            return Ok(None);
        };
        // The expensive KDF is completed before SQLite's write lock.
        let replacement = owner.matches.then(|| hash_password(new)).transpose()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(failed) = owner.confirm(&tx, now)? else {
            tx.commit()?;
            return Ok(None);
        };
        if !verify_active_totp(&tx, &owner.username, proof, failed, now)? {
            tx.commit()?;
            return Ok(None);
        }
        let (salt, hash) = replacement.context("Password verification state missing.")?;
        tx.execute(
            "UPDATE owner SET password_salt=?1, password_hash=?2, failed_attempts=0 WHERE id=1",
            params![&salt[..], &hash[..]],
        )?;
        record_password_change(&tx, now)?;
        let token = rotate_sessions(&tx, now)?;
        tx.commit()?;
        Ok(Some(token))
    }

    pub(super) fn terminal_step_up(
        &self,
        session: &str,
        password: &str,
        proof: MfaProof<'_>,
    ) -> Result<bool> {
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, password)? else {
            return Ok(false);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(failures) = owner.confirm(&tx, now)? else {
            tx.commit()?;
            return Ok(false);
        };
        let valid = active_totp(&tx)?.is_some()
            && verify_active_totp(&tx, &owner.username, Some(proof), failures, now)?;
        if valid {
            tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
        }
        tx.commit()?;
        Ok(valid)
    }

    pub(super) fn password_changed_at(&self) -> Result<Option<i64>> {
        Ok(self
            .connect()?
            .query_row(
                "SELECT changed_at FROM owner_password_audit WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Stage one setup secret bound to this live session for ten minutes.
    /// The Base32 secret is returned once; serve it only under no-store.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn begin_totp(
        &self,
        session: &str,
        current: &str,
        key: &TotpKey,
    ) -> Result<Option<Zeroizing<String>>> {
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, current)? else {
            return Ok(None);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        if owner.confirm(&tx, now)?.is_none() || active_totp(&tx)?.is_some() {
            tx.commit()?;
            return Ok(None);
        }
        let seed = owner_totp::new_seed()?;
        let scope = random::<16>()?;
        let sealed = key.seal(
            &seed,
            &aad(&owner.username, &scope, Some(owner.digest.as_ref())),
        )?;
        tx.execute(
            "INSERT INTO owner_totp_pending(id,session_digest,scope,sealed,expires) VALUES(1,?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET session_digest=excluded.session_digest,scope=excluded.scope,
                sealed=excluded.sealed,expires=excluded.expires,failed_attempts=0",
            params![owner.digest.as_ref(), &scope[..], sealed, now + ENROLLMENT_LIFETIME_SECS],
        )?;
        tx.commit()?;
        Ok(Some(owner_totp::base32(&seed)))
    }

    /// Consume the enrollment code, enable MFA, and revoke all earlier sessions.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn confirm_totp(
        &self,
        session: &str,
        current: &str,
        proof: MfaProof<'_>,
    ) -> Result<Option<String>> {
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, current)? else {
            return Ok(None);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        if owner.confirm(&tx, now)?.is_none() || active_totp(&tx)?.is_some() {
            tx.commit()?;
            return Ok(None);
        }
        let pending = tx
            .query_row(
                "SELECT scope,sealed,failed_attempts FROM owner_totp_pending
             WHERE id=1 AND session_digest=?1 AND expires>?2",
                params![owner.digest.as_ref(), now],
                |row| {
                    Ok((
                        row.get::<_, [u8; 16]>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((scope, sealed, tries)) = pending else {
            return Ok(None);
        };
        let seed = proof.key.open(
            &sealed,
            &aad(&owner.username, &scope, Some(owner.digest.as_ref())),
        )?;
        let Some(step) = owner_totp::matching_step(&seed, proof.code, now, None) else {
            if tries >= 2 {
                tx.execute("DELETE FROM owner_totp_pending WHERE id=1", [])?;
            } else {
                tx.execute(
                    "UPDATE owner_totp_pending SET failed_attempts=failed_attempts+1 WHERE id=1",
                    [],
                )?;
            }
            tx.commit()?;
            return Ok(None);
        };
        let sealed = proof.key.seal(&seed, &aad(&owner.username, &scope, None))?;
        tx.execute(
            "INSERT INTO owner_totp(id,scope,sealed,last_step) VALUES(1,?1,?2,?3)",
            params![&scope[..], sealed, step],
        )?;
        tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
        let token = rotate_sessions(&tx, now)?;
        tx.commit()?;
        Ok(Some(token))
    }

    /// Disable MFA only with both credentials; there is no web recovery bypass.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn disable_totp(
        &self,
        session: &str,
        current: &str,
        proof: MfaProof<'_>,
    ) -> Result<Option<String>> {
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, current)? else {
            return Ok(None);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(failed) = owner.confirm(&tx, now)? else {
            tx.commit()?;
            return Ok(None);
        };
        if active_totp(&tx)?.is_none()
            || !verify_active_totp(&tx, &owner.username, Some(proof), failed, now)?
        {
            tx.commit()?;
            return Ok(None);
        }
        tx.execute("DELETE FROM owner_totp WHERE id=1", [])?;
        tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
        let token = rotate_sessions(&tx, now)?;
        tx.commit()?;
        Ok(Some(token))
    }

    /// Owner settings only; never expose raw serialized credential material
    /// without selecting its explicit public application fields on the caller side.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn passkey_account(&self, session: &str) -> Result<Option<PasskeyAccount>> {
        let Some(digest) = session_hash(session) else {
            return Ok(None);
        };
        self.connect()?
            .query_row(
                "SELECT p.owner_handle,p.credential FROM owner_passkey p
             JOIN owner o ON o.id=p.id JOIN sessions s ON s.owner_id=o.id
             WHERE o.id=1 AND o.enabled=1 AND s.digest=?1 AND s.expires>?2",
                params![digest.as_ref(), epoch()?],
                |row| {
                    Ok(PasskeyAccount {
                        owner_handle: row.get(0)?,
                        credential: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Stage exactly one recent attempt for this session. Fresh password is
    /// mandatory and an active TOTP must provide a fresh unreplayed code.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn begin_passkey_enrollment(
        &self,
        session: &str,
        password: &str,
        proof: Option<MfaProof<'_>>,
    ) -> Result<Option<([u8; 32], PasskeyAccount)>> {
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, password)? else {
            return Ok(None);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(failed) = owner.confirm(&tx, now)? else {
            tx.commit()?;
            return Ok(None);
        };
        if !verify_active_totp(&tx, &owner.username, proof, failed, now)? {
            tx.commit()?;
            return Ok(None);
        }
        let Some((account, revision)) = passkey_current(&tx)? else {
            anyhow::bail!("Owner passkey identity unavailable.");
        };
        tx.execute(
            "DELETE FROM owner_passkey_challenges WHERE kind=?1 AND session_digest=?2",
            params![PASSKEY_ENROLLMENT, owner.digest.as_ref()],
        )?;
        let challenge = issue_passkey_challenge(
            &tx,
            PASSKEY_ENROLLMENT,
            Some(owner.digest.as_ref()),
            &revision,
            now,
        )?;
        tx.commit()?;
        Ok(challenge.map(|nonce| (nonce, account)))
    }

    /// Accept only data emitted by the verifier which consumed the *same*
    /// nonce. The caller must never supply this from a raw HTTP body. The
    /// session and the state observed before verification are checked again
    /// under the same transaction that replaces the credential.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn commit_passkey_enrollment(
        &self,
        session: &str,
        enrollment: [u8; 32],
        verified_credential: &[u8],
    ) -> Result<Option<String>> {
        let Some(digest) = session_hash(session) else {
            return Ok(None);
        };
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let revision = consume_passkey_challenge(
            &tx,
            PASSKEY_ENROLLMENT,
            enrollment,
            Some(digest.as_ref()),
            now,
        )?;
        let session = if let Some(revision) = revision
            && valid_passkey_blob(verified_credential)
            && session_live(&tx, digest.as_ref(), now)?
            && append_passkey(&tx, &revision, verified_credential)?
        {
            tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
            Some(rotate_sessions(&tx, now)?)
        } else {
            None
        };
        tx.commit()?;
        Ok(session)
    }

    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    #[cfg(test)]
    pub(super) fn remove_passkey(
        &self,
        session: &str,
        password: &str,
        proof: Option<MfaProof<'_>>,
    ) -> Result<Option<String>> {
        self.remove_passkey_by_id(session, password, proof, None)
    }

    pub(super) fn remove_passkey_by_id(
        &self,
        session: &str,
        password: &str,
        proof: Option<MfaProof<'_>>,
        key_id: Option<&str>,
    ) -> Result<Option<String>> {
        let mut conn = self.connect()?;
        let Some(owner) = lookup_owner_session(&conn, session, password)? else {
            return Ok(None);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(failed) = owner.confirm(&tx, now)? else {
            tx.commit()?;
            return Ok(None);
        };
        let Some((account, revision)) = passkey_current(&tx)? else {
            return Ok(None);
        };
        if account.credential.is_none()
            || !verify_active_totp(&tx, &owner.username, proof, failed, now)?
        {
            tx.commit()?;
            return Ok(None);
        }
        let replacement = if let Some(key_id) = key_id {
            let mut records = account.records()?;
            let before = records.len();
            records.retain(|record| record.public_id() != key_id);
            if before == records.len() {
                return Ok(None);
            }
            encode_passkeys(&records)?
        } else {
            // Compatibility for the old remove endpoint: never erase several keys.
            if account.records().is_ok_and(|records| records.len() > 1) {
                return Ok(None);
            }
            None
        };
        if !write_passkey_cas(&tx, &revision, replacement.as_deref())? {
            return Ok(None);
        }
        tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
        let session = rotate_sessions(&tx, now)?;
        tx.commit()?;
        Ok(Some(session))
    }

    /// Begin a username-less passkey authentication attempt, with a pinned
    /// credential revision to defeat counter races or remove/re-enroll ABA.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn begin_passkey_sign_in(&self) -> Result<Option<([u8; 32], PasskeyAccount)>> {
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((account, revision)) = passkey_current(&tx)? else {
            return Ok(None);
        };
        if account.credential.is_none() {
            return Ok(None);
        }
        let challenge = issue_passkey_challenge(&tx, PASSKEY_SIGN_IN, None, &revision, epoch()?)?;
        tx.commit()?;
        Ok(challenge.map(|nonce| (nonce, account)))
    }

    /// Load the credential pinned by this still-live pre-auth challenge.
    /// Revalidate the row and consume under the completion transaction too.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn passkey_sign_in_account(
        &self,
        challenge: [u8; 32],
    ) -> Result<Option<PasskeyAccount>> {
        let token = passkey_challenge_digest(&challenge);
        self.connect()?
            .query_row(
                "SELECT p.owner_handle,p.credential FROM owner_passkey p JOIN owner o ON o.id=p.id
             JOIN owner_passkey_challenges c ON c.revision=p.revision
             WHERE p.id=1 AND o.enabled=1 AND p.credential IS NOT NULL
                   AND c.digest=?1 AND c.kind=?2 AND c.expires>?3",
                params![token.as_ref(), PASSKEY_SIGN_IN, epoch()?],
                |row| {
                    Ok(PasskeyAccount {
                        owner_handle: row.get(0)?,
                        credential: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Only call after UV-required discoverable WebAuthn verification for the
    /// exact pinned credential and binding. This never trusts a posted key,
    /// assertion, credential handle, boolean or externally supplied session.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn commit_passkey_sign_in(
        &self,
        challenge: [u8; 32],
        verified_updated_credential: &[u8],
    ) -> Result<Option<String>> {
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let revision = consume_passkey_challenge(&tx, PASSKEY_SIGN_IN, challenge, None, now)?;
        let session = if let Some(revision) = revision
            && valid_passkey_blob(verified_updated_credential)
            && let Some((current, current_revision)) = passkey_current(&tx)?
            && current_revision == revision
            && let Some(stored) = current.credential
        {
            let replacement = if stored.first() == Some(&b'[') {
                let mut records: Vec<super::owner_passkey::StoredPasskey> =
                    serde_json::from_slice(&stored)?;
                let verified: super::owner_passkey::StoredPasskey =
                    serde_json::from_slice(verified_updated_credential)?;
                let Some(slot) = records
                    .iter_mut()
                    .find(|record| record.credential_id() == verified.credential_id())
                else {
                    return Ok(None);
                };
                *slot = verified;
                encode_passkeys(&records)?.context("Missing passkeys.")?
            } else {
                verified_updated_credential.to_vec()
            };
            if stored == replacement || write_passkey_cas(&tx, &revision, Some(&replacement))? {
                tx.execute("UPDATE owner SET failed_attempts=0 WHERE id=1", [])?;
                Some(issue_session(&tx, now)?)
            } else {
                None
            }
        } else {
            None
        };
        tx.commit()?;
        Ok(session)
    }

    /// Invalid verification consumes the attempt too. Do not allow another
    /// authenticated session to cancel an enrollment it did not initiate.
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(super) fn discard_passkey_challenge(
        &self,
        challenge: [u8; 32],
        session: Option<&str>,
    ) -> Result<()> {
        let digest = passkey_challenge_digest(&challenge);
        let (kind, owner_session) = match session {
            None => (PASSKEY_SIGN_IN, None),
            Some(value) => {
                let Some(session) = session_hash(value) else {
                    return Ok(());
                };
                (PASSKEY_ENROLLMENT, Some(session))
            }
        };
        self.connect()?.execute(
            "DELETE FROM owner_passkey_challenges WHERE digest=?1 AND kind=?2 AND session_digest IS ?3",
            params![digest.as_ref(), kind, owner_session.as_ref().map(|d| d.as_ref())],
        )?;
        Ok(())
    }

    pub(super) fn workspace_protected_directory(&self) -> &std::path::Path {
        self.path
            .parent()
            .expect("validated account path always has a parent")
    }

    /// Audit actor lookup only; this does not grant access to any route.
    pub(super) fn audit_actor(&self, session: &str) -> Result<Option<(&'static str, String)>> {
        let Some(hash) = session_hash(session) else {
            return Ok(None);
        };
        let now = epoch()?;
        let owner = self
            .connect()?
            .query_row(
                "SELECT owner.username FROM sessions JOIN owner ON owner.id=sessions.owner_id
             WHERE sessions.digest=?1 AND sessions.expires>?2 AND owner.enabled=1",
                params![hash.as_ref(), now],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if let Some(username) = owner {
            // Owner sign-in is independent of factor enrollment; privileged
            // team writes recheck the enrolled factor inside their transaction.
            return Ok(Some(("owner_account", username)));
        }
        Ok(self.member(session)?.map(|m| {
            (
                match m.phase {
                    0 => "member_password_setup",
                    1 => "member_mfa_setup",
                    _ => "member",
                },
                m.username,
            )
        }))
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

fn hash_password(password: &str) -> Result<PasswordCredential> {
    let salt = random::<16>()?;
    let mut hash = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        &salt,
        password.as_bytes(),
        &mut *hash,
    );
    Ok((salt, hash))
}

fn verify_password(password: &str, (salt, hash): &PasswordCredential) -> bool {
    let bounded = if password.len() <= MAX_PASSWORD_BYTES {
        password.as_bytes()
    } else {
        b""
    };
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        salt,
        bounded,
        &hash[..],
    )
    .is_ok()
        && !bounded.is_empty()
}

fn current_failures(
    tx: &Transaction<'_>,
    username: &str,
    (salt, hash): &PasswordCredential,
) -> Result<Option<i64>> {
    // Reject stale verifications if an operator or another request rotated
    // the password during the expensive KDF.
    tx.query_row(
        "SELECT failed_attempts FROM owner WHERE id=1 AND username=?1 AND enabled=1
         AND password_salt=?2 AND password_hash=?3",
        params![username, &salt[..], &hash[..]],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

fn record_failure(tx: &Transaction<'_>, previous: i64) -> Result<()> {
    let failures = (previous + 1).min(MAX_FAILED_ATTEMPTS);
    let enabled = failures < MAX_FAILED_ATTEMPTS;
    tx.execute(
        "UPDATE owner SET failed_attempts=?1, enabled=?2 WHERE id=1",
        params![failures, enabled],
    )?;
    if !enabled {
        tx.execute("DELETE FROM sessions WHERE owner_id=1", [])?;
        tx.execute("DELETE FROM owner_passkey_challenges", [])?;
    }
    Ok(())
}

struct SessionProof {
    username: String,
    digest: digest::Digest,
    credential: PasswordCredential,
    matches: bool,
}

impl SessionProof {
    fn confirm(&self, tx: &Transaction<'_>, now: i64) -> Result<Option<i64>> {
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE owner_id=1 AND digest=?1 AND expires>?2)",
            params![self.digest.as_ref(), now],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let Some(failed) = current_failures(tx, &self.username, &self.credential)? else {
            return Ok(None);
        };
        if self.matches {
            Ok(Some(failed))
        } else {
            record_failure(tx, failed)?;
            Ok(None)
        }
    }
}

fn lookup_owner_session(
    conn: &Connection,
    session: &str,
    password: &str,
) -> Result<Option<SessionProof>> {
    let Some(digest) = session_hash(session) else {
        return Ok(None);
    };
    let owner = conn
        .query_row(
            "SELECT owner.username, owner.password_salt, owner.password_hash
         FROM sessions JOIN owner ON owner.id=sessions.owner_id
         WHERE sessions.digest=?1 AND sessions.expires>?2 AND owner.enabled=1",
            params![digest.as_ref(), epoch()?],
            |row| Ok((row.get(0)?, (row.get(1)?, Zeroizing::new(row.get(2)?)))),
        )
        .optional()?;
    Ok(owner.map(|(username, credential)| SessionProof {
        username,
        digest,
        matches: verify_password(password, &credential),
        credential,
    }))
}

struct ActiveTotp {
    scope: [u8; 16],
    sealed: Vec<u8>,
    last_step: i64,
}

pub(super) enum PasswordLogin {
    Rejected,
    Registered,
    Factor { totp: bool, passkey: bool },
    Session(String),
}
fn has_passkey(tx: &Transaction<'_>) -> Result<bool> {
    Ok(passkey_current(tx)?.is_some_and(|(p, _)| p.credential.is_some()))
}
pub(super) fn owner_factor_enrolled(tx: &Transaction<'_>) -> Result<bool> {
    Ok(active_totp(tx)?.is_some() || has_passkey(tx)?)
}
fn active_totp(tx: &Transaction<'_>) -> Result<Option<ActiveTotp>> {
    tx.query_row(
        "SELECT scope,sealed,last_step FROM owner_totp WHERE id=1",
        [],
        |row| {
            Ok(ActiveTotp {
                scope: row.get(0)?,
                sealed: row.get(1)?,
                last_step: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn aad(username: &str, scope: &[u8; 16], pending_session: Option<&[u8]>) -> Vec<u8> {
    let domain: &[u8] = if pending_session.is_some() {
        b"lauren/owner-totp/pending/v1\0"
    } else {
        b"lauren/owner-totp/active/v1\0"
    };
    [
        domain,
        username.as_bytes(),
        &[0],
        scope,
        pending_session.unwrap_or(&[]),
    ]
    .concat()
}

fn verify_active_totp(
    tx: &Transaction<'_>,
    username: &str,
    proof: Option<MfaProof<'_>>,
    failed: i64,
    now: i64,
) -> Result<bool> {
    let Some(active) = active_totp(tx)? else {
        return Ok(true);
    };
    // An old browser or deployment without the operator key never authenticates.
    // Missing proof is not a bad-code attempt: the caller has not submitted a code.
    let Some(MfaProof { key, code }) = proof else {
        return Ok(false);
    };
    let seed = key.open(&active.sealed, &aad(username, &active.scope, None))?;
    let Some(step) = owner_totp::matching_step(&seed, code, now, Some(active.last_step)) else {
        record_failure(tx, failed)?;
        return Ok(false);
    };
    tx.execute("UPDATE owner_totp SET last_step=?1 WHERE id=1", [step])?;
    Ok(true)
}

fn create_passkey_identity(tx: &Transaction<'_>) -> Result<()> {
    let handle = random::<16>()?;
    let revision = random::<32>()?;
    tx.execute(
        "INSERT INTO owner_passkey(id,owner_handle,revision) VALUES(1,?1,?2)",
        params![&handle[..], &revision[..]],
    )?;
    Ok(())
}

fn passkey_current(tx: &Transaction<'_>) -> Result<Option<(PasskeyAccount, [u8; 32])>> {
    tx.query_row(
        "SELECT p.owner_handle,p.credential,p.revision FROM owner_passkey p
         JOIN owner o ON o.id=p.id WHERE o.id=1 AND o.enabled=1",
        [],
        |row| {
            Ok((
                PasskeyAccount {
                    owner_handle: row.get(0)?,
                    credential: row.get(1)?,
                },
                row.get(2)?,
            ))
        },
    )
    .optional()
    .map_err(Into::into)
}

fn record_password_change(tx: &Transaction<'_>, now: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO owner_password_audit(id,changed_at) VALUES(1,?1)
        ON CONFLICT(id) DO UPDATE SET changed_at=excluded.changed_at",
        [now],
    )?;
    Ok(())
}
fn encode_passkeys(records: &[super::owner_passkey::StoredPasskey]) -> Result<Option<Vec<u8>>> {
    let result = match records {
        [] => return Ok(None),
        [one] => serde_json::to_vec(one)?,
        many => serde_json::to_vec(many)?,
    };
    anyhow::ensure!(
        result.len() <= PASSKEY_CREDENTIAL_CAP,
        "Passkey storage limit."
    );
    Ok(Some(result))
}
impl PasskeyAccount {
    pub(super) fn records(&self) -> Result<Vec<super::owner_passkey::StoredPasskey>> {
        let Some(bytes) = self.credential.as_deref() else {
            return Ok(vec![]);
        };
        if bytes.first() == Some(&b'[') {
            Ok(serde_json::from_slice(bytes)?)
        } else {
            Ok(vec![serde_json::from_slice(bytes)?])
        }
    }
}
fn append_passkey(tx: &Transaction<'_>, previous: &[u8; 32], verified: &[u8]) -> Result<bool> {
    let Some((current, revision)) = passkey_current(tx)? else {
        return Ok(false);
    };
    if &revision != previous {
        return Ok(false);
    }
    if current.credential.is_none() {
        return write_passkey_cas(tx, previous, Some(verified));
    }
    let key: super::owner_passkey::StoredPasskey = serde_json::from_slice(verified)?;
    let mut records = current.records()?;
    if records.len() >= 16
        || records
            .iter()
            .any(|record| record.credential_id() == key.credential_id())
    {
        return Ok(false);
    }
    records.push(key);
    let all = encode_passkeys(&records)?;
    write_passkey_cas(tx, previous, all.as_deref())
}

fn valid_passkey_blob(blob: &[u8]) -> bool {
    blob.len() >= 2
        && blob.len() <= PASSKEY_CREDENTIAL_CAP
        && matches!(
            serde_json::from_slice::<serde_json::Value>(blob),
            Ok(serde_json::Value::Object(_))
        )
}

fn write_passkey_cas(
    tx: &Transaction<'_>,
    previous: &[u8; 32],
    credential: Option<&[u8]>,
) -> Result<bool> {
    let revision = random::<32>()?;
    Ok(tx.execute(
        "UPDATE owner_passkey SET credential=?1, revision=?2 WHERE id=1 AND revision=?3
         AND EXISTS(SELECT 1 FROM owner WHERE id=1 AND enabled=1)",
        params![credential, &revision[..], &previous[..]],
    )? == 1)
}

fn passkey_challenge_digest(challenge: &[u8; 32]) -> digest::Digest {
    digest::digest(&digest::SHA256, challenge)
}

fn issue_passkey_challenge(
    tx: &Transaction<'_>,
    kind: i64,
    session: Option<&[u8]>,
    revision: &[u8; 32],
    now: i64,
) -> Result<Option<[u8; 32]>> {
    tx.execute(
        "DELETE FROM owner_passkey_challenges WHERE expires<=?1 OR revision<>?2",
        params![now, &revision[..]],
    )?;
    let total = tx.query_row(
        "SELECT COUNT(*) FROM owner_passkey_challenges WHERE kind=?1",
        [kind],
        |row| row.get::<_, i64>(0),
    )?;
    if total >= PASSKEY_CHALLENGE_CAP {
        return Ok(None);
    }
    let nonce = random::<32>()?;
    let digest = passkey_challenge_digest(&nonce);
    tx.execute(
        "INSERT INTO owner_passkey_challenges(digest,kind,session_digest,revision,expires)
         VALUES(?1,?2,?3,?4,?5)",
        params![
            digest.as_ref(),
            kind,
            session,
            &revision[..],
            now + PASSKEY_CHALLENGE_SECS
        ],
    )?;
    Ok(Some(nonce))
}

fn consume_passkey_challenge(
    tx: &Transaction<'_>,
    kind: i64,
    nonce: [u8; 32],
    session: Option<&[u8]>,
    now: i64,
) -> Result<Option<[u8; 32]>> {
    let digest = passkey_challenge_digest(&nonce);
    let revision = tx.query_row(
        "DELETE FROM owner_passkey_challenges WHERE digest=?1 AND kind=?2 AND session_digest IS ?3
         RETURNING revision,expires",
        params![digest.as_ref(), kind, session],
        |row| Ok((row.get(0)?,row.get::<_,i64>(1)?)),
    ).optional()?;
    Ok(revision.and_then(|(revision, expires)| (expires > now).then_some(revision)))
}

fn session_live(tx: &Transaction<'_>, session_digest: &[u8], now: i64) -> Result<bool> {
    tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM sessions JOIN owner ON owner.id=sessions.owner_id
            WHERE sessions.digest=?1 AND sessions.expires>?2 AND owner.enabled=1
        )",
        params![session_digest, now],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

fn rotate_sessions(tx: &Transaction<'_>, now: i64) -> Result<String> {
    // A pending MFA enrollment is tied to an old session and cascades away.
    tx.execute("DELETE FROM sessions WHERE owner_id=1", [])?;
    tx.execute("DELETE FROM owner_passkey_challenges", [])?;
    issue_session(tx, now)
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

#[cfg(test)]
thread_local! {
    static FIXTURE_EPOCH: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

fn epoch() -> Result<i64> {
    #[cfg(test)]
    if let Some(pinned) = FIXTURE_EPOCH.get() {
        return Ok(pinned);
    }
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
    for (i, pair) in value.as_chunks::<2>().0.iter().enumerate() {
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
        assert_eq!(
            store.audit_actor(&first).unwrap(),
            Some(("owner_account", "owner".to_owned())),
        );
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
    fn owner_status_waits_for_a_brief_exclusive_write() {
        use std::sync::mpsc::{RecvTimeoutError, channel};

        let (_dir, store, _) = fixture();
        let mut writer = store.connect().unwrap();
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .unwrap();
        let (started_tx, started_rx) = channel();
        let (done_tx, done_rx) = channel();
        let reader = thread::spawn(move || {
            started_tx.send(()).unwrap();
            done_tx.send(store.has_owner()).unwrap();
        });

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // The old 250ms budget returned SQLITE_BUSY here. Do not let the
        // writer go until the reader has had a chance to encounter that lock.
        let early = done_rx.recv_timeout(Duration::from_millis(400));
        tx.commit().unwrap();
        assert!(matches!(early, Err(RecvTimeoutError::Timeout)));
        assert!(
            !done_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap()
        );
        reader.join().unwrap();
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

    #[test]
    fn password_rotation_preserves_migrated_owner_and_revokes_every_old_session() {
        let (dir, store, key) = fixture();
        let first = store
            .register(&key, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        let other = store.login("owner", PASSWORD).unwrap().unwrap();
        store
            .connect()
            .unwrap()
            .execute_batch(
                "DROP TABLE owner_passkey_challenges; DROP TABLE owner_passkey;
                 DROP TABLE owner_totp_pending; DROP TABLE owner_totp;
                 DROP TABLE member_quota; DROP TABLE member_sessions; DROP TABLE members;
                 DROP TABLE account_groups; PRAGMA user_version=1;",
            )
            .unwrap();
        let path = dir.path().join("owner.sqlite3");
        let store = AccountStore::open(&path).unwrap();
        assert!(store.authenticate(&first).unwrap());
        assert!(
            store
                .change_password(&first, PASSWORD, PASSWORD, None)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .change_password(&first, "incorrect", "fixture replacement passphrase", None)
                .unwrap()
                .is_none()
        );
        assert_eq!(state(&store), (true, 1, 2));
        let replacement = store
            .change_password(&first, PASSWORD, "fixture replacement passphrase", None)
            .unwrap()
            .unwrap();
        assert_eq!(state(&store), (true, 0, 1));
        assert!(!store.authenticate(&first).unwrap());
        assert!(!store.authenticate(&other).unwrap());
        assert!(store.authenticate(&replacement).unwrap());
        let store = AccountStore::open(&path).unwrap();
        assert!(store.login("owner", PASSWORD).unwrap().is_none());
        assert!(
            store
                .login("owner", "fixture replacement passphrase")
                .unwrap()
                .is_some()
        );
    }

    fn totp_key(dir: &Path, name: &str, value: &str) -> TotpKey {
        let file = dir.join(name);
        fs::write(&file, value).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        TotpKey::from_file(&file).unwrap()
    }

    fn pending_code(store: &AccountStore, session: &str, key: &TotpKey, when: i64) -> String {
        let conn = store.connect().unwrap();
        let (scope, sealed) = conn
            .query_row("SELECT scope,sealed FROM owner_totp_pending", [], |row| {
                Ok((row.get::<_, [u8; 16]>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .unwrap();
        owner_totp::test_code(
            &sealed,
            key,
            &aad(
                "owner",
                &scope,
                Some(session_hash(session).unwrap().as_ref()),
            ),
            when,
        )
    }

    fn active_code(store: &AccountStore, key: &TotpKey, offset: i64) -> String {
        let mut conn = store.connect().unwrap();
        let tx = conn.transaction().unwrap();
        let active = active_totp(&tx).unwrap().unwrap();
        owner_totp::test_code(
            &active.sealed,
            key,
            &aad("owner", &active.scope, None),
            (active.last_step + offset) * 30,
        )
    }

    // These tests deliberately use the previous step and its successors in
    // one synchronous fixture. A KDF crossing a wall-clock boundary must not
    // change the decision mid-test.
    struct PinnedClock(Option<i64>);

    impl PinnedClock {
        fn start() -> Self {
            Self(FIXTURE_EPOCH.replace(Some(1_800_000_010)))
        }
    }

    impl Drop for PinnedClock {
        fn drop(&mut self) {
            FIXTURE_EPOCH.set(self.0);
        }
    }

    #[test]
    fn mfa_enrollment_requires_matching_session_proof_and_journaled_replay_checks() {
        let _clock = PinnedClock::start();
        let (dir, store, bootstrap) = fixture();
        let key = totp_key(dir.path(), "mfa.key", &"a1".repeat(32));
        let unrelated_key = totp_key(dir.path(), "stale-mfa.key", &"b2".repeat(32));
        let session = store
            .register(&bootstrap, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        let another_session = store.login("owner", PASSWORD).unwrap().unwrap();
        assert!(!store.totp_enabled().unwrap());
        assert!(store.begin_totp(&session, "wrong", &key).unwrap().is_none());
        let seed = store.begin_totp(&session, PASSWORD, &key).unwrap().unwrap();
        assert_eq!(seed.len(), 32);
        assert!(
            !fs::read(&store.path)
                .unwrap()
                .windows(seed.len())
                .any(|w| w == seed.as_bytes())
        );
        let code = pending_code(&store, &session, &key, epoch().unwrap() - 30);
        assert!(
            store
                .confirm_totp(
                    &another_session,
                    PASSWORD,
                    MfaProof {
                        key: &key,
                        code: &code
                    }
                )
                .unwrap()
                .is_none()
        );
        let enrolled = store
            .confirm_totp(
                &session,
                PASSWORD,
                MfaProof {
                    key: &key,
                    code: &code,
                },
            )
            .unwrap()
            .unwrap();
        assert!(!store.authenticate(&another_session).unwrap());
        assert!(!store.authenticate(&session).unwrap());
        assert!(store.authenticate(&enrolled).unwrap());
        assert!(store.totp_enabled().unwrap());
        assert!(
            store
                .begin_totp(&enrolled, PASSWORD, &key)
                .unwrap()
                .is_none()
        );
        let store = AccountStore::open(&dir.path().join("owner.sqlite3")).unwrap();
        assert!(store.login("owner", PASSWORD).unwrap().is_none());
        assert!(
            store
                .login_with_totp(
                    "owner",
                    PASSWORD,
                    Some(MfaProof {
                        key: &key,
                        code: &code
                    })
                )
                .unwrap()
                .is_none()
        );
        let fresh = active_code(&store, &key, 1);
        assert!(
            store
                .login_with_totp(
                    "owner",
                    PASSWORD,
                    Some(MfaProof {
                        key: &unrelated_key,
                        code: &fresh
                    })
                )
                .is_err()
        );
        let second = store
            .login_with_totp(
                "owner",
                PASSWORD,
                Some(MfaProof {
                    key: &key,
                    code: &fresh,
                }),
            )
            .unwrap()
            .unwrap();
        assert_eq!(state(&store), (true, 0, 2));
        assert!(
            store
                .change_password(&second, PASSWORD, "fixture replacement passphrase", None)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .disable_totp(
                    &second,
                    PASSWORD,
                    MfaProof {
                        key: &key,
                        code: &fresh
                    }
                )
                .unwrap()
                .is_none()
        );
        let next = active_code(&store, &key, 1);
        let after_disable = store
            .disable_totp(
                &second,
                PASSWORD,
                MfaProof {
                    key: &key,
                    code: &next,
                },
            )
            .unwrap()
            .unwrap();
        assert!(!store.authenticate(&second).unwrap());
        assert!(!store.authenticate(&enrolled).unwrap());
        assert!(store.authenticate(&after_disable).unwrap());
        assert!(!store.totp_enabled().unwrap());
        assert!(store.login("owner", PASSWORD).unwrap().is_some());
    }

    #[test]
    fn mfa_pending_proof_is_short_lived_and_cascades_on_session_revocation() {
        let (dir, store, bootstrap) = fixture();
        let key = totp_key(dir.path(), "mfa.key", &"c3".repeat(32));
        let session = store
            .register(&bootstrap, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        store.begin_totp(&session, PASSWORD, &key).unwrap().unwrap();
        let code = pending_code(&store, &session, &key, epoch().unwrap());
        store
            .connect()
            .unwrap()
            .execute("UPDATE owner_totp_pending SET expires=0", [])
            .unwrap();
        assert!(
            store
                .confirm_totp(
                    &session,
                    PASSWORD,
                    MfaProof {
                        key: &key,
                        code: &code
                    }
                )
                .unwrap()
                .is_none()
        );
        let present = || {
            store
                .connect()
                .unwrap()
                .query_row("SELECT EXISTS(SELECT 1 FROM owner_totp_pending)", [], |r| {
                    r.get::<_, bool>(0)
                })
                .unwrap()
        };
        assert!(present());
        store.logout(&session).unwrap();
        assert!(!present());
    }

    // These fixtures stand in for the opaque output of the *external*
    // WebAuthn library. No route may pass arbitrary posted JSON here.
    const STORED_PASSKEY: &[u8] = br#"{"fixture":"verified","counter":0}"#;
    const UPDATED_PASSKEY: &[u8] = br#"{"fixture":"verified","counter":1}"#;

    fn provision_passkey() -> (tempfile::TempDir, AccountStore, String, [u8; 16]) {
        let (dir, store, key) = fixture();
        let first = store
            .register(&key, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        let (enrollment, account) = store
            .begin_passkey_enrollment(&first, PASSWORD, None)
            .unwrap()
            .unwrap();
        assert!(account.credential.is_none());
        let new_session = store
            .commit_passkey_enrollment(&first, enrollment, STORED_PASSKEY)
            .unwrap()
            .unwrap();
        assert!(!store.authenticate(&first).unwrap());
        (dir, store, new_session, account.owner_handle)
    }

    #[test]
    fn passkey_enrollment_is_session_bound_and_one_shot_with_stable_owner_handle() {
        let (dir, store, key) = fixture();
        let session = store
            .register(&key, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        let second = store.login("owner", PASSWORD).unwrap().unwrap();
        assert!(store.passkey_account("invalid").unwrap().is_none());
        let profile = store.passkey_account(&session).unwrap().unwrap();
        assert!(profile.credential.is_none());
        assert!(
            store
                .begin_passkey_enrollment(&session, "wrong", None)
                .unwrap()
                .is_none()
        );
        let (first_attempt, pending) = store
            .begin_passkey_enrollment(&session, PASSWORD, None)
            .unwrap()
            .unwrap();
        let (challenge, _) = store
            .begin_passkey_enrollment(&session, PASSWORD, None)
            .unwrap()
            .unwrap();
        assert_eq!(profile.owner_handle, pending.owner_handle);
        assert!(
            store
                .commit_passkey_enrollment(&session, first_attempt, STORED_PASSKEY)
                .unwrap()
                .is_none()
        );
        store
            .discard_passkey_challenge(challenge, Some(&second))
            .unwrap();
        assert!(
            store
                .commit_passkey_enrollment(&second, challenge, STORED_PASSKEY)
                .unwrap()
                .is_none()
        );
        let replacement = store
            .commit_passkey_enrollment(&session, challenge, STORED_PASSKEY)
            .unwrap()
            .unwrap();
        assert!(
            store
                .commit_passkey_enrollment(&replacement, challenge, STORED_PASSKEY)
                .unwrap()
                .is_none()
        );
        assert!(!store.authenticate(&session).unwrap());
        assert!(!store.authenticate(&second).unwrap());
        assert!(store.authenticate(&replacement).unwrap());

        let (_challenge, pinned) = store.begin_passkey_sign_in().unwrap().unwrap();
        let reopened = AccountStore::open(&dir.path().join("owner.sqlite3")).unwrap();
        let loaded = reopened.passkey_account(&replacement).unwrap().unwrap();
        assert_eq!(loaded.owner_handle, pinned.owner_handle);
        assert_eq!(loaded.owner_handle, profile.owner_handle);
        assert_eq!(loaded.credential.as_deref(), Some(STORED_PASSKEY));
        let rotated = reopened
            .remove_passkey(&replacement, PASSWORD, None)
            .unwrap()
            .unwrap();
        assert!(!reopened.authenticate(&replacement).unwrap());
        assert!(reopened.begin_passkey_sign_in().unwrap().is_none());
        let current = reopened.passkey_account(&rotated).unwrap().unwrap();
        assert!(current.credential.is_none());
        assert_eq!(current.owner_handle, profile.owner_handle);
    }

    #[test]
    fn passkey_sign_in_pins_revision_counters_consumes_proof_and_fails_closed_after_lock() {
        let (_dir, store, _, owner_handle) = provision_passkey();
        let (race_one, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        let (race_two, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        let pinned = store.passkey_sign_in_account(race_one).unwrap().unwrap();
        assert_eq!(pinned.owner_handle, owner_handle);
        assert_eq!(pinned.credential.as_deref(), Some(STORED_PASSKEY));
        let session = store
            .commit_passkey_sign_in(race_one, UPDATED_PASSKEY)
            .unwrap()
            .unwrap();
        assert!(store.authenticate(&session).unwrap());
        assert!(store.passkey_sign_in_account(race_one).unwrap().is_none());
        assert!(
            store
                .commit_passkey_sign_in(race_one, UPDATED_PASSKEY)
                .unwrap()
                .is_none()
        );
        assert!(store.passkey_sign_in_account(race_two).unwrap().is_none());
        assert!(
            store
                .commit_passkey_sign_in(race_two, STORED_PASSKEY)
                .unwrap()
                .is_none()
        );

        let (bad, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        assert!(
            store
                .commit_passkey_sign_in(bad, &vec![b'X'; PASSKEY_CREDENTIAL_CAP + 1])
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .commit_passkey_sign_in(bad, UPDATED_PASSKEY)
                .unwrap()
                .is_none()
        );
        let (discarded, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        store.discard_passkey_challenge(discarded, None).unwrap();
        assert!(
            store
                .commit_passkey_sign_in(discarded, UPDATED_PASSKEY)
                .unwrap()
                .is_none()
        );
        let (expires, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        store
            .connect()
            .unwrap()
            .execute("UPDATE owner_passkey_challenges SET expires=0", [])
            .unwrap();
        assert!(store.passkey_sign_in_account(expires).unwrap().is_none());
        assert!(
            store
                .commit_passkey_sign_in(expires, UPDATED_PASSKEY)
                .unwrap()
                .is_none()
        );

        let (pending, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        for _ in 0..3 {
            assert!(store.login("owner", "wrong").unwrap().is_none());
        }
        assert!(store.begin_passkey_sign_in().unwrap().is_none());
        assert!(
            store
                .commit_passkey_sign_in(pending, UPDATED_PASSKEY)
                .unwrap()
                .is_none()
        );
        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE owner SET enabled=1,failed_attempts=0 WHERE id=1",
                [],
            )
            .unwrap();
        assert!(
            store
                .commit_passkey_sign_in(pending, UPDATED_PASSKEY)
                .unwrap()
                .is_none()
        );
        assert!(!store.authenticate(&session).unwrap());
    }

    #[test]
    fn enrolled_totp_is_required_for_passkey_changes_but_verified_uv_can_sign_in() {
        let _clock = PinnedClock::start();
        let (dir, store, bootstrap) = fixture();
        let key = totp_key(dir.path(), "mfa.key", &"a1".repeat(32));
        let before = store
            .register(&bootstrap, CODE, "owner", PASSWORD)
            .unwrap()
            .unwrap();
        store.begin_totp(&before, PASSWORD, &key).unwrap().unwrap();
        let setup_code = pending_code(&store, &before, &key, epoch().unwrap() - 30);
        let after = store
            .confirm_totp(
                &before,
                PASSWORD,
                MfaProof {
                    key: &key,
                    code: &setup_code,
                },
            )
            .unwrap()
            .unwrap();
        assert!(
            store
                .begin_passkey_enrollment(&after, PASSWORD, None)
                .unwrap()
                .is_none()
        );
        let fresh = active_code(&store, &key, 1);
        let (nonce, _) = store
            .begin_passkey_enrollment(
                &after,
                PASSWORD,
                Some(MfaProof {
                    key: &key,
                    code: &fresh,
                }),
            )
            .unwrap()
            .unwrap();
        assert!(
            store
                .commit_passkey_enrollment(&after, nonce, STORED_PASSKEY)
                .unwrap()
                .is_some()
        );
        assert!(store.login("owner", PASSWORD).unwrap().is_none());
        let (assertion, _) = store.begin_passkey_sign_in().unwrap().unwrap();
        let session = store
            .commit_passkey_sign_in(assertion, UPDATED_PASSKEY)
            .unwrap()
            .unwrap();
        assert!(store.authenticate(&session).unwrap());
        assert!(
            store
                .remove_passkey(&session, PASSWORD, None)
                .unwrap()
                .is_none()
        );
        let next = active_code(&store, &key, 1);
        let no_passkey = store
            .remove_passkey(
                &session,
                PASSWORD,
                Some(MfaProof {
                    key: &key,
                    code: &next,
                }),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .passkey_account(&no_passkey)
                .unwrap()
                .unwrap()
                .credential,
            None
        );
        assert!(store.totp_enabled().unwrap());
    }
}
