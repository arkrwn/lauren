//! Manager-reviewed actions. Model output never enters this dispatcher.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    path::Path,
};

const PENDING_TTL: u64 = 600;
const MAX_STATE: usize = 1024 * 1024;

pub struct Scope {
    pub actor: String,
    pub conversation: String,
    pub private: bool,
}

#[derive(Deserialize, Serialize)]
struct Pin {
    actor: String,
    conversation: String,
    text: String,
    created: u64,
}

#[derive(Deserialize, Serialize)]
struct Audit {
    time: u64,
    actor: String,
    id: String,
    decision: String,
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    pending: BTreeMap<String, Pin>,
    pins: Vec<Pin>,
    audit: Vec<Audit>,
}

impl State {
    fn record(&mut self, actor: &str, id: &str, decision: &str, time: u64) {
        if self.audit.len() >= 512 {
            self.audit.remove(0);
        }
        self.audit.push(Audit {
            time,
            actor: actor.into(),
            id: id.into(),
            decision: decision.into(),
        });
    }
    fn apply(
        &mut self,
        text: &str,
        scope: &Scope,
        managers: &[String],
        enabled: bool,
        now: u64,
    ) -> Result<String> {
        self.pending
            .retain(|_, pin| now.saturating_sub(pin.created) < PENDING_TTL && pin.created <= now);
        let (cmd, arguments) = text.split_once(' ').unwrap_or((text, ""));
        let manager = managers.contains(&scope.actor);
        let visible = |pin: &Pin| {
            pin.conversation == scope.conversation
                || (scope.private
                    && pin.actor.split_once(':').map(|p| p.0)
                        == scope.actor.split_once(':').map(|p| p.0))
        };
        match cmd {
            "/request" if enabled => {
                let Some(note) = arguments.strip_prefix("pin ").map(str::trim).filter(|s| {
                    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
                }) else {
                    return Ok("Denied. The supported request is /request pin <one-line note, up to 512 bytes>.".into());
                };
                if self.pending.len() >= 64 {
                    return Ok(
                        "The request queue is full. Try again after pending approvals expire."
                            .into(),
                    );
                }
                let mut bytes = [0u8; 16];
                use ring::rand::{SecureRandom, SystemRandom};
                SystemRandom::new()
                    .fill(&mut bytes)
                    .map_err(|_| anyhow::anyhow!("cannot generate approval ID"))?;
                let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                ensure!(!self.pending.contains_key(&id), "approval ID collision");
                self.pending.insert(
                    id.clone(),
                    Pin {
                        actor: scope.actor.clone(),
                        conversation: scope.conversation.clone(),
                        text: note.into(),
                        created: now,
                    },
                );
                self.record(&scope.actor, &id, "requested", now);
                Ok(format!(
                    "Pin request {id} awaits a different manager for 10 minutes."
                ))
            }
            "/pins" if enabled => {
                let pins: Vec<_> = self
                    .pins
                    .iter()
                    .rev()
                    .filter(|p| p.actor == scope.actor && p.conversation == scope.conversation)
                    .take(5)
                    .map(|p| p.text.as_str())
                    .collect();
                Ok(if pins.is_empty() {
                    "No approved pins in this chat.".into()
                } else {
                    pins.join("\n")
                })
            }
            "/requests" if enabled && manager => {
                let items: Vec<_> = self
                    .pending
                    .iter()
                    .filter(|(_, p)| visible(p))
                    .take(4)
                    .map(|(id, p)| {
                        format!(
                            "{id} from {} in {}\n  Pin: {}",
                            p.actor, p.conversation, p.text
                        )
                    })
                    .collect();
                Ok(if items.is_empty() {
                    "No pending requests in scope.".into()
                } else {
                    items.join("\n")
                })
            }
            "/approve" | "/deny" if enabled && manager => {
                let id = arguments.trim();
                if !self
                    .pending
                    .get(id)
                    .is_some_and(|p| visible(p) && p.actor != scope.actor)
                {
                    return Ok("Denied. No eligible request in scope.".into());
                }
                if cmd == "/approve" && self.pins.len() >= 256 {
                    return Ok("Pin storage is full.".into());
                }
                let pin = self.pending.remove(id).context("approval expired")?;
                if cmd == "/approve" {
                    self.pins.push(pin);
                    self.record(&scope.actor, id, "approved", now);
                    Ok("Pin approved and saved.".into())
                } else {
                    self.record(&scope.actor, id, "denied", now);
                    Ok("Pin request denied.".into())
                }
            }
            _ => Ok("Denied by this profile's action policy.".into()),
        }
    }
}

