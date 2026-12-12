//! Group permissions and staged login for invited accounts; owner sessions never share this table.
use super::*;
use crate::portal::{team_tools::Tool, workspace_access::Permission};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const TEMP_AGE: i64 = 24 * 60 * 60;
const ENROLL_AGE: i64 = 15 * 60;
const MAX_MEMBERS: i64 = 100;
const MAX_GROUPS: i64 = 25;

#[derive(Clone, Serialize)]
pub(in crate::portal) struct MemberAccess {
    pub username: String,
    pub phase: i64,
    pub chat: bool,
    pub knowledge: bool,
    pub profile: String,
    pub mfa_required: bool,
    pub tools: Vec<Tool>,
    pub workspace: Vec<Permission>,
    #[serde(skip)]
    pub sources: Vec<String>,
}
type MemberRow = (
    i64,
    i64,
    bool,
    i64,
    Option<i64>,
    Option<Vec<u8>>,
    Option<i64>,
);

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE account_groups (
            name TEXT PRIMARY KEY, profile TEXT NOT NULL,
            allow_chat INTEGER NOT NULL CHECK(allow_chat IN (0,1)),
            allow_knowledge INTEGER NOT NULL CHECK(allow_knowledge IN (0,1))
         ) STRICT;
         CREATE TABLE members (
            username TEXT PRIMARY KEY,
            group_name TEXT NOT NULL REFERENCES account_groups(name),
            password_salt BLOB NOT NULL CHECK(length(password_salt)=16),
            password_hash BLOB NOT NULL CHECK(length(password_hash)=32),
            phase INTEGER NOT NULL CHECK(phase IN (0,1,2)),
            temporary_expires INTEGER,
            enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
            failed INTEGER NOT NULL DEFAULT 0 CHECK(failed BETWEEN 0 AND 3),
            mfa_required INTEGER NOT NULL DEFAULT 1 CHECK(mfa_required IN (0,1)),
            sealed BLOB CHECK(length(sealed)=49),
            last_step INTEGER,
            CHECK((phase=0 AND temporary_expires IS NOT NULL) OR (phase<>0 AND temporary_expires IS NULL)),
            CHECK(phase<>2 OR mfa_required=0 OR (sealed IS NOT NULL AND last_step IS NOT NULL))
         ) STRICT;
         CREATE TABLE member_sessions (
            digest BLOB PRIMARY KEY NOT NULL CHECK(length(digest)=32),
            username TEXT NOT NULL REFERENCES members(username) ON DELETE CASCADE,
            phase INTEGER NOT NULL CHECK(phase IN (0,1,2)),
            expires INTEGER NOT NULL,
            pending BLOB CHECK(length(pending)=49),
            pending_expires INTEGER,
            pending_fails INTEGER NOT NULL DEFAULT 0 CHECK(pending_fails BETWEEN 0 AND 3)
         ) STRICT;
         CREATE INDEX member_sessions_name ON member_sessions(username);
         CREATE TABLE member_quota (
            username TEXT PRIMARY KEY REFERENCES members(username) ON DELETE CASCADE,
            hour INTEGER NOT NULL,
            messages INTEGER NOT NULL CHECK(messages BETWEEN 0 AND 60)
         ) STRICT;
         PRAGMA user_version=4;",
    )?;
    Ok(())
}

pub(super) fn migrate_permissions(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE account_groups ADD COLUMN tool_mask INTEGER NOT NULL DEFAULT 0
           CHECK(tool_mask BETWEEN 0 AND 3);
         ALTER TABLE account_groups ADD COLUMN knowledge_sources TEXT NOT NULL DEFAULT '[]'
           CHECK(length(knowledge_sources)<=8192);
         ALTER TABLE members ADD COLUMN denied_tools INTEGER NOT NULL DEFAULT 0
           CHECK(denied_tools BETWEEN 0 AND 3);
         PRAGMA user_version=5;",
    )?;
    Ok(())
}

