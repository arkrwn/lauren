//! Local security event spool. Never serialize a request, error detail or response.
use anyhow::{Context, Result, ensure};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use rustix::fs::{self, FlockOperation, Mode, OFlags};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const OBSERVATION_FILE_BYTES: u64 = 48 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 2048;
const REJECTIONS_PER_MINUTE: u32 = 120;
const OBSERVATIONS_PER_MINUTE: u32 = 240;

#[derive(Default)]
struct Budget {
    minute: i64,
    rejections: u32,
    observations: u32,
    suppressed_rejections: u64,
    suppressed_observations: u64,
}

impl Budget {
    fn admit(&mut self, minute: i64, rejection: bool) -> bool {
        if self.minute != minute {
            self.minute = minute;
            self.rejections = 0;
            self.observations = 0;
        }
        let (count, total, limit) = if rejection {
            (
                &mut self.rejections,
                &mut self.suppressed_rejections,
                REJECTIONS_PER_MINUTE,
            )
        } else {
            (
                &mut self.observations,
                &mut self.suppressed_observations,
                OBSERVATIONS_PER_MINUTE,
            )
        };
        if *count >= limit {
            *total = total.saturating_add(1);
            return false;
        }
        *count += 1;
        true
    }
}

type Flag = OFlags;
const READ_FILE: Flag = Flag::RDONLY
    .union(Flag::NOFOLLOW)
    .union(Flag::CLOEXEC)
    .union(Flag::NONBLOCK);
const APPEND_FILE: Flag = Flag::WRONLY
    .union(Flag::NOFOLLOW)
    .union(Flag::CLOEXEC)
    .union(Flag::NONBLOCK)
    .union(Flag::CREATE)
    .union(Flag::APPEND);
const EVENT_MODE: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::RGRP);
const KEY_MODE: Mode = Mode::RUSR.union(Mode::WUSR);

pub(super) struct Audit {
    dir: File,
    key: hmac::Key,
    instance: String,
    workers: Arc<Semaphore>,
    critical_workers: Arc<Semaphore>,
    write_error: AtomicBool,
    budget: Mutex<Budget>,
    enrollment: Mutex<(i64, HashMap<String, u8>)>,
}

pub(super) struct Event {
    pub action: &'static str,
    pub correlation_id: String,
    pub actor_kind: &'static str,
    pub principal: Option<String>,
    pub target: Option<String>,
    pub claimed_principal: Option<String>,
    pub required: bool,
    pub attempted: bool,
    pub success: bool,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Audit randomness unavailable."))?;
    Ok(bytes)
}

fn identifier(key: &hmac::Key, scope: &[u8], value: &[u8]) -> String {
    let mut state = hmac::Context::with_key(key);
    state.update(b"lauren-audit-v1/");
    state.update(scope);
    state.update(b"/");
    state.update(value);
    hex(&state.sign().as_ref()[..16])
}

fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

fn trusted_file(file: &File, group_read: bool) -> Result<std::fs::Metadata> {
    let meta = file.metadata()?;
    let forbidden = if group_read { 0o037 } else { 0o077 };
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.nlink() == 1 && meta.mode() & forbidden == 0,
        "Audit file is not a service-owned regular file with safe permissions."
    );
    Ok(meta)
}

