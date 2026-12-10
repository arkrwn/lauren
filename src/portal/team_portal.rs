#[path = "member_history.rs"]
mod member_history;

use super::{
    account_auth::team::{AdminAction, EnrollAction, MemberAccess},
    *,
};
use lauren::{
    config::{Profile, secret},
    provider::ModelTurn,
    vault::Vault,
};
use zeroize::Zeroizing;

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Workspace {
    Chat {
        prompt: String,
        conversation: Option<member_history::Reference>,
        #[serde(default)]
        include_recent: bool,
    },
    ChatList,
    ChatCreate {
        title: String,
    },
    ChatRead {
        id: String,
    },
    ChatRename {
        conversation: member_history::Reference,
        title: String,
    },
    ChatDelete {
        conversation: member_history::Reference,
    },
    Search {
        query: String,
    },
    Tool {
        tool: team_tools::Tool,
        input: String,
    },
}

static MEMBER_IO: Semaphore = Semaphore::const_new(4);

fn authorize_member(
    accounts: &PortalAccounts,
    token: &str,
    original: &MemberAccess,
    chat: bool,
    require_tasks: bool,
) -> Result<bool> {
    Ok(accounts.store.member(token)?.is_some_and(|m| {
        m.phase == 2
            && m.profile == original.profile
            && m.username == original.username
            && (!require_tasks
                || m.workspace
                    .contains(&super::workspace_access::Permission::Tasks))
            && if chat { m.chat } else { m.knowledge }
    }))
}

pub(super) async fn handle(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    route: &str,
    session: Option<Zeroizing<String>>,
    body: Value,
) -> Reply {
    let Some(session) = session else {
        return error(StatusCode::UNAUTHORIZED, "Sign in to Lauren.");
    };
    if route == "/api/team/workspace" {
        let Ok(action) = serde_json::from_value::<Workspace>(body) else {
            return error(StatusCode::BAD_REQUEST, "Invalid workspace request.");
        };
        return match workspace(accounts, path, session, action, None).await {
            Ok(Some(value)) if value.get("error").is_some() => data(StatusCode::BAD_REQUEST, value),
            Ok(Some(value)) => data(StatusCode::OK, value),
            Ok(None) => error(StatusCode::FORBIDDEN, "This group cannot use that feature."),
            Err(err) => match err.downcast_ref::<member_history::Rejected>() {
                Some(reason) => error(
                    match reason {
                        member_history::Rejected::Missing => StatusCode::NOT_FOUND,
                        member_history::Rejected::Conflict | member_history::Rejected::Full => {
                            StatusCode::CONFLICT
                        }
                        member_history::Rejected::Invalid => StatusCode::BAD_REQUEST,
                    },
                    &reason.to_string(),
                ),
                None => error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "The shared feature is unavailable. Ask the owner to check its configuration.",
                ),
            },
        };
    }
    let Ok(permit) = Arc::clone(&accounts.kdf).try_acquire_owned() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Wait for the current account operation.",
        );
    };
    let admin = route == "/api/team/admin";
    let response = tokio::task::spawn_blocking(move || -> Result<_> {
        let _permit = permit;
        if admin {
            if !accounts.store.authenticate(&session)? {
                return Ok(error(
                    StatusCode::FORBIDDEN,
                    "An owner session is required.",
                ));
            }
            let Ok(action) = serde_json::from_value::<AdminAction>(body) else {
                return Ok(error(
                    StatusCode::BAD_REQUEST,
                    "Invalid administration request.",
                ));
            };
            if let AdminAction::SaveGroup { profile, .. } = &action {
                let (_, config) = settings_store::snapshot(&path)?;
                if !config.profiles.contains_key(profile) {
                    return Ok(error(StatusCode::BAD_REQUEST, "Choose a saved profile."));
                }
            }
            Ok(match accounts.store.team_admin(&session, action)? {
                Some(value) if value.get("error").is_some() => data(StatusCode::BAD_REQUEST, value),
                Some(value) => data(StatusCode::OK, value),
                None => error(
                    StatusCode::FORBIDDEN,
                    "Owner MFA and an owner session are required.",
                ),
            })
        } else {
            let Some(key) = accounts.totp_key.as_ref() else {
                return Ok(error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Authenticator setup is unavailable.",
                ));
            };
            let Ok(action) = serde_json::from_value::<EnrollAction>(body) else {
                return Ok(error(
                    StatusCode::BAD_REQUEST,
                    "Invalid enrollment request.",
                ));
            };
            Ok(match accounts.store.enroll_member(&session, action, key)? {
                Some((mut value, Some(next))) => {
                    let next = Zeroizing::new(next);
                    let mut reply = account_response(Some(&next));
                    value["authenticated"] = json!(true);
                    *reply.body_mut() = data(StatusCode::OK, value).into_body();
                    reply
                }
                Some((value, None)) => data(StatusCode::OK, value),
                None => error(
                    StatusCode::FORBIDDEN,
                    "Enrollment step rejected. Check the fields or sign in again.",
                ),
            })
        }
    })
    .await;
    match response {
        Ok(Ok(reply)) => reply,
        _ => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Account operation unavailable.",
        ),
    }
}

