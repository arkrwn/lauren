//! Read-only links to single notes.
//!
//! The owner can share a plain Markdown note outside the Private folder for
//! one hour, one day or seven days. The link carries a random 256-bit token.
//! Only a SHA-256 hash of the token is stored, so the share list on disk
//! cannot be turned back into working links. The note is read from disk on
//! each visit, so edits show up and a note that is moved, renamed or
//! encrypted stops being shared. Front matter is never sent.
//!
//! Shared pages still pass every gate the rest of the portal has: the host
//! check, the Cloudflare Access check when Lauren runs behind Access, and the
//! rule that URLs carry no query. Lauren never adds a bypass for them.

use super::{
    PortalAccounts, Reply, data, error, response_headers, workspace_files::WorkspaceFiles,
    workspace_portal, workspace_seal,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::{BodyExt, Full};
use hyper::StatusCode;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const FILE: &str = "note-shares.json";
/// Links that can exist at once, across all profiles.
const MAX_SHARES: usize = 200;
/// Allowed lifetimes, in hours.
const HOURS: [u64; 3] = [1, 24, 168];
const TOKEN_BYTES: usize = 32;
/// Length of a 32-byte token in unpadded base64url.
const TOKEN_CHARS: usize = 43;

/// One write at a time, so two requests never lose each other's change.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Share {
    /// Hex SHA-256 of the token.
    hash: String,
    profile: String,
    path: String,
    created_at: u64,
    expires_at: u64,
}

impl Share {
    /// A short public id for listing and revoking. It is part of the hash, so
    /// it says nothing about the token.
    fn id(&self) -> &str {
        &self.hash[..16]
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareRequest {
    name: String,
    op: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    hours: Option<u64>,
    #[serde(default)]
    id: Option<String>,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn hash(token: &str) -> String {
    hex(digest::digest(&digest::SHA256, token.as_bytes()).as_ref())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A token shape check before any lookup, so odd paths never touch disk.
pub(super) fn token_valid(token: &str) -> bool {
    token.len() == TOKEN_CHARS
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Only plain Markdown outside Private can be shared.
fn shareable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let first = path.split('/').next().unwrap_or_default();
    !path.is_empty()
        && path.len() <= 1024
        && !first.eq_ignore_ascii_case("private")
        && !workspace_seal::is_sealed(path)
        && (lower.ends_with(".md") || lower.ends_with(".markdown"))
}

fn store_path(settings: &Path) -> Result<PathBuf> {
    Ok(settings
        .parent()
        .context("Settings directory unavailable.")?
        .join(FILE))
}

fn load(file: &Path) -> Result<Vec<Share>> {
    match fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).context("Share list unreadable.")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// Writes the list through a private temporary file and a rename, so a crash
/// leaves either the old list or the new one.
fn save(file: &Path, shares: &[Share]) -> Result<()> {
    let dir = file.parent().context("Settings directory unavailable.")?;
    let temp = dir.join(format!(".{FILE}.{}", std::process::id()));
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)?;
    out.set_permissions(fs::Permissions::from_mode(0o600))?;
    out.write_all(&serde_json::to_vec(shares)?)?;
    out.sync_all()?;
    drop(out);
    fs::rename(&temp, file)?;
    Ok(())
}

/// Runs `work` on the share list with expired links already dropped, and
/// saves the list when `work` changed it or something expired.
fn with_shares<T>(settings: &Path, work: impl FnOnce(&mut Vec<Share>) -> Result<T>) -> Result<T> {
    let _guard = LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("Share list busy."))?;
    let file = store_path(settings)?;
    let mut shares = load(&file)?;
    let before = shares.clone();
    let time = now()?;
    shares.retain(|s| s.expires_at > time);
    let result = work(&mut shares)?;
    if shares != before {
        save(&file, &shares)?;
    }
    Ok(result)
}

fn new_token() -> Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new([0u8; TOKEN_BYTES]);
    SystemRandom::new()
        .fill(bytes.as_mut())
        .map_err(|_| anyhow::anyhow!("System randomness unavailable."))?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_ref())))
}