fn open_directory(path: PathBuf) -> Result<File> {
    ensure!(
        path.is_absolute() && path.canonicalize()? == path,
        "Use an existing absolute, canonical audit directory."
    );
    for parent in path.ancestors().skip(1) {
        let m = std::fs::symlink_metadata(parent)?;
        ensure!(
            m.is_dir()
                && (m.uid() == 0 || m.uid() == uid())
                && (m.mode() & 0o022 == 0 || (m.uid() == 0 && m.mode() & 0o1000 != 0)),
            "Untrusted audit directory ancestor."
        );
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags((Flag::DIRECTORY | Flag::NOFOLLOW | Flag::CLOEXEC).bits() as i32)
        .open(&path)?;
    let m = file.metadata()?;
    ensure!(
        m.is_dir() && m.uid() == uid() && m.mode() & 0o027 == 0,
        "Audit directory must be service-owned with mode 0700 or 0750."
    );
    Ok(file)
}

fn open_key(dir: &File) -> Result<Zeroizing<[u8; 32]>> {
    const NAME: &str = "identity.key";
    let open = fs::openat(dir, NAME, READ_FILE, Mode::empty());
    let mut file: File = match open {
        Ok(fd) => fd.into(),
        Err(rustix::io::Errno::NOENT) => {
            let mut new: File = fs::openat(
                dir,
                NAME,
                Flag::WRONLY | Flag::CREATE | Flag::EXCL | Flag::NOFOLLOW | Flag::CLOEXEC,
                KEY_MODE,
            )?
            .into();
            trusted_file(&new, false)?;
            let key = Zeroizing::new(random::<32>()?);
            new.write_all(&*key)?;
            new.sync_all()?;
            dir.sync_all()?;
            return Ok(key);
        }
        Err(err) => return Err(err.into()),
    };
    ensure!(
        trusted_file(&file, false)?.len() == 32,
        "Invalid audit key length."
    );
    let mut key = Zeroizing::new([0u8; 32]);
    file.read_exact(&mut *key)?;
    Ok(key)
}

fn timestamp() -> (String, i64) {
    let now = time::OffsetDateTime::now_utc();
    (
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
            now.millisecond()
        ),
        now.unix_timestamp(),
    )
}

impl Audit {
    pub(super) fn from_env() -> Result<Option<Arc<Self>>> {
        let Some(path) = std::env::var_os("LAUREN_AUDIT_DIR") else {
            return Ok(None);
        };
        Ok(Some(Arc::new(Self::open(Path::new(&path))?)))
    }