pub(super) fn ensure_workspace_permissions(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_group_access (
             group_name TEXT PRIMARY KEY REFERENCES account_groups(name) ON DELETE CASCADE,
             profile TEXT NOT NULL, allow_mask INTEGER NOT NULL CHECK(allow_mask BETWEEN 0 AND 7)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS workspace_member_denial (
             username TEXT PRIMARY KEY REFERENCES members(username) ON DELETE CASCADE,
             deny_mask INTEGER NOT NULL CHECK(deny_mask BETWEEN 0 AND 7)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS workspace_write_access (
             group_name TEXT PRIMARY KEY REFERENCES account_groups(name) ON DELETE CASCADE,
             profile TEXT NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS workspace_write_denial (
             username TEXT PRIMARY KEY REFERENCES members(username) ON DELETE CASCADE
         ) STRICT;",
    )?;
    Ok(())
}

fn valid_sources(sources: &[String]) -> bool {
    sources.len() <= 12
        && sources.iter().enumerate().all(|(i, source)| {
            (1..=256).contains(&source.len())
                && source.trim() == source
                && !source.chars().any(char::is_control)
                && !sources[..i].contains(source)
        })
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::portal) enum AdminAction {
    List,
    Preview {
        username: Option<String>,
        group: Option<String>,
    },
    SaveGroup {
        name: String,
        profile: String,
        chat: bool,
        knowledge: bool,
        #[serde(default)]
        sources: Vec<String>,
        #[serde(default)]
        tools: Vec<Tool>,
    },
    RestrictTools {
        username: String,
        denied_tools: Vec<Tool>,
    },
    SaveWorkspace {
        group: String,
        allowed: Vec<Permission>,
    },
    RestrictWorkspace {
        username: String,
        denied: Vec<Permission>,
    },
    Invite {
        username: String,
        group: String,
    },
    Assign {
        username: String,
        group: String,
    },
    Reset {
        username: String,
    },
    SetEnabled {
        username: String,
        enabled: bool,
    },
    RequireMfa {
        username: String,
        required: bool,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::portal) enum EnrollAction {
    Change { password: String },
    BeginMfa,
    ConfirmMfa { code: String },
}

fn temporary_password() -> Result<Zeroizing<String>> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let bytes = Zeroizing::new(random::<24>()?);
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(*bytes)))
}

fn issue(tx: &Transaction<'_>, username: &str, phase: i64, now: i64) -> Result<String> {
    let token = Zeroizing::new(random::<32>()?);
    let hash = digest::digest(&digest::SHA256, &*token);
    tx.execute("DELETE FROM member_sessions WHERE expires<=?1", [now])?;
    tx.execute("DELETE FROM member_sessions WHERE digest IN (
        SELECT digest FROM member_sessions WHERE username=?1 ORDER BY expires DESC,digest DESC LIMIT -1 OFFSET 7
    )", [username])?;
    tx.execute(
        "INSERT INTO member_sessions(digest,username,phase,expires) VALUES(?1,?2,?3,?4)",
        params![
            hash.as_ref(),
            username,
            phase,
            now + if phase == 2 {
                SESSION_MAX_AGE_SECS as i64
            } else {
                ENROLL_AGE
            }
        ],
    )?;
    Ok(token.iter().map(|b| format!("{b:02x}")).collect())
}

fn live(conn: &Connection, hash: &[u8], now: i64) -> Result<Option<MemberAccess>> {
    conn.query_row(
        "SELECT members.username,members.phase,g.allow_chat,g.allow_knowledge,g.profile,members.mfa_required,g.tool_mask & ~members.denied_tools,g.knowledge_sources,
              (coalesce(w.allow_mask,0) | iif(ww.group_name IS NULL,0,8))
                & ~(coalesce(d.deny_mask,0) | iif(wd.username IS NULL,0,8))
         FROM member_sessions s JOIN members ON members.username=s.username
         JOIN account_groups g ON g.name=members.group_name
         LEFT JOIN workspace_group_access w ON w.group_name=g.name AND w.profile=g.profile
         LEFT JOIN workspace_write_access ww ON ww.group_name=g.name AND ww.profile=g.profile
         LEFT JOIN workspace_member_denial d ON d.username=members.username
         LEFT JOIN workspace_write_denial wd ON wd.username=members.username
         WHERE s.digest=?1 AND s.expires>?2 AND members.enabled=1 AND s.phase=members.phase
          AND (members.phase<>0 OR members.temporary_expires>?2)",
        params![hash,now],
        |r| {
            let sources: String = r.get(7)?;
            let sources = serde_json::from_str::<Vec<String>>(&sources).ok()
                .filter(|paths| valid_sources(paths)).unwrap_or_default();
            Ok(MemberAccess {
                username:r.get(0)?, phase:r.get(1)?, chat:r.get(2)?,
                knowledge:r.get(3)?, profile:r.get(4)?, mfa_required:r.get(5)?,
                tools:Tool::from_mask(r.get(6)?),
                workspace:Permission::from_mask(r.get(8)?),
                sources,
            })
        },
    ).optional().map_err(Into::into)
}