fn member_history_store<'a>(
    config: &'a std::path::Path,
    member: &'a MemberAccess,
    installation: [u8; 16],
) -> member_history::Store<'a> {
    member_history::Store {
        config,
        profile: &member.profile,
        username: &member.username,
        installation,
    }
}

pub(super) async fn task_answer(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Zeroizing<String>,
    name: &str,
    prompt: String,
) -> Result<Option<String>> {
    let value = workspace(
        accounts,
        path,
        session,
        Workspace::Chat {
            prompt,
            conversation: None,
            include_recent: false,
        },
        Some(name),
    )
    .await?;
    Ok(value.and_then(|response| response["reply"].as_str().map(str::to_owned)))
}

async fn workspace(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Zeroizing<String>,
    action: Workspace,
    task_profile: Option<&str>,
) -> Result<Option<Value>> {
    let _permit = MEMBER_IO
        .try_acquire()
        .context("Shared workspace is busy.")?;
    let check = Arc::clone(&accounts);
    let lookup_session = session.clone();
    let Some(member) =
        tokio::task::spawn_blocking(move || check.store.member(&lookup_session)).await??
    else {
        return Ok(None);
    };
    if member.phase != 2
        || task_profile.is_some_and(|profile| {
            member.profile != profile
                || !member
                    .workspace
                    .contains(&super::workspace_access::Permission::Tasks)
        })
    {
        return Ok(None);
    }
    match action {
        Workspace::Tool { tool, input } if member.tools.contains(&tool) => {
            let permitted = || -> Result<bool> {
                Ok(accounts.store.member(&session)?.is_some_and(|current| {
                    current.phase == 2
                        && current.username == member.username
                        && current.profile == member.profile
                        && current.tools.contains(&tool)
                }))
            };
            if !permitted()? {
                return Ok(None);
            }
            let result = match tool.run(&input) {
                Ok(value) => value,
                Err(_) => json!({"error": "Invalid input, or the input/output limit was reached."}),
            };
            if !permitted()? {
                return Ok(None);
            }
            Ok(Some(result))
        }
        Workspace::Search { query } if member.knowledge => {
            ensure!(
                (1..=512).contains(&query.len()) && !query.chars().any(char::is_control),
                "Invalid search."
            );
            tokio::task::spawn_blocking(move || {
                if !authorize_member(&accounts, &session, &member, false, task_profile.is_some())? {
                    return Ok(None);
                }
                let (_, cfg) = settings_store::snapshot(&path)?;
                if !cfg.profiles.contains_key(&member.profile) {
                    return Ok(None);
                }
                let results =
                    knowledge::search_shared(&path, &member.profile, &query, &member.sources)?;
                if !authorize_member(&accounts, &session, &member, false, task_profile.is_some())? {
                    return Ok(None);
                }
                Ok(Some(json!({"results":results})))
            })
            .await?
        }
        Workspace::Chat {
            prompt,
            conversation,
            include_recent,
        } if member.chat => {
            let prompt = prompt.trim();
            ensure!((1..=4096).contains(&prompt.len()), "Invalid prompt.");
            ensure!(
                !include_recent || conversation.is_some(),
                "Choose a saved conversation."
            );
            let profile_name = member.profile.clone();
            let config_path = path.clone();
            let chat_scope = member.clone();
            let check = Arc::clone(&accounts);
            let lookup_session = session.clone();
            let Some((profile,providers,key,history,conversation))=tokio::task::spawn_blocking(move || -> Result<Option<_>> {
                let history = if let Some(reference) = conversation.as_ref() {
                    let Some(value) = check.store.with_member_chat(&lookup_session,&chat_scope, |installation| {
                        member_history_store(&config_path,&chat_scope,installation).context(reference,include_recent)
                    })? else { return Ok(None); };
                    value
                } else {
                    Vec::new()
                };
                let (_,cfg)=settings_store::snapshot(&config_path)?;
                let saved=cfg.profiles.get(&profile_name).context("Shared profile missing.")?;
                let provider=cfg.providers.get(&saved.provider).context("Provider missing.")?;
                ensure!(!lauren::provider_catalog::block_fallback(provider)
                    && saved.provider!=lauren::config::MINIMAX_PLAN_PROVIDER,
                    "A personal subscription cannot be shared.");
                // No owner's persona, private memory, rules, history, hooks, tools,
                // skills, attachments or fallback credentials cross the group boundary.
                let profile: Profile=serde_json::from_value(json!({
                    "provider":saved.provider,"model":saved.model,"api_key_env":saved.api_key_env,
                    "soul":"Be a helpful workspace assistant. Answer only the current user's message."
                }))?;
                let key=match (cfg.vault_path(&config_path),saved.api_key_env.as_deref()) {
                    (_,None)=>None,
                    (Some(vault_path),Some(reference))=>{
                        let pass=provider_access::passphrase(&config_path)?;
                        Some(Zeroizing::new(Vault::read(&vault_path,pass.as_bytes())?
                            .get(&profile_name,reference).context("Shared model key missing.")?.to_owned()))
                    }
                    (None,Some(reference))=>Some(Zeroizing::new(secret(reference).context("Shared model key missing.")?)),
                };
                Ok(Some((profile,cfg.providers,key,history,conversation)))
            }).await?? else { return Ok(None); };
            ensure!(
                !key.as_ref().is_some_and(|k| k.starts_with("sk-cp-")
                    && providers[&profile.provider]
                        .base_url
                        .starts_with("https://api.minimax.")),
                "A personal subscription cannot be shared."
            );
            if !accounts.store.take_chat_quota(&session, &member)? {
                return Ok(None);
            }
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(25))
                .build()?;
            let reply = ModelTurn {
                interactive_portal: false,
                conversation_session: None,
                client: &client,
                profile_name: &member.profile,
                providers: &providers,
                profile: &profile,
                history: &history,
                prompt,
            }
            .answer_with_credentials(
                || authorize_member(&accounts, &session, &member, true, task_profile.is_some()),
                |_| {
                    key.as_ref()
                        .map(|value| value.to_string())
                        .context("Shared model key missing.")
                },
            )
            .await?;
            if !authorize_member(&accounts, &session, &member, true, task_profile.is_some())? {
                return Ok(None);
            }
            if let Some(reference) = conversation {
                let prompt_owned = prompt.to_owned();
                return tokio::task::spawn_blocking(move || {
                    accounts
                        .store
                        .with_member_chat(&session, &member, |installation| {
                            let stored = member_history_store(&path, &member, installation)
                                .append(&reference, &prompt_owned, &reply)?;
                            Ok(json!({"reply":reply,"conversation":stored}))
                        })
                })
                .await?;
            }
            Ok(Some(json!({"reply":reply})))
        }
        action if member.chat => {
            use member_history::Command;
            let command = match action {
                Workspace::ChatList => Command::List,
                Workspace::ChatCreate { title } => Command::Create { title },
                Workspace::ChatRead { id } => Command::Read { id },
                Workspace::ChatRename {
                    conversation,
                    title,
                } => Command::Rename {
                    reference: conversation,
                    title,
                },
                Workspace::ChatDelete { conversation } => Command::Delete {
                    reference: conversation,
                },
                _ => return Ok(None),
            };
            tokio::task::spawn_blocking(move || {
                accounts
                    .store
                    .with_member_chat(&session, &member, |installation| {
                        let (_, cfg) = settings_store::snapshot(&path)?;
                        ensure!(
                            cfg.profiles.contains_key(&member.profile),
                            "Shared profile missing."
                        );
                        member_history_store(&path, &member, installation).apply(command)
                    })
            })
            .await?
        }
        _ => Ok(None),
    }
}