    fn open(path: &Path) -> Result<Self> {
        let dir =
            open_directory(path.to_path_buf()).context("Cannot open Lauren audit directory.")?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, &*open_key(&dir)?);
        let instance = identifier(&key, b"instance", b"local");
        let audit = Self {
            dir,
            key,
            instance,
            workers: Arc::new(Semaphore::new(8)),
            critical_workers: Arc::new(Semaphore::new(4)),
            write_error: AtomicBool::new(false),
            budget: Mutex::new(Budget::default()),
            enrollment: Mutex::new((0, HashMap::new())),
        };
        let f = audit.event_file()?;
        ensure!(
            f.metadata()?.len() < MAX_FILE_BYTES,
            "Rotate the full Lauren audit file before startup."
        );
        Ok(audit)
    }

    fn event_file(&self) -> Result<File> {
        let file: File = fs::openat(&self.dir, "events.jsonl", APPEND_FILE, EVENT_MODE)?.into();
        trusted_file(&file, true)?;
        Ok(file)
    }

    pub(super) fn event(&self, action: &'static str) -> Result<Event> {
        Ok(Event {
            action,
            correlation_id: hex(&random::<16>()?),
            actor_kind: "unknown",
            principal: None,
            target: None,
            claimed_principal: None,
            required: false,
            attempted: false,
            success: true,
        })
    }

    pub(super) fn principal(&self, username: &str) -> Option<String> {
        self.tag(b"account", username)
    }

    pub(super) fn group(&self, name: &str) -> Option<String> {
        self.tag(b"group", name)
    }

    fn tag(&self, scope: &[u8], name: &str) -> Option<String> {
        if !(2..=48).contains(&name.len())
            || !name.as_bytes()[0].is_ascii_alphanumeric()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return None;
        }
        Some(identifier(
            &self.key,
            scope,
            name.to_ascii_lowercase().as_bytes(),
        ))
    }

    pub(super) fn admit_enrollment(&self, principal: Option<&str>) -> bool {
        let minute = time::OffsetDateTime::now_utc()
            .unix_timestamp()
            .div_euclid(60);
        self.admit_enrollment_at(principal, minute)
    }

    fn admit_enrollment_at(&self, principal: Option<&str>, minute: i64) -> bool {
        let Some(principal) = principal else {
            return false;
        };
        let Ok(mut state) = self.enrollment.lock() else {
            return false;
        };
        if state.0 != minute {
            state.0 = minute;
            state.1.clear();
        }
        if state.1.len() >= 128 && !state.1.contains_key(principal) {
            return false;
        }
        let reached = state.1.entry(principal.to_owned()).or_default();
        if *reached >= 12 {
            return false;
        }
        *reached += 1;
        true
    }

    pub(super) async fn record(
        self: &Arc<Self>,
        event: &Event,
        phase: &'static str,
        status: Option<u16>,
    ) -> bool {
        let critical = phase == "attempt" || event.attempted;
        let lane = if critical {
            &self.critical_workers
        } else {
            &self.workers
        };
        let result = match lane.clone().try_acquire_owned() {
            Ok(permit) => {
                let audit = Arc::clone(self);
                let (ts, unix) = timestamp();
                let rejection = status.is_some_and(|s| (400..500).contains(&s));
                let (suppressed_rejections, suppressed_observations) = match audit.budget.lock() {
                    Ok(mut state) => {
                        if !critical && !state.admit(unix.div_euclid(60), rejection) {
                            return true;
                        }
                        (state.suppressed_rejections, state.suppressed_observations)
                    }
                    Err(_) => return false,
                };
                let decision = match status {
                    None => "attempt",
                    Some(200..=299) => "success",
                    Some(401 | 403) => "denied",
                    Some(429) => "limited",
                    Some(400..=499) => "rejected",
                    _ => "error",
                };
                let id = match random::<16>() {
                    Ok(v) => v,
                    Err(_) => return false,
                };
                let record = json!({
                    "schema": "lauren.audit.v1",
                    "event_id": hex(&id),
                    "ts": ts,
                    "service": "lauren",
                    "source": "portal",
                    "instance": audit.instance,
                    "request_id": event.correlation_id,
                    "action": event.action,
                    "stage": phase,
                    "outcome": decision,
                    "status_code": status,
                    "actor_kind": event.actor_kind,
                    "actor_id": event.principal,
                    "target_id": event.target,
                    "claimed_actor_id": event.claimed_principal,
                    "suppressed_rejections_total": suppressed_rejections,
                    "suppressed_observations_total": suppressed_observations,
                });
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    audit.append(record, critical)
                })
                .await
                .is_ok_and(|r| r.is_ok())
            }
            Err(_) => false,
        };
        if result {
            self.write_error.store(false, Ordering::Relaxed);
        } else if !self.write_error.swap(true, Ordering::Relaxed) {
            eprintln!(
                "Lauren security audit spool unavailable; check its permissions, disk and rotation."
            );
        }
        result
    }

    fn append(&self, record: Value, critical: bool) -> Result<()> {
        let mut data = serde_json::to_vec(&record)?;
        data.push(b'\n');
        ensure!(
            data.len() <= MAX_EVENT_BYTES,
            "Audit event exceeds the schema size limit."
        );
        let mut file = self.event_file()?;
        fs::flock(&file, FlockOperation::LockExclusive)?;
        ensure!(
            file.metadata()?.len().saturating_add(data.len() as u64)
                <= if critical {
                    MAX_FILE_BYTES
                } else {
                    OBSERVATION_FILE_BYTES
                },
            "Audit file needs rotation."
        );
        file.write_all(&data)?;
        file.sync_data()?;
        self.dir.sync_all()?;
        Ok(())
    }
}

