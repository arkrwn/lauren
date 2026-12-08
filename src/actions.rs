//! Manager-reviewed actions. Model output never enters this dispatcher.
use anyhow::{Context, Result, ensure};
use lauren::config::{McpServer, Profile, ReviewedAction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
struct Request {
    // Older state files contain only pin requests and pins.
    #[serde(default)]
    action: ReviewedAction,
    actor: String,
    conversation: String,
    text: String,
    created: u64,
    #[serde(default)]
    private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<Vec<u8>>,
}

impl Request {
    fn parse(arguments: &str, scope: &Scope, profile: &Profile, now: u64) -> Option<Self> {
        let (action, text) = if let Some(text) = arguments.strip_prefix("pin ") {
            (ReviewedAction::Pin, text.trim())
        } else if let Some(text) = arguments.strip_prefix("tool word-count ") {
            (ReviewedAction::ToolWordCount, text.trim())
        } else if let Some(text) = arguments.strip_prefix("tool web-search ") {
            (ReviewedAction::BuiltinWebSearch, text.trim())
        } else if let Some(text) = arguments.strip_prefix("mcp ") {
            (ReviewedAction::McpTool, text.trim())
        } else if arguments == "system version" {
            (ReviewedAction::SystemVersion, "")
        } else {
            return None;
        };
        if (action != ReviewedAction::SystemVersion && text.is_empty())
            || text.len() > 512
            || text.chars().any(char::is_control)
        {
            return None;
        }
        let (text, binding) = if action == ReviewedAction::McpTool {
            let (target, _, server, args) = mcp_request(profile, text)?;
            (format!("{target} {args}"), Some(server_binding(server)?))
        } else if action == ReviewedAction::BuiltinWebSearch {
            let search = profile.builtin_tools.resolve(text, scope.private).ok()?;
            (text.into(), Some(search.binding))
        } else {
            (text.into(), None)
        };
        Some(Self {
            action,
            actor: scope.actor.clone(),
            conversation: scope.conversation.clone(),
            text,
            created: now,
            private: scope.private,
            binding,
        })
    }

    // A request may outlive a daemon restart and a change of role or allowlist.
    fn still_allowed(&self, profile: &Profile) -> bool {
        if !profile.permissions.allows(&self.actor, self.action) {
            return false;
        }
        if self.action == ReviewedAction::McpTool
            && !mcp_request(profile, &self.text).is_some_and(|(_, _, server, _)| {
                self.binding.is_some() && server_binding(server) == self.binding
            })
        {
            return false;
        }
        if self.action == ReviewedAction::BuiltinWebSearch
            && !profile
                .builtin_tools
                .resolve(&self.text, self.private)
                .is_ok_and(|search| self.binding.as_ref() == Some(&search.binding))
        {
            return false;
        }
        match self.actor.split_once(':') {
            Some(("telegram", id)) => profile.telegram.as_ref().is_some_and(|cfg| {
                id.parse::<i64>()
                    .is_ok_and(|id| cfg.allowed_users.contains(&id))
            }),
            Some(("slack", id)) => profile.slack.as_ref().is_some_and(|cfg| {
                cfg.allowed_users.iter().any(|user| user == id)
                    && self
                        .conversation
                        .strip_prefix("slack:")
                        .and_then(|s| s.split_once(':'))
                        .is_some_and(|(channel, _)| {
                            self.private || cfg.allowed_channels.iter().any(|c| c == channel)
                        })
            }),
            Some(("whatsapp", jid)) => profile.whatsapp.as_ref().is_some_and(|cfg| {
                jid.strip_suffix("@s.whatsapp.net")
                    .is_some_and(|number| cfg.allowed_users.iter().any(|user| user == number))
            }),
            _ => false,
        }
    }

    fn description(&self) -> String {
        match self.action {
            ReviewedAction::Pin => format!("pin {:?}", self.text),
            ReviewedAction::ToolWordCount => format!("tool word-count {:?}", self.text),
            ReviewedAction::SystemVersion => "system version".into(),
            ReviewedAction::McpTool => format!("mcp {}", self.text),
            ReviewedAction::BuiltinWebSearch => format!("tool web-search {:?}", self.text),
        }
    }
}

fn server_binding(server: &McpServer) -> Option<Vec<u8>> {
    let config = serde_json::to_vec(server).ok()?;
    Some(
        ring::digest::digest(&ring::digest::SHA256, &config)
            .as_ref()
            .to_vec(),
    )
}

fn mcp_request<'a, 'b>(
    profile: &'a Profile,
    text: &'b str,
) -> Option<(&'b str, &'b str, &'a McpServer, Value)> {
    let (target, json) = text.split_once(' ')?;
    let (server, tool) = target.split_once('/')?;
    let server = profile.mcp.get(server)?;
    if !server.tools.iter().any(|name| name == tool) {
        return None;
    }
    let args: Value = serde_json::from_str(json).ok()?;
    args.is_object().then_some((target, tool, server, args))
}

pub(crate) struct McpCall {
    id: String,
    scope: Scope,
    action: ReviewedAction,
    pub server: McpServer,
    pub tool: String,
    pub arguments: Value,
}

#[derive(Deserialize, Serialize)]
struct ActionResult {
    id: String,
    actor: String,
    conversation: String,
    action: ReviewedAction,
    output: String,
}

#[derive(Deserialize, Serialize)]
struct Audit {
    time: u64,
    actor: String,
    id: String,
    decision: String,
    #[serde(default)]
    action: Option<ReviewedAction>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    requester: Option<String>,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    pending: BTreeMap<String, Request>,
    pins: Vec<Request>,
    #[serde(default)]
    results: Vec<ActionResult>,
    audit: Vec<Audit>,
}

impl State {
    fn record(
        &mut self,
        profile: &str,
        actor: &str,
        id: &str,
        decision: &str,
        request: &Request,
        time: u64,
    ) {
        if self.audit.len() >= 512 {
            self.audit.remove(0);
        }
        self.audit.push(Audit {
            time,
            actor: actor.into(),
            id: id.into(),
            decision: decision.into(),
            action: Some(request.action),
            profile: Some(profile.into()),
            requester: Some(request.actor.clone()),
            conversation: Some(request.conversation.clone()),
            arguments: Some(request.text.clone()),
        });
    }
    fn apply(
        &mut self,
        text: &str,
        scope: &Scope,
        profile_name: &str,
        profile: &Profile,
        now: u64,
        call: &mut Option<McpCall>,
    ) -> Result<String> {
        self.pending
            .retain(|_, pin| now.saturating_sub(pin.created) < PENDING_TTL && pin.created <= now);
        let (cmd, arguments) = text.split_once(' ').unwrap_or((text, ""));
        let policy = &profile.permissions;
        let manager = policy.managers.contains(&scope.actor);
        let visible = |pin: &Request| {
            pin.conversation == scope.conversation
                || (scope.private
                    && pin.actor.split_once(':').map(|p| p.0)
                        == scope.actor.split_once(':').map(|p| p.0))
        };
        match cmd {
            "/request" => {
                let Some(request) = Request::parse(arguments, scope, profile, now)
                    .filter(|request| request.still_allowed(profile))
                else {
                    return Ok("Denied by this profile's action policy.".into());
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
                self.record(profile_name, &scope.actor, &id, "requested", &request, now);
                self.pending.insert(id.clone(), request);
                Ok(format!(
                    "Action request {id} awaits a different manager for 10 minutes."
                ))
            }
            "/pins" if arguments.is_empty() && policy.allows(&scope.actor, ReviewedAction::Pin) => {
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
            "/results" if arguments.is_empty() && policy.reviews_enabled() => {
                let outputs: Vec<_> = self
                    .results
                    .iter()
                    .rev()
                    .filter(|result| {
                        result.actor == scope.actor
                            && result.conversation == scope.conversation
                            && policy.allows(&scope.actor, result.action)
                    })
                    .take(5)
                    .map(|result| format!("{} {}", result.id, result.output))
                    .collect();
                Ok(if outputs.is_empty() {
                    "No approved action results in this chat.".into()
                } else {
                    outputs.join("\n")
                })
            }
            "/requests" if arguments.is_empty() && policy.reviews_enabled() && manager => {
                let items: Vec<_> = self
                    .pending
                    .iter()
                    .filter(|(_, p)| {
                        visible(p) && p.actor != scope.actor && p.still_allowed(profile)
                    })
                    .take(4)
                    .map(|(id, p)| {
                        format!(
                            "{id} from {} in {}\n  {}",
                            p.actor,
                            p.conversation,
                            p.description()
                        )
                    })
                    .collect();
                Ok(if items.is_empty() {
                    "No pending requests in scope.".into()
                } else {
                    items.join("\n")
                })
            }
            "/approve" | "/deny" if policy.reviews_enabled() && manager => {
                let id = arguments.trim();
                let Some(request) = self
                    .pending
                    .get(id)
                    .filter(|r| visible(r) && r.actor != scope.actor && r.still_allowed(profile))
                else {
                    return Ok("Denied. No eligible request in scope.".into());
                };
                let action = request.action;
                if cmd == "/approve" && action == ReviewedAction::Pin && self.pins.len() >= 256 {
                    return Ok("Pin storage is full.".into());
                }
                let request = self.pending.remove(id).context("approval expired")?;
                if cmd == "/deny" {
                    self.record(profile_name, &scope.actor, id, "denied", &request, now);
                    return Ok("Action request denied.".into());
                }
                self.record(profile_name, &scope.actor, id, "approved", &request, now);
                let output = match action {
                    ReviewedAction::Pin => {
                        self.pins.push(request);
                        return Ok("Pin approved and saved.".into());
                    }
                    ReviewedAction::ToolWordCount => {
                        format!("Word count: {}", request.text.split_whitespace().count())
                    }
                    ReviewedAction::McpTool | ReviewedAction::BuiltinWebSearch => {
                        let (server, tool, arguments) = if action
                            == ReviewedAction::BuiltinWebSearch
                        {
                            let search = profile
                                .builtin_tools
                                .resolve(&request.text, request.private)?;
                            (search.server, search.tool, search.arguments)
                        } else {
                            let (_, tool, server, arguments) = mcp_request(profile, &request.text)
                                .context("MCP request is unavailable")?;
                            (server.clone(), tool.into(), arguments)
                        };
                        *call = Some(McpCall {
                            id: id.into(),
                            scope: Scope {
                                actor: request.actor,
                                conversation: request.conversation,
                                private: request.private,
                            },
                            action,
                            server,
                            tool,
                            arguments,
                        });
                        return Ok("MCP request approved.".into());
                    }
                    ReviewedAction::SystemVersion => {
                        format!("Lauren version {}", env!("CARGO_PKG_VERSION"))
                    }
                };
                if self.results.len() >= 256 {
                    self.results.remove(0);
                }
                self.results.push(ActionResult {
                    id: id.into(),
                    actor: request.actor,
                    conversation: request.conversation,
                    action,
                    output: output.clone(),
                });
                Ok(output)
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
                | "/results"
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

#[cfg(test)]
pub fn dispatch(
    directory: &Path,
    profile_name: &str,
    text: &str,
    scope: &Scope,
    profile: &Profile,
) -> Result<String> {
    Ok(dispatch_turn(directory, profile_name, text, scope, profile)?.0)
}

pub(crate) fn dispatch_turn(
    directory: &Path,
    profile_name: &str,
    text: &str,
    scope: &Scope,
    profile: &Profile,
) -> Result<(String, Option<McpCall>)> {
    let policy = &profile.permissions;
    let permitted = policy.reviews_enabled()
        && match text.split_whitespace().next() {
            Some("/request" | "/results") => true,
            Some("/pins") => policy.allows(&scope.actor, ReviewedAction::Pin),
            Some("/requests" | "/approve" | "/deny") => policy.managers.contains(&scope.actor),
            _ => false,
        };
    if !permitted {
        return Ok(("Denied by this profile's action policy.".into(), None));
    }
    update_state(directory, profile_name, |state| {
        let mut call = None;
        let reply = state.apply(
            text,
            scope,
            profile_name,
            profile,
            crate::telegram_receipts::now()?,
            &mut call,
        )?;
        Ok((reply, call))
    })
}

pub(crate) fn save_mcp_result(
    directory: &Path,
    profile: &str,
    call: McpCall,
    output: String,
) -> Result<()> {
    update_state(directory, profile, |state| {
        if state.results.len() >= 256 {
            state.results.remove(0);
        }
        state.results.push(ActionResult {
            id: call.id,
            actor: call.scope.actor,
            conversation: call.scope.conversation,
            action: call.action,
            output,
        });
        Ok(())
    })
}

fn update_state<T>(
    directory: &Path,
    profile_name: &str,
    change: impl FnOnce(&mut State) -> Result<T>,
) -> Result<T> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let path = directory.join(format!(".lauren-actions-{profile_name}.json"));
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
    let result = change(&mut state)?;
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

    use lauren::config::Permissions;

    fn profile(permissions: Permissions) -> Profile {
        let mut cfg: Profile = toml::from_str(
            r#"
provider = "fixture"
model = "fixture"
soul = "fixture"
[telegram]
token_env = "FIXTURE"
allowed_users = [1, 2, 3]
"#,
        )
        .unwrap();
        cfg.permissions = permissions;
        cfg
    }

    fn dm(actor: &str) -> Scope {
        Scope {
            actor: format!("telegram:{actor}"),
            conversation: format!("telegram:{actor}"),
            private: true,
        }
    }

    #[test]
    fn mcp_requires_durable_exact_approval_and_current_destination() {
        let dir = tempfile::tempdir().unwrap();
        let user = dm("1");
        let manager = dm("2");
        let mut profile = profile(Permissions {
            managers: vec![manager.actor.clone()],
            user_actions: [ReviewedAction::McpTool].into(),
            ..Permissions::default()
        });
        profile.mcp.insert(
            "catalog".into(),
            lauren::config::McpServer {
                endpoint: "http://127.0.0.1:8000/mcp".into(),
                token_env: None,
                oauth_expires_unix: None,
                stdio: None,
                legacy_sse: false,
                header_env: Default::default(),
                tools: vec!["search".into()],
            },
        );
        let run = |profile: &Profile, actor: &Scope, command: &str| {
            dispatch_turn(dir.path(), "fixture", command, actor, profile).unwrap()
        };
        let (request, call) = run(
            &profile,
            &user,
            r#"/request mcp catalog/search {"q":"fixture"}"#,
        );
        assert!(call.is_none());
        let id = request.split_whitespace().nth(2).unwrap();
        let approval = format!("/approve {id}");
        assert!(run(&profile, &user, &approval).1.is_none());
        let mut changed = profile.clone();
        changed
            .mcp
            .get_mut("catalog")
            .unwrap()
            .endpoint
            .push_str("/other");
        assert!(run(&changed, &manager, &approval).1.is_none());
        let mut changed = profile.clone();
        changed
            .mcp
            .get_mut("catalog")
            .unwrap()
            .header_env
            .insert("x-api-key".into(), "MCP_DIFFERENT_KEY".into());
        assert!(run(&changed, &manager, &approval).1.is_none());
        let (_, call) = run(&profile, &manager, &approval);
        let call = call.unwrap();
        assert_eq!(call.tool, "search");
        assert_eq!(call.arguments["q"], "fixture");
        assert!(run(&profile, &manager, &approval).1.is_none());
    }

    #[test]
    fn builtin_search_requires_private_same_profile_review_and_current_policy() {
        let dir = tempfile::tempdir().unwrap();
        let user = dm("1");
        let manager = dm("2");
        let public = Scope {
            private: false,
            ..dm("1")
        };
        let mut settings = profile(Permissions {
            managers: vec![manager.actor.clone()],
            user_actions: [ReviewedAction::BuiltinWebSearch].into(),
            ..Permissions::default()
        });
        let command = "/request tool web-search exact public fixture";
        let run = |profile_name, settings: &Profile, actor: &Scope, command: &str| {
            dispatch_turn(dir.path(), profile_name, command, actor, settings).unwrap()
        };
        assert!(run("a", &settings, &user, command).0.starts_with("Denied"));
        settings.builtin_tools = toml::from_str(
            r#"[web_search]
enabled = true
endpoint = "http://127.0.0.1:8000/mcp"
tool = "search"
query_argument = "q"
"#,
        )
        .unwrap();
        assert!(
            run("a", &settings, &public, command)
                .0
                .starts_with("Denied")
        );
        let (receipt, call) = run("a", &settings, &user, command);
        assert!(call.is_none());
        let id = receipt.split_whitespace().nth(2).unwrap();
        let approval = format!("/approve {id}");
        assert!(run("b", &settings, &manager, &approval).1.is_none());
        assert!(run("a", &settings, &user, &approval).1.is_none());
        assert!(run("a", &settings, &dm("3"), &approval).1.is_none());
        let mut changed = settings.clone();
        changed.builtin_tools.web_search.as_mut().unwrap().enabled = false;
        assert!(run("a", &changed, &manager, &approval).1.is_none());
        let search = changed.builtin_tools.web_search.as_mut().unwrap();
        search.enabled = true;
        search.endpoint.push_str("/new");
        assert!(run("a", &changed, &manager, &approval).1.is_none());
        let call = run("a", &settings, &manager, &approval).1.unwrap();
        assert!(call.action == ReviewedAction::BuiltinWebSearch);
        assert_eq!(call.tool, "search");
        assert_eq!(
            call.arguments,
            serde_json::json!({"q": "exact public fixture"})
        );
        save_mcp_result(dir.path(), "a", call, "fixture answer".into()).unwrap();
        assert!(
            run("a", &settings, &user, "/results")
                .0
                .contains("fixture answer")
        );
        assert!(
            !run("b", &settings, &user, "/results")
                .0
                .contains("fixture answer")
        );
        let mut mcp_only = settings.clone();
        mcp_only.permissions.user_actions = [ReviewedAction::McpTool].into();
        assert!(
            !run("a", &mcp_only, &user, "/results")
                .0
                .contains("fixture answer")
        );
        assert!(run("a", &settings, &manager, &approval).1.is_none());
    }

    #[test]
    fn approval_is_scoped_single_use_and_persisted_with_the_action() {
        let dir = tempfile::tempdir().unwrap();
        let user = dm("1");
        let manager = dm("2");
        let settings = profile(Permissions {
            managers: vec![user.actor.clone(), manager.actor.clone(), "slack:U3".into()],
            reviewed_pins: true,
            ..Permissions::default()
        });
        let run = |profile, scope: &Scope, cmd: &str| {
            dispatch(dir.path(), profile, cmd, scope, &settings).unwrap()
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
    fn tool_requires_exact_review_and_current_role_grant() {
        let dir = tempfile::tempdir().unwrap();
        let user = dm("1");
        let manager = dm("2");
        let mut settings = profile(Permissions {
            managers: vec![manager.actor.clone()],
            reviewed_pins: true,
            ..Permissions::default()
        });
        let run = |settings: &Profile, actor: &Scope, command: &str| {
            dispatch(dir.path(), "a", command, actor, settings).unwrap()
        };
        let command = "/request tool word-count /approve forged-id";
        assert!(run(&settings, &user, command).starts_with("Denied"));
        settings
            .permissions
            .user_actions
            .insert(ReviewedAction::ToolWordCount);
        let request = run(&settings, &user, command);
        let id = request.split_whitespace().nth(2).unwrap();
        let approve = format!("/approve {id}");
        assert!(run(&settings, &user, &approve).starts_with("Denied"));
        assert!(run(&settings, &manager, &format!("{approve} changed")).starts_with("Denied"));
        assert!(run(&settings, &manager, "/requests").contains("/approve forged-id"));
        settings.permissions.user_actions.clear();
        assert!(run(&settings, &manager, &approve).starts_with("Denied"));
        settings
            .permissions
            .user_actions
            .insert(ReviewedAction::ToolWordCount);
        assert_eq!(run(&settings, &manager, &approve), "Word count: 2");
        assert!(run(&settings, &manager, &approve).starts_with("Denied"));
        assert!(run(&settings, &user, "/results").ends_with("Word count: 2"));
        assert!(!run(&settings, &manager, "/results").contains("Word count"));
        let audit: State =
            serde_json::from_slice(&fs::read(dir.path().join(".lauren-actions-a.json")).unwrap())
                .unwrap();
        let approved = audit.audit.last().unwrap();
        assert_eq!(approved.arguments.as_deref(), Some("/approve forged-id"));
        assert_eq!(approved.action, Some(ReviewedAction::ToolWordCount));
        assert_eq!(approved.requester.as_deref(), Some(user.actor.as_str()));
        assert_eq!(approved.profile.as_deref(), Some("a"));
    }

    #[test]
    fn expired_requests_and_unconfigured_capabilities_stay_denied() {
        let mut state = State::default();
        let manager = dm("2");
        let settings = profile(Permissions {
            managers: vec![manager.actor.clone()],
            reviewed_pins: true,
            ..Permissions::default()
        });
        let request = state
            .apply(
                "/request pin sample",
                &dm("1"),
                "a",
                &settings,
                100,
                &mut None,
            )
            .unwrap();
        let id = request.split_whitespace().nth(2).unwrap();
        assert!(
            state
                .apply(
                    &format!("/approve {id}"),
                    &manager,
                    "a",
                    &settings,
                    700,
                    &mut None
                )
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
                    .apply(
                        cmd,
                        &manager,
                        "a",
                        &profile(Permissions::default()),
                        701,
                        &mut None
                    )
                    .unwrap()
                    .starts_with("Denied")
            );
        }
        assert!(state.pins.is_empty());
    }
}