fn listed(share: &Share) -> Value {
    json!({
        "id": share.id(),
        "path": share.path,
        "created_at": share.created_at,
        "expires_at": share.expires_at,
    })
}

/// The owner's share operations: `create`, `list` and `revoke`.
pub(super) async fn handle(
    accounts: Arc<PortalAccounts>,
    settings: PathBuf,
    session: Option<Zeroizing<String>>,
    body: Value,
) -> Reply {
    let Some(session) = session else {
        return error(StatusCode::UNAUTHORIZED, "Sign in to Lauren.");
    };
    let Ok(request) = serde_json::from_value::<ShareRequest>(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid share request.");
    };
    if !lauren::config::profile_name_valid(&request.name) {
        return error(StatusCode::BAD_REQUEST, "Choose a valid profile.");
    }
    let outcome = tokio::task::spawn_blocking(move || -> Result<Option<Reply>> {
        let name = request.name.clone();
        accounts.store.with_workspace(
            &session,
            &name,
            super::workspace_access::Permission::Files,
            true,
            |_| operate(&accounts, &settings, request),
        )
    })
    .await;
    match outcome {
        Ok(Ok(Some(reply))) => reply,
        Ok(Ok(None)) => error(StatusCode::FORBIDDEN, "Only the owner can share notes."),
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "Note sharing unavailable."),
    }
}

fn operate(accounts: &PortalAccounts, settings: &Path, request: ShareRequest) -> Result<Reply> {
    let profile = request.name;
    match request.op.as_str() {
        "list" => with_shares(settings, |shares| {
            let mine = shares
                .iter()
                .filter(|s| s.profile == profile)
                .filter(|s| request.path.as_deref().is_none_or(|p| p == s.path))
                .map(listed)
                .collect::<Vec<_>>();
            Ok(data(StatusCode::OK, json!({"shares": mine})))
        }),
        "revoke" => {
            let Some(id) = request.id.filter(|id| id.len() == 16) else {
                return Ok(error(StatusCode::BAD_REQUEST, "Choose a link to remove."));
            };
            with_shares(settings, |shares| {
                let before = shares.len();
                shares.retain(|s| !(s.profile == profile && s.id() == id));
                Ok(if shares.len() == before {
                    error(StatusCode::NOT_FOUND, "That link is already gone.")
                } else {
                    data(StatusCode::OK, json!({"revoked": id}))
                })
            })
        }
        "create" => {
            let Some(path) = request.path.filter(|p| shareable(p)) else {
                return Ok(error(
                    StatusCode::BAD_REQUEST,
                    "Only Markdown notes outside the Private folder can be shared.",
                ));
            };
            let Some(hours) = request.hours.filter(|h| HOURS.contains(h)) else {
                return Ok(error(
                    StatusCode::BAD_REQUEST,
                    "Choose one hour, one day or seven days.",
                ));
            };
            let (root, protected) =
                match workspace_portal::files_root(accounts, settings, &profile)? {
                    Ok(found) => found,
                    Err(reply) => return Ok(reply),
                };
            let protected = protected.iter().map(PathBuf::as_path).collect::<Vec<_>>();
            if WorkspaceFiles::open(&root, &protected)
                .and_then(|files| files.preview(&path))
                .is_err()
            {
                return Ok(error(StatusCode::NOT_FOUND, "Note not found."));
            }
            let token = new_token()?;
            let created_at = now()?;
            let share = Share {
                hash: hash(&token),
                profile,
                path,
                created_at,
                expires_at: created_at + hours * 3600,
            };
            with_shares(settings, |shares| {
                if shares.len() >= MAX_SHARES {
                    return Ok(error(
                        StatusCode::CONFLICT,
                        "Too many shared links. Remove some first.",
                    ));
                }
                let reply = json!({
                    "id": share.id(),
                    "path": share.path,
                    "url_path": format!("/s/{}", token.as_str()),
                    "created_at": share.created_at,
                    "expires_at": share.expires_at,
                });
                shares.push(share);
                Ok(data(StatusCode::OK, reply))
            })
        }
        _ => Ok(error(StatusCode::BAD_REQUEST, "Invalid share request.")),
    }
}