pub(super) fn classify(path: &str) -> Option<&'static str> {
    Some(match path {
        "/api/account/register" => "owner.claim",
        "/api/account/login" => "auth.login",
        "/api/account/logout" => "auth.logout",
        "/api/account/password" => "auth.password.change",
        "/api/account/totp/begin" => "auth.mfa.begin",
        "/api/account/totp/confirm" => "auth.mfa.confirm",
        "/api/account/totp/disable" => "auth.mfa.disable",
        "/api/account/passkey/register/begin" => "auth.passkey.register_begin",
        "/api/account/passkey/register/finish" => "auth.passkey.register_finish",
        "/api/account/passkey/activate" => "auth.passkey.activate",
        "/api/account/passkey/login/begin" => "auth.passkey.login_begin",
        "/api/account/passkey/login/finish" => "auth.passkey.login_finish",
        "/api/account/passkey/remove" => "auth.passkey.remove",
        "/api/team/admin" => "rbac.admin",
        "/api/team/enroll" => "member.enroll",
        "/api/team/workspace" => "member.workspace",
        "/api/credentials" => "vault.access",
        "/api/secret" => "vault.secret",
        "/api/setup/model" | "/api/chat/model" => "config.model",
        "/api/save" | "/api/create" => "config.profile",
        "/api/fallback" => "config.fallback",
        "/api/provider" => "config.provider",
        "/api/mcp/settings" => "config.mcp",
        "/api/mcp/test" => "config.mcp.test",
        "/api/mcp/oauth/begin" => "config.mcp.oauth.begin",
        "/api/mcp/oauth/finish" => "config.mcp.oauth.finish",
        "/api/system-one" => "config.decision_policy",
        "/api/voice/config" => "config.voice",
        "/api/memory/automatic" => "memory.manage",
        "/api/skills" => "skills.manage",
        "/api/references/save" => "knowledge.reference.save",
        "/api/chat/access" => "vault.chat_access",
        "/api/gateway" => "gateway.operation",
        "/api/telegram/connect" => "channels.telegram",
        "/api/pair" => "channels.whatsapp.link",
        "/api/cancel" => "channels.whatsapp.cancel",
        "/api/webhook/settings" => "gateway.webhook",
        "/api/chat/jobs/start" => "tasks.start",
        "/api/chat/jobs/schedule" | "/api/chat/jobs/plan" => "tasks.schedule",
        "/api/chat/jobs/cancel" => "tasks.cancel",
        "/api/chat/prepared/review" => "tasks.review",
        "/api/skills/learning" => "skills.learning",
        "/api/knowledge" => "knowledge.configure",
        "/api/chat/sync" => "chat.sync",
        "/api/workspace/terminal/open" => "terminal.open",
        "/api/workspace/terminal/close" => "terminal.close",
        "/api/workspace/files" => "workspace.files",
        "/api/workspace/share" => "workspace.share",
        _ => return None,
    })
}