fn totp_aad(username: &str, pending: Option<&[u8]>) -> Vec<u8> {
    let mut aad = format!("lauren/member-totp/v1/{username}/").into_bytes();
    if let Some(hash) = pending {
        aad.extend_from_slice(hash);
    }
    aad
}

impl AccountStore {
    pub(in crate::portal) fn owner_name_matches(&self, input: &str) -> Result<bool> {
        Ok(self.connect()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM owner WHERE username=?1)",
            [normalized_username(input).as_deref()],
            |r| r.get(0),
        )?)
    }

    pub(in crate::portal) fn member(&self, token: &str) -> Result<Option<MemberAccess>> {
        let Some(hash) = session_hash(token) else {
            return Ok(None);
        };
        live(&self.connect()?, hash.as_ref(), epoch()?)
    }

    pub(in crate::portal) fn take_chat_quota(
        &self,
        token: &str,
        expected: &MemberAccess,
    ) -> Result<bool> {
        let Some(hash) = session_hash(token) else {
            return Ok(false);
        };
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        if !live(&tx, hash.as_ref(), now)?.is_some_and(|m| {
            m.phase == 2
                && m.chat
                && m.username == expected.username
                && m.profile == expected.profile
        }) {
            return Ok(false);
        }
        let updated = tx.execute(
            "INSERT INTO member_quota(username,hour,messages) VALUES(?1,?2,1)
            ON CONFLICT(username) DO UPDATE SET hour=excluded.hour,
              messages=CASE WHEN member_quota.hour<>excluded.hour THEN 1 ELSE member_quota.messages+1 END
            WHERE member_quota.hour<>excluded.hour OR member_quota.messages<60",
            params![expected.username,now/3600],
        )?;
        tx.commit()?;
        Ok(updated == 1)
    }

    pub(in crate::portal) fn member_logout(&self, token: &str) -> Result<()> {
        if let Some(hash) = session_hash(token) {
            self.connect()?.execute(
                "DELETE FROM member_sessions WHERE digest=?1",
                [hash.as_ref()],
            )?;
        }
        Ok(())
    }

    pub(in crate::portal) fn member_browser_login(
        &self,
        input: &str,
        password: &str,
        code: &str,
        key: &TotpKey,
        stage: bool,
    ) -> Result<PasswordLogin> {
        let username = normalized_username(input);
        let mut conn = self.connect()?;
        let credential = conn
            .query_row(
                "SELECT password_salt,password_hash FROM members WHERE username=?1",
                [username.as_deref()],
                |r| Ok((r.get(0)?, Zeroizing::new(r.get(1)?))),
            )
            .optional()?;
        let dummy = ([0; 16], Zeroizing::new([0; 32]));
        let password_ok = verify_password(password, credential.as_ref().unwrap_or(&dummy));
        let (Some(username), Some((salt, hash))) = (username, credential) else {
            return Ok(PasswordLogin::Rejected);
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let data: Option<MemberRow>=tx.query_row(
            "SELECT phase,failed,mfa_required,enabled,temporary_expires,sealed,last_step FROM members
             WHERE username=?1 AND password_salt=?2 AND password_hash=?3",
            params![username,&salt[..],&hash[..]],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)),
        ).optional()?;
        let Some((phase, failed, required, enabled, temp, sealed, last)) = data else {
            return Ok(PasswordLogin::Rejected);
        };
        if enabled == 0 || temp.is_some_and(|value| value <= now) {
            return Ok(PasswordLogin::Rejected);
        }
        if stage && password_ok && phase == 2 && required && code.is_empty() {
            return Ok(PasswordLogin::Factor {
                totp: true,
                passkey: false,
            });
        }
        let mut mfa_ok = true;
        if password_ok && phase == 2 && required {
            let sealed = sealed.context("Missing enrolled member factor.")?;
            let seed = key.open(&sealed, &totp_aad(&username, None))?;
            if let Some(step) = owner_totp::matching_step(&seed, code, now, last) {
                tx.execute(
                    "UPDATE members SET last_step=?2 WHERE username=?1",
                    params![username, step],
                )?;
            } else {
                mfa_ok = false
            }
        }
        let result = if password_ok && mfa_ok {
            tx.execute("UPDATE members SET failed=0 WHERE username=?1", [&username])?;
            PasswordLogin::Session(issue(&tx, &username, phase, now)?)
        } else {
            let fails = (failed + 1).min(3);
            tx.execute(
                "UPDATE members SET failed=?2,enabled=?3 WHERE username=?1",
                params![username, fails, fails < 3],
            )?;
            if fails == 3 {
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
            }
            PasswordLogin::Rejected
        };
        tx.commit()?;
        Ok(result)
    }

    /// Recheck owner session and its enrolled factor in the same transaction as writes.
    pub(in crate::portal) fn team_admin(
        &self,
        token: &str,
        action: AdminAction,
    ) -> Result<Option<Value>> {
        let Some(hash) = session_hash(token) else {
            return Ok(None);
        };
        let temp = if matches!(
            action,
            AdminAction::Invite { .. } | AdminAction::Reset { .. }
        ) {
            let password = temporary_password()?;
            let credential = hash_password(&password)?;
            Some((password, credential))
        } else {
            None
        };
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        if !session_live(&tx, hash.as_ref(), now)? || !owner_factor_enrolled(&tx)? {
            return Ok(None);
        }
        let reject = || Some(json!({"error":"Check the username, group, and account state."}));
        let result = match action {
            AdminAction::List => {
                let mut statement=tx.prepare("SELECT g.name,g.profile,g.allow_chat,g.allow_knowledge,g.tool_mask,g.knowledge_sources,coalesce(w.allow_mask,0) | iif(ww.group_name IS NULL,0,8)
                    FROM account_groups g LEFT JOIN workspace_group_access w ON w.group_name=g.name AND w.profile=g.profile
                    LEFT JOIN workspace_write_access ww ON ww.group_name=g.name AND ww.profile=g.profile ORDER BY g.name")?;
                let groups=statement.query_map([],|r|{
                    let sources: String=r.get(5)?;
                    let sources=serde_json::from_str::<Vec<String>>(&sources).ok().filter(|paths|valid_sources(paths)).unwrap_or_default();
                    Ok(json!({"name":r.get::<_,String>(0)?,"profile":r.get::<_,String>(1)?,"chat":r.get::<_,bool>(2)?,
                        "knowledge":r.get::<_,bool>(3)?,"tools":Tool::from_mask(r.get(4)?),"sources":sources,
                        "workspace":Permission::from_mask(r.get(6)?)}))
                })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut statement=tx.prepare("SELECT m.username,m.group_name,m.enabled,m.phase,m.mfa_required,m.denied_tools,coalesce(d.deny_mask,0) | iif(wd.username IS NULL,0,8)
                    FROM members m LEFT JOIN workspace_member_denial d ON d.username=m.username
                    LEFT JOIN workspace_write_denial wd ON wd.username=m.username ORDER BY m.username")?;
                let members=statement.query_map([],|r|Ok(json!({"username":r.get::<_,String>(0)?,"group":r.get::<_,String>(1)?,"enabled":r.get::<_,bool>(2)?,"phase":r.get::<_,i64>(3)?,"mfa_required":r.get::<_,bool>(4)?,"denied_tools":Tool::from_mask(r.get(5)?),"denied_workspace":Permission::from_mask(r.get(6)?)})))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                json!({"groups":groups,"members":members})
            }
            AdminAction::Preview { username, group } => {
                let (group, phase, restrictions) = match (username, group) {
                    (None, Some(group)) => {
                        let Some(group) = normalized_username(&group) else {
                            return Ok(reject());
                        };
                        (group, "proposed", 0)
                    }
                    (Some(username), None) => {
                        let Some(username) = normalized_username(&username) else {
                            return Ok(reject());
                        };
                        let Some((group, phase, enabled, expires, denied)) = tx.query_row(
                            "SELECT group_name,phase,enabled,temporary_expires,denied_tools FROM members WHERE username=?1",
                            [username],
                            |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,bool>(2)?,r.get::<_,Option<i64>>(3)?,r.get::<_,i64>(4)?)),
                        ).optional()? else {
                            return Ok(reject());
                        };
                        let phase = match (enabled, phase) {
                            (false, _) => "disabled",
                            (true, 0) if expires.is_some_and(|time| time <= now) => "expired",
                            (true, 0) => "password_pending",
                            (true, 1) => "mfa_pending",
                            (true, 2) => "active",
                            _ => return Ok(reject()),
                        };
                        (group, phase, denied)
                    }
                    _ => return Ok(reject()),
                };
                let Some((profile, chat, knowledge, tool_mask, sources)) = tx.query_row(
                    "SELECT profile,allow_chat,allow_knowledge,tool_mask,knowledge_sources FROM account_groups WHERE name=?1",
                    [&group],
                    |r| Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?,r.get::<_,bool>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?)),
                ).optional()? else {
                    return Ok(reject());
                };
                let sources = serde_json::from_str::<Vec<String>>(&sources)
                    .ok()
                    .filter(|paths| knowledge && valid_sources(paths))
                    .unwrap_or_default();
                json!({"group":group,"profile":profile,"state":phase,"chat":chat,
                    "knowledge":knowledge,"sources":sources,"group_tools":Tool::from_mask(tool_mask),
                    "tools":Tool::from_mask(tool_mask & !restrictions)})
            }
            AdminAction::SaveGroup {
                name,
                profile,
                chat,
                knowledge,
                sources,
                tools,
            } => {
                let Some(mask) = Tool::mask(&tools) else {
                    return Ok(reject());
                };
                if !valid_sources(&sources) || (!knowledge && !sources.is_empty()) {
                    return Ok(reject());
                }
                let (Some(name), true) = (
                    normalized_username(&name),
                    lauren::config::profile_name_valid(&profile),
                ) else {
                    return Ok(reject());
                };
                let count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM account_groups WHERE name<>?1",
                    [&name],
                    |r| r.get(0),
                )?;
                if count >= MAX_GROUPS {
                    return Ok(reject());
                }
                tx.execute("INSERT INTO account_groups(name,profile,allow_chat,allow_knowledge,tool_mask,knowledge_sources)
                    VALUES(?1,?2,?3,?4,?5,?6)
                    ON CONFLICT(name) DO UPDATE SET profile=excluded.profile, allow_chat=excluded.allow_chat,
                    allow_knowledge=excluded.allow_knowledge, tool_mask=excluded.tool_mask, knowledge_sources=excluded.knowledge_sources",
                    params![name,profile,chat,knowledge,mask,serde_json::to_string(&sources)?])?;
                tx.execute(
                    "DELETE FROM workspace_group_access WHERE group_name=?1 AND profile<>?2",
                    params![name, profile],
                )?;
                // New permissions always require the next request to re-resolve the group;
                // revoke open sessions, including in-progress invitations when editing a group.
                tx.execute("DELETE FROM member_sessions WHERE username IN (SELECT username FROM members WHERE group_name=?1)",[&name])?;
                json!({"ok":true})
            }
            AdminAction::RestrictTools {
                username,
                denied_tools,
            } => {
                let (Some(username), Some(mask)) =
                    (normalized_username(&username), Tool::mask(&denied_tools))
                else {
                    return Ok(reject());
                };
                if tx.execute(
                    "UPDATE members SET denied_tools=?2 WHERE username=?1",
                    params![username, mask],
                )? != 1
                {
                    return Ok(reject());
                }
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
                json!({"ok":true})
            }
            AdminAction::SaveWorkspace { group, allowed } => {
                let (Some(group), Some(mask)) =
                    (normalized_username(&group), Permission::mask(&allowed))
                else {
                    return Ok(reject());
                };
                if tx.execute("INSERT INTO workspace_group_access(group_name,profile,allow_mask)
                    SELECT name,profile,?2 FROM account_groups WHERE name=?1
                    ON CONFLICT(group_name) DO UPDATE SET profile=excluded.profile,allow_mask=excluded.allow_mask",
                    params![group,mask & 7])?!=1 { return Ok(reject()); }
                if mask & 8 != 0 {
                    tx.execute(
                        "INSERT INTO workspace_write_access(group_name,profile)
                        SELECT name,profile FROM account_groups WHERE name=?1
                        ON CONFLICT(group_name) DO UPDATE SET profile=excluded.profile",
                        [&group],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM workspace_write_access WHERE group_name=?1",
                        [&group],
                    )?;
                }
                tx.execute("DELETE FROM member_sessions WHERE username IN (SELECT username FROM members WHERE group_name=?1)",[&group])?;
                json!({"ok":true})
            }
            AdminAction::RestrictWorkspace { username, denied } => {
                let (Some(username), Some(mask)) =
                    (normalized_username(&username), Permission::mask(&denied))
                else {
                    return Ok(reject());
                };
                if tx.execute(
                    "INSERT INTO workspace_member_denial(username,deny_mask)
                    SELECT username,?2 FROM members WHERE username=?1
                    ON CONFLICT(username) DO UPDATE SET deny_mask=excluded.deny_mask",
                    params![username, mask & 7],
                )? != 1
                {
                    return Ok(reject());
                }
                if mask & 8 != 0 {
                    tx.execute(
                        "INSERT OR IGNORE INTO workspace_write_denial(username) VALUES (?1)",
                        [&username],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM workspace_write_denial WHERE username=?1",
                        [&username],
                    )?;
                }
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
                json!({"ok":true})
            }
            AdminAction::Invite { username, group } => {
                let (Some(username), Some(group)) =
                    (normalized_username(&username), normalized_username(&group))
                else {
                    return Ok(reject());
                };
                let count: i64 = tx.query_row("SELECT COUNT(*) FROM members", [], |r| r.get(0))?;
                if count >= MAX_MEMBERS {
                    return Ok(reject());
                }
                let Some((password, (salt, hash))) = temp else {
                    return Ok(reject());
                };
                if tx.execute("INSERT INTO members(username,group_name,password_salt,password_hash,phase,temporary_expires)
                    SELECT ?1,name,?3,?4,0,?5 FROM account_groups WHERE name=?2 AND NOT EXISTS(SELECT 1 FROM owner WHERE username=?1)
                    ON CONFLICT(username) DO NOTHING",
                    params![username,group,&salt[..],&hash[..],now+TEMP_AGE])?!=1 {return Ok(reject())}
                json!({"username":username,"temporary_password":password.as_str()})
            }
            AdminAction::Reset { username } => {
                let Some(username) = normalized_username(&username) else {
                    return Ok(reject());
                };
                let Some((password, (salt, hash))) = temp else {
                    return Ok(reject());
                };
                if tx.execute("UPDATE members SET password_salt=?2,password_hash=?3,phase=0,temporary_expires=?4,
                    failed=0,enabled=1,mfa_required=1,sealed=NULL,last_step=NULL WHERE username=?1",
                    params![username,&salt[..],&hash[..],now+TEMP_AGE])?!=1 {return Ok(reject())}
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
                json!({"username":username,"temporary_password":password.as_str()})
            }
            AdminAction::Assign { username, group } => {
                let (Some(username), Some(group)) =
                    (normalized_username(&username), normalized_username(&group))
                else {
                    return Ok(reject());
                };
                if tx.execute("UPDATE members SET group_name=?2 WHERE username=?1 AND EXISTS(SELECT 1 FROM account_groups WHERE name=?2)",params![username,group])?!=1 {return Ok(reject())}
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
                json!({"ok":true})
            }
            AdminAction::SetEnabled { username, enabled } => {
                let Some(username) = normalized_username(&username) else {
                    return Ok(reject());
                };
                if tx.execute(
                    "UPDATE members SET enabled=?2,failed=0 WHERE username=?1",
                    params![username, enabled],
                )? != 1
                {
                    return Ok(reject());
                }
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
                json!({"ok":true})
            }
            AdminAction::RequireMfa { username, required } => {
                let Some(username) = normalized_username(&username) else {
                    return Ok(reject());
                };
                if tx.execute("UPDATE members SET mfa_required=?2,
                    phase=CASE WHEN phase=0 THEN 0 WHEN ?2 THEN 1 ELSE 2 END,sealed=NULL,last_step=NULL
                    WHERE username=?1 AND phase=2 AND mfa_required<>?2",params![username,required])?!=1 {return Ok(reject())}
                tx.execute("DELETE FROM member_sessions WHERE username=?1", [&username])?;
                json!({"ok":true})
            }
        };
        tx.commit()?;
        Ok(Some(result))
    }

    pub(in crate::portal) fn enroll_member(
        &self,
        token: &str,
        action: EnrollAction,
        key: &TotpKey,
    ) -> Result<Option<(Value, Option<String>)>> {
        let Some(hash) = session_hash(token) else {
            return Ok(None);
        };
        let new_credential = if let EnrollAction::Change { password } = &action {
            if !valid_new_password(password) {
                return Ok(None);
            }
            // Do not run the KDF until the limited enrollment session is known.
            let Some(member) = self.member(token)?.filter(|r| r.phase == 0) else {
                return Ok(None);
            };
            let old = self.connect()?.query_row(
                "SELECT password_salt,password_hash FROM members WHERE username=?1",
                [&member.username],
                |r| Ok((r.get(0)?, Zeroizing::new(r.get(1)?))),
            )?;
            if verify_password(password, &old) {
                return Ok(None);
            }
            Some(hash_password(password)?)
        } else {
            None
        };
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let Some(member) = live(&tx, hash.as_ref(), now)? else {
            return Ok(None);
        };
        let result = match action {
            EnrollAction::Change { password } if member.phase == 0 => {
                let _password = Zeroizing::new(password);
                // The live limited session is bound to the unchanged credential.
                // All password rotations revoke every session in the same transaction.
                let Some((salt, credential)) = new_credential else {
                    return Ok(None);
                };
                let phase = if member.mfa_required { 1 } else { 2 };
                tx.execute("UPDATE members SET password_salt=?2,password_hash=?3,phase=?4,temporary_expires=NULL,failed=0 WHERE username=?1",
                    params![member.username,&salt[..],&credential[..],phase])?;
                tx.execute(
                    "DELETE FROM member_sessions WHERE username=?1",
                    [&member.username],
                )?;
                (
                    json!({"phase":phase}),
                    Some(issue(&tx, &member.username, phase, now)?),
                )
            }
            EnrollAction::BeginMfa if member.phase == 1 && member.mfa_required => {
                let seed = owner_totp::new_seed()?;
                let sealed = key.seal(&seed, &totp_aad(&member.username, Some(hash.as_ref())))?;
                tx.execute("UPDATE member_sessions SET pending=?2,pending_expires=?3,pending_fails=0 WHERE digest=?1",
                    params![hash.as_ref(),sealed,now+ENROLLMENT_LIFETIME_SECS])?;
                (
                    crate::portal::totp_setup_response(owner_totp::base32(&seed).as_str()),
                    None,
                )
            }
            EnrollAction::ConfirmMfa { code } if member.phase == 1 && member.mfa_required => {
                let code = Zeroizing::new(code);
                let pending: Option<(Vec<u8>,i64)>=tx.query_row(
                    "SELECT pending,pending_fails FROM member_sessions WHERE digest=?1 AND pending IS NOT NULL AND pending_expires>?2",
                    params![hash.as_ref(),now],|r|Ok((r.get(0)?,r.get(1)?))
                ).optional()?;
                let Some((sealed, failed)) = pending else {
                    return Ok(None);
                };
                let seed = key.open(&sealed, &totp_aad(&member.username, Some(hash.as_ref())))?;
                let Some(step) = owner_totp::matching_step(&seed, &code, now, None) else {
                    if failed >= 2 {
                        tx.execute(
                            "DELETE FROM member_sessions WHERE digest=?1",
                            [hash.as_ref()],
                        )?;
                    } else {
                        tx.execute("UPDATE member_sessions SET pending_fails=pending_fails+1 WHERE digest=?1",[hash.as_ref()])?;
                    }
                    tx.commit()?;
                    return Ok(None);
                };
                let sealed = key.seal(&seed, &totp_aad(&member.username, None))?;
                tx.execute(
                    "UPDATE members SET phase=2,sealed=?2,last_step=?3,failed=0 WHERE username=?1",
                    params![member.username, sealed, step],
                )?;
                tx.execute(
                    "DELETE FROM member_sessions WHERE username=?1",
                    [&member.username],
                )?;
                (
                    json!({"phase":2}),
                    Some(issue(&tx, &member.username, 2, now)?),
                )
            }
            _ => return Ok(None),
        };
        tx.commit()?;
        Ok(Some(result))
    }
}