pub fn recognizes(text: &str) -> bool {
    matches!(
        text.split_whitespace().next(),
        Some(
            "/request"
                | "/requests"
                | "/pins"
                | "/approve"
                | "/deny"
                | "/tool"
                | "/mcp"
                | "/integration"
                | "/system"
                | "/terminal"
        )
    )
}

pub fn dispatch(
    directory: &Path,
    profile: &str,
    text: &str,
    scope: &Scope,
    managers: &[String],
    enabled: bool,
) -> Result<String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let path = directory.join(format!(".lauren-actions-{profile}.json"));
    let lock_path = path.with_extension("lock");
    let regular_private = |path: &Path| -> Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(m) => {
                ensure!(
                    m.is_file() && m.permissions().mode() & 0o077 == 0,
                    "action state must be a private regular file"
                );
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    };
    let permitted = enabled
        && match text.split_whitespace().next() {
            Some("/request" | "/pins") => true,
            Some("/requests" | "/approve" | "/deny") => managers.contains(&scope.actor),
            _ => false,
        };
    if !permitted {
        return Ok("Denied by this profile's action policy.".into());
    }
    regular_private(&lock_path)?;
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)?;
    lock.try_lock().context("action state is busy")?;
    let mut state: State = if regular_private(&path)? {
        let mut raw = Vec::new();
        File::open(&path)?
            .take((MAX_STATE + 1) as u64)
            .read_to_end(&mut raw)?;
        ensure!(raw.len() <= MAX_STATE, "action state too large");
        serde_json::from_slice(&raw).context("invalid action state")?
    } else {
        State::default()
    };
    let result = state.apply(
        text,
        scope,
        managers,
        enabled,
        crate::telegram_receipts::now()?,
    )?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(file.as_file_mut(), &state)?;
    ensure!(
        file.as_file().metadata()?.len() <= MAX_STATE as u64,
        "action state full"
    );
    file.as_file().sync_all()?;
    file.persist(path)?;
    File::open(directory)?.sync_all()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dm(actor: &str) -> Scope {
        Scope {
            actor: format!("telegram:{actor}"),
            conversation: format!("telegram:{actor}"),
            private: true,
        }
    }

    #[test]
    fn approval_is_scoped_single_use_and_persisted_with_the_action() {
        let dir = tempfile::tempdir().unwrap();
        let user = dm("1");
        let manager = dm("2");
        let managers = [user.actor.clone(), manager.actor.clone(), "slack:U3".into()];
        let run = |profile, scope: &Scope, cmd: &str| {
            dispatch(dir.path(), profile, cmd, scope, &managers, true).unwrap()
        };
        let receipt = run("a", &user, "/request pin fixture");
        let id = receipt.split_whitespace().nth(2).unwrap();
        let approve = format!("/approve {id}");
        assert!(run("a", &user, &approve).starts_with("Denied"));
        assert!(run("b", &manager, &approve).starts_with("Denied"));
        let other = Scope {
            actor: "slack:U3".into(),
            conversation: "slack:D1:1".into(),
            private: true,
        };
        assert!(run("a", &other, &approve).starts_with("Denied"));
        assert!(run("a", &dm("3"), &approve).starts_with("Denied"));
        assert!(run("a", &manager, "/requests").contains("fixture"));
        assert!(!run("a", &user, "/pins").contains("fixture"));
        assert!(run("a", &manager, &approve).contains("saved"));
        assert!(run("a", &manager, &approve).starts_with("Denied"));
        assert_eq!(run("a", &user, "/pins"), "fixture");
        assert!(!run("a", &manager, "/pins").contains("fixture"));
        let s: State =
            serde_json::from_slice(&fs::read(dir.path().join(".lauren-actions-a.json")).unwrap())
                .unwrap();
        assert_eq!(s.audit.len(), 2);
        assert_eq!(s.audit[1].actor, manager.actor);
        assert_eq!(s.audit[1].decision, "approved");
    }

    #[test]
    fn expired_requests_and_unconfigured_capabilities_stay_denied() {
        let mut state = State::default();
        let manager = dm("2");
        let managers = [manager.actor.clone()];
        let request = state
            .apply("/request pin sample", &dm("1"), &managers, true, 100)
            .unwrap();
        let id = request.split_whitespace().nth(2).unwrap();
        assert!(
            state
                .apply(&format!("/approve {id}"), &manager, &managers, true, 700)
                .unwrap()
                .starts_with("Denied")
        );
        for cmd in [
            "/tool run",
            "/integration enable",
            "/terminal x",
            "/mcp connect",
            "/system x",
            "/request pin sample",
        ] {
            assert!(recognizes(cmd));
            assert!(
                state
                    .apply(cmd, &manager, &managers, false, 701)
                    .unwrap()
                    .starts_with("Denied")
            );
        }
        assert!(state.pins.is_empty());
    }
}