impl Event {
    pub(super) fn read_body(&mut self, sink: &Audit, body: &Value) {
        // Match the actual route's discriminator, not a cross-route fallback.
        // Some manually dispatched handlers ignore extra JSON properties.
        let op = match self.action {
            "rbac.admin" | "member.enroll" | "member.workspace" | "workspace.files"
            | "workspace.share" => body.get("op"),
            _ => body.get("action"),
        }
        .and_then(Value::as_str);
        if matches!(self.action, "auth.login" | "owner.claim") {
            self.claimed_principal = body
                .get("username")
                .and_then(Value::as_str)
                .and_then(|name| sink.principal(name));
        }
        match self.action {
            "rbac.admin" => {
                self.action = match op {
                    Some("list") => "rbac.list",
                    Some("preview") => "rbac.preview",
                    Some("save_group") => "rbac.group.save",
                    Some("save_workspace") => "rbac.workspace.save",
                    Some("restrict_workspace") => "rbac.workspace.restrict",
                    Some("invite") => "rbac.member.invite",
                    Some("assign") => "rbac.member.assign",
                    Some("restrict_tools") => "rbac.member.tools.restrict",
                    Some("reset") => "rbac.member.password.reset",
                    Some("set_enabled") if body["enabled"] == true => "rbac.member.enable",
                    Some("set_enabled") if body["enabled"] == false => "rbac.member.disable",
                    Some("require_mfa") if body["required"] == true => "rbac.member.mfa.require",
                    Some("require_mfa") if body["required"] == false => "rbac.member.mfa.exempt",
                    _ => "rbac.admin",
                };
                self.target = body
                    .get("username")
                    .and_then(Value::as_str)
                    .and_then(|s| sink.principal(s));
                if matches!(self.action, "rbac.group.save" | "rbac.workspace.save") {
                    self.target = body
                        .get(if self.action == "rbac.workspace.save" {
                            "group"
                        } else {
                            "name"
                        })
                        .and_then(Value::as_str)
                        .and_then(|s| sink.group(s));
                }
                self.required = !matches!(self.action, "rbac.list" | "rbac.preview" | "rbac.admin");
            }
            "member.enroll" => {
                self.action = match op {
                    Some("change") => "member.password.rotate",
                    Some("begin_mfa") => "member.mfa.begin",
                    Some("confirm_mfa") => "member.mfa.confirm",
                    _ => "member.enroll",
                };
                self.required =
                    matches!(self.action, "member.password.rotate" | "member.mfa.confirm");
            }
            "member.workspace" => {
                self.action = match op {
                    Some("tool") => match body.get("tool").and_then(Value::as_str) {
                        Some("text_stats") => "member.tool.text_stats",
                        Some("format_json") => "member.tool.format_json",
                        _ => "member.tool.use",
                    },
                    Some("search") => "member.knowledge.search",
                    Some("chat") => "member.chat.send",
                    Some("chat_list" | "chat_read") => "member.chat.read",
                    Some("chat_create" | "chat_rename" | "chat_delete") => "member.chat.modify",
                    _ => "member.workspace",
                };
                self.success = !matches!(self.action, "member.chat.read" | "member.workspace");
            }
            "gateway.operation" | "gateway.webhook" | "channels.telegram" => {
                self.required = op.is_some_and(|o| o != "status");
                self.success = self.required;
            }
            "knowledge.configure" => {
                self.required = body.get("rebuild") == Some(&Value::Bool(true))
                    || body.get("models").is_some_and(|v| !v.is_null())
                    || matches!(
                        body.pointer("/document/action").and_then(Value::as_str),
                        Some("save" | "delete")
                    );
                self.success = self.required;
            }
            "chat.sync" => {
                self.required = matches!(
                    body.pointer("/command/op").and_then(Value::as_str),
                    Some("save" | "delete")
                );
                self.success = self.required;
            }
            "memory.manage" => {
                self.required = body.get("enabled").is_some()
                    || body.get("clear").and_then(Value::as_bool) == Some(true)
                    || ["forget", "correct", "remember"]
                        .iter()
                        .any(|key| body.get(key).is_some());
                self.success = self.required;
            }
            "skills.manage" | "skills.learning" => {
                self.required =
                    op.is_some_and(|o| !matches!(o, "list" | "read" | "status" | "inspect"));
                self.success = self.required;
            }
            "workspace.files" => {
                self.action = match op {
                    Some("write") => "workspace.file.write",
                    Some("upload") => "workspace.file.upload",
                    Some("mkdir") => "workspace.file.mkdir",
                    Some("rename") => "workspace.file.rename",
                    Some("trash") => "workspace.file.trash",
                    Some("restore") => "workspace.file.restore",
                    _ => "workspace.files",
                };
                self.required = self.action != "workspace.files";
                self.success = self.required;
            }
            "workspace.share" => {
                self.action = match op {
                    Some("create") => "workspace.share.create",
                    Some("revoke") => "workspace.share.revoke",
                    _ => "workspace.share",
                };
                self.required = self.action != "workspace.share";
                self.success = self.required;
            }
            "auth.login"
            | "auth.passkey.login_begin"
            | "auth.passkey.login_finish"
            | "auth.logout"
            | "terminal.close" => (),
            _ => self.required = true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn spool() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[test]
    fn classifications_are_closed_and_no_raw_values_are_emitted() {
        let dir = spool();
        let audit = Audit::open(dir.path()).unwrap();
        assert!(classify("/api/creds/example").is_none());
        let mut e = audit.event(classify("/api/team/admin").unwrap()).unwrap();
        e.read_body(
            &audit,
            &json!({"op":"restrict_tools","username":"Test.Member","password":"dont-log-this"}),
        );
        assert!(e.required);
        assert_eq!(e.action, "rbac.member.tools.restrict");
        assert_eq!(e.target, audit.principal("test.member"));
        assert_eq!(e.target.as_ref().unwrap().len(), 32);
        assert!(audit.principal("unknown\nline").is_none());
        let mut gateway = audit.event("gateway.operation").unwrap();
        gateway.read_body(&audit, &json!({"op":"status","action":"start"}));
        assert!(gateway.required);
        let mut memory = audit.event("memory.manage").unwrap();
        memory.read_body(&audit, &json!({"correct":{"id":1}}));
        assert!(memory.required);
        assert_eq!(Audit::open(dir.path()).unwrap().instance, audit.instance);
        for (op, action) in [
            ("write", "workspace.file.write"),
            ("upload", "workspace.file.upload"),
            ("download", "workspace.files"),
            ("history", "workspace.files"),
            ("version", "workspace.files"),
            ("zip", "workspace.files"),
            ("find", "workspace.files"),
            ("mkdir", "workspace.file.mkdir"),
            ("rename", "workspace.file.rename"),
            ("trash", "workspace.file.trash"),
            ("restore", "workspace.file.restore"),
            ("list", "workspace.files"),
            ("vault", "workspace.files"),
        ] {
            let mut files = audit
                .event(classify("/api/workspace/files").unwrap())
                .unwrap();
            files.read_body(&audit, &json!({"op":op,"path":"Secret plan.md","text":"x"}));
            assert_eq!(files.action, action);
            assert_eq!(files.required, action != "workspace.files");
        }
        for (op, action) in [
            ("create", "workspace.share.create"),
            ("revoke", "workspace.share.revoke"),
            ("list", "workspace.share"),
        ] {
            let mut share = audit
                .event(classify("/api/workspace/share").unwrap())
                .unwrap();
            share.read_body(&audit, &json!({"op":op,"path":"Plan.md","hours":24}));
            assert_eq!(share.action, action);
            assert_eq!(share.required, action != "workspace.share");
        }
    }

    #[test]
    fn rejects_flood_and_reserves_capacity_for_privileged_changes() {
        let mut budget = Budget::default();
        for _ in 0..REJECTIONS_PER_MINUTE {
            assert!(budget.admit(1, true));
        }
        assert!(!budget.admit(1, true));
        assert_eq!(budget.suppressed_rejections, 1);
        for _ in 0..OBSERVATIONS_PER_MINUTE {
            assert!(budget.admit(1, false));
        }
        assert!(!budget.admit(1, false));
        assert_eq!(budget.suppressed_observations, 1);
        assert!(budget.admit(2, true));
        assert!(budget.admit(2, false));
        let dir = spool();
        let audit = Audit::open(dir.path()).unwrap();
        let identity = audit.principal("fixture-member");
        for _ in 0..12 {
            assert!(audit.admit_enrollment_at(identity.as_deref(), 20));
        }
        assert!(!audit.admit_enrollment_at(identity.as_deref(), 20));
        assert!(audit.admit_enrollment_at(audit.principal("another-member").as_deref(), 20));
        assert!(audit.admit_enrollment_at(identity.as_deref(), 21));
        audit
            .event_file()
            .unwrap()
            .set_len(OBSERVATION_FILE_BYTES)
            .unwrap();
        assert!(audit.append(json!({"kind":"extra"}), false).is_err());
        assert!(audit.append(json!({"kind":"privileged"}), true).is_ok());
    }

    #[test]
    fn rejects_symlink_spool() {
        let dir = spool();
        let backing = dir.path().join("other");
        std::fs::write(&backing, "unchanged").unwrap();
        std::os::unix::fs::symlink(&backing, dir.path().join("events.jsonl")).unwrap();
        assert!(Audit::open(dir.path()).is_err());
        assert_eq!(std::fs::read_to_string(backing).unwrap(), "unchanged");
    }
}