impl AccountStore {
    /// Serialize a bounded local history operation with member revocations. Never hold
    /// this transaction over model inference or take the history DB lock first.
    pub(in crate::portal) fn with_member_chat<T>(
        &self,
        token: &str,
        expected: &MemberAccess,
        work: impl FnOnce([u8; 16]) -> Result<T>,
    ) -> Result<Option<T>> {
        let Some(hash) = session_hash(token) else {
            return Ok(None);
        };
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(current) = live(&tx, hash.as_ref(), epoch()?)? else {
            return Ok(None);
        };
        if current.phase != 2
            || !current.chat
            || current.username != expected.username
            || current.profile != expected.profile
        {
            return Ok(None);
        }
        // Immutable and random per account installation. Replacing the account DB
        // cannot connect a newly invited, reused username to the former DB's history.
        let scope = tx.query_row(
            "SELECT owner_handle FROM owner_passkey WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        let value = work(scope)?;
        tx.commit()?;
        Ok(Some(value))
    }
}

impl AccountStore {
    /// Serialize local workspace operations with logout, revocation and group changes.
    /// The work must be bounded and must not do network I/O or take an account lock.
    pub(in crate::portal) fn with_workspace<T>(
        &self,
        token: &str,
        profile: &str,
        permission: Permission,
        owner_only: bool,
        work: impl FnOnce(&str) -> Result<T>,
    ) -> Result<Option<T>> {
        let Some(hash) = session_hash(token) else {
            return Ok(None);
        };
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = epoch()?;
        let owner = session_live(&tx, hash.as_ref(), now)?;
        let actor = if owner {
            "owner".to_owned()
        } else {
            if owner_only {
                return Ok(None);
            }
            let Some(member) = live(&tx, hash.as_ref(), now)? else {
                return Ok(None);
            };
            if member.phase != 2
                || member.profile != profile
                || !member.workspace.contains(&permission)
            {
                return Ok(None);
            }
            format!("member/{}", member.username)
        };
        let scope: Vec<u8> = tx.query_row(
            "SELECT owner_handle FROM owner_passkey WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(scope.len() == 16, "Workspace principal unavailable.");
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(b"lauren/workspace-account/v1/");
        digest.update(&scope);
        digest.update(actor.as_bytes());
        let mut stable = String::with_capacity(64);
        use std::fmt::Write as _;
        for byte in digest.finish().as_ref() {
            write!(stable, "{byte:02x}")?;
        }
        let result = work(&stable)?;
        tx.commit()?;
        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_write_is_granted_and_denied_through_side_tables() -> Result<()> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE account_groups (name TEXT PRIMARY KEY, allow_chat INTEGER, allow_knowledge INTEGER,
                 profile TEXT, tool_mask INTEGER, knowledge_sources TEXT);
             CREATE TABLE members (username TEXT PRIMARY KEY, phase INTEGER, mfa_required INTEGER,
                 denied_tools INTEGER, group_name TEXT, enabled INTEGER, temporary_expires INTEGER);
             CREATE TABLE member_sessions (digest BLOB, expires INTEGER, username TEXT, phase INTEGER);
             INSERT INTO account_groups VALUES ('team',0,0,'personal',0,'[]');
             INSERT INTO members VALUES ('ana',1,0,0,'team',1,0);
             INSERT INTO member_sessions VALUES (x'01',100,'ana',1);",
        )?;
        let tx = conn.transaction()?;
        ensure_workspace_permissions(&tx)?;
        tx.commit()?;
        let granted = |conn: &Connection| -> Result<Vec<Permission>> {
            Ok(live(conn, &[1], 10)?.expect("live session").workspace)
        };
        conn.execute(
            "INSERT INTO workspace_group_access VALUES ('team','personal',2)",
            [],
        )?;
        assert_eq!(granted(&conn)?, vec![Permission::Files]);
        conn.execute(
            "INSERT INTO workspace_write_access VALUES ('team','personal')",
            [],
        )?;
        assert_eq!(
            granted(&conn)?,
            vec![Permission::Files, Permission::FilesWrite]
        );
        conn.execute("UPDATE workspace_write_access SET profile='other'", [])?;
        assert_eq!(granted(&conn)?, vec![Permission::Files]);
        conn.execute("UPDATE workspace_write_access SET profile='personal'", [])?;
        conn.execute("INSERT INTO workspace_write_denial VALUES ('ana')", [])?;
        assert_eq!(granted(&conn)?, vec![Permission::Files]);
        Ok(())
    }
}