/// Front matter can hold private metadata, so it is never shared.
fn without_front_matter(text: &str) -> &str {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return text;
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if line.trim_end() == "---" {
            return rest[offset..].trim_start_matches(['\r', '\n']);
        }
    }
    text
}

fn title(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The JSON a share page fetches. Unknown, expired and removed links all get
/// the same answer.
pub(super) async fn read(accounts: Arc<PortalAccounts>, settings: PathBuf, token: String) -> Reply {
    let outcome = tokio::task::spawn_blocking(move || -> Result<Option<Value>> {
        let wanted = hash(&token);
        let Some(share) = with_shares(&settings, |shares| {
            Ok(shares.iter().find(|s| s.hash == wanted).cloned())
        })?
        else {
            return Ok(None);
        };
        ensure!(shareable(&share.path), "Share no longer allowed.");
        let (root, protected) =
            match workspace_portal::files_root(&accounts, &settings, &share.profile)? {
                Ok(found) => found,
                Err(_) => return Ok(None),
            };
        let protected = protected.iter().map(PathBuf::as_path).collect::<Vec<_>>();
        let Ok(document) =
            WorkspaceFiles::open(&root, &protected).and_then(|f| f.preview(&share.path))
        else {
            return Ok(None);
        };
        if document.sealed {
            return Ok(None);
        }
        Ok(Some(json!({
            "title": title(&share.path),
            "text": without_front_matter(&document.text),
            "expires_at": share.expires_at,
        })))
    })
    .await;
    match outcome {
        Ok(Ok(Some(value))) => shared_reply(StatusCode::OK, "application/json", value.to_string()),
        _ => shared_reply(
            StatusCode::NOT_FOUND,
            "application/json",
            json!({"error":"This link has expired or was removed."}).to_string(),
        ),
    }
}

/// Shared pages and data carry the normal headers plus a request that search
/// engines leave them alone.
pub(super) fn shared_reply(code: StatusCode, mime: &'static str, content: String) -> Reply {
    response_headers(code, mime)
        .header("X-Robots-Tag", "noindex, nofollow, noarchive")
        .body(Full::new(content.into()).boxed_unsync())
        .expect("static response headers")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_markdown_outside_private_is_shareable() {
        assert!(shareable("Plan.md"));
        assert!(shareable("Work/Plan.markdown"));
        assert!(!shareable("Private/Plan.md"));
        assert!(!shareable("private/Plan.md"));
        assert!(!shareable("Work/Plan.md.enc"));
        assert!(!shareable("Work/Plan.txt"));
        assert!(!shareable(""));
    }

    #[test]
    fn tokens_are_random_and_well_formed() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_ne!(a.as_str(), b.as_str());
        assert!(token_valid(&a));
        assert!(!token_valid("short"));
        assert!(!token_valid(&format!("{}.", &a[..42])));
        assert_eq!(hash(&a).len(), 64);
    }

    #[test]
    fn front_matter_is_dropped() {
        assert_eq!(
            without_front_matter("---\ntags: [secret]\n---\n\n# Plan\nBody"),
            "# Plan\nBody"
        );
        assert_eq!(without_front_matter("# Plan\n---\n"), "# Plan\n---\n");
        assert_eq!(without_front_matter("---\nno end"), "---\nno end");
        assert_eq!(title("Work/Plan.md"), "Plan");
    }

    #[test]
    fn share_list_is_private_and_drops_expired_links() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.toml");
        let time = now().unwrap();
        with_shares(&settings, |shares| {
            shares.push(Share {
                hash: "a".repeat(64),
                profile: "default".into(),
                path: "Plan.md".into(),
                created_at: time,
                expires_at: time + 60,
            });
            shares.push(Share {
                hash: "b".repeat(64),
                profile: "default".into(),
                path: "Old.md".into(),
                created_at: time - 120,
                expires_at: time - 60,
            });
            Ok(())
        })
        .unwrap();
        let file = store_path(&settings).unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let kept = with_shares(&settings, |shares| Ok(shares.clone())).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "Plan.md");
        assert_eq!(load(&file).unwrap().len(), 1);
    }
}
