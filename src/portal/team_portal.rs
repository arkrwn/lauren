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
    Chat { prompt: String },
    Search { query: String },
}

static MEMBER_IO: Semaphore = Semaphore::const_new(4);

fn authorize_member(
    accounts: &PortalAccounts,
    token: &str,
    original: &MemberAccess,
    chat: bool,
) -> Result<bool> {
    Ok(accounts.store.member(token)?.is_some_and(|m| {
        m.phase == 2
            && m.profile == original.profile
            && m.username == original.username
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
        return match workspace(accounts, path, session, action).await {
            Ok(Some(value)) => data(StatusCode::OK, value),
            Ok(None) => error(StatusCode::FORBIDDEN, "This group cannot use that feature."),
            Err(_) => error(
                StatusCode::SERVICE_UNAVAILABLE,
                "The shared feature is unavailable. Ask the owner to check its configuration.",
            ),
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
            if !accounts.store.authenticate(&session)? || !accounts.store.totp_enabled()? {
                return Ok(error(
                    StatusCode::FORBIDDEN,
                    "Owner MFA and an owner session are required.",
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

async fn workspace(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Zeroizing<String>,
    action: Workspace,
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
    if member.phase != 2 {
        return Ok(None);
    }
    match action {
        Workspace::Search { query } if member.knowledge => {
            ensure!(
                (1..=512).contains(&query.len()) && !query.chars().any(char::is_control),
                "Invalid search."
            );
            tokio::task::spawn_blocking(move || {
                if !authorize_member(&accounts, &session, &member, false)? {
                    return Ok(None);
                }
                let (_, cfg) = settings_store::snapshot(&path)?;
                if !cfg.profiles.contains_key(&member.profile) {
                    return Ok(None);
                }
                Ok(Some(
                    json!({"results":knowledge::search(&path,&member.profile,&query)?}),
                ))
            })
            .await?
        }
        Workspace::Chat { prompt } if member.chat => {
            let prompt = prompt.trim();
            ensure!((1..=4096).contains(&prompt.len()), "Invalid prompt.");
            let profile_name = member.profile.clone();
            let (profile,providers,key)=tokio::task::spawn_blocking(move || -> Result<_> {
                let (_,cfg)=settings_store::snapshot(&path)?;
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
                let key=match (cfg.vault_path(&path),saved.api_key_env.as_deref()) {
                    (_,None)=>None,
                    (Some(vault_path),Some(reference))=>{
                        let pass=provider_access::passphrase(&path)?;
                        Some(Zeroizing::new(Vault::read(&vault_path,pass.as_bytes())?
                            .get(&profile_name,reference).context("Shared model key missing.")?.to_owned()))
                    }
                    (None,Some(reference))=>Some(Zeroizing::new(secret(reference).context("Shared model key missing.")?)),
                };
                Ok((profile,cfg.providers,key))
            }).await??;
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
                history: &Vec::new(),
                prompt,
            }
            .answer_with_credentials(
                || authorize_member(&accounts, &session, &member, true),
                |_| {
                    key.as_ref()
                        .map(|value| value.to_string())
                        .context("Shared model key missing.")
                },
            )
            .await?;
            if !authorize_member(&accounts, &session, &member, true)? {
                return Ok(None);
            }
            Ok(Some(json!({"reply":reply})))
        }
        _ => Ok(None),
    }
}
