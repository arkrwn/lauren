use super::{
    PortalAccounts, Reply, data, error, settings_store,
    workspace_access::Permission,
    workspace_notes::{self, Content, Note, Notes},
};
use anyhow::{Context, Result, ensure};
use hyper::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Pending,
    Running,
    Done,
    NeedsReview,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Task {
    instructions: String,
    phase: Phase,
    output: String,
}

#[derive(Deserialize)]
struct Request {
    name: String,
    #[serde(flatten)]
    operation: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    List,
    Open {
        id: String,
    },
    Create {
        title: String,
        instructions: String,
    },
    Edit {
        id: String,
        revision: u64,
        title: String,
        instructions: String,
    },
    Close {
        id: String,
        revision: u64,
    },
    Delete {
        id: String,
        revision: u64,
    },
    Run {
        id: String,
        revision: u64,
    },
}

fn store(path: &Path, actor: &str, profile: &str) -> Result<Notes> {
    let root = path
        .parent()
        .context("Task workspace unavailable.")?
        .join("private-member-tasks");
    match fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    Notes::open(&root, actor, profile)
}

fn content(title: String, task: &Task) -> Result<Content> {
    ensure!(
        !task.instructions.trim().is_empty() && task.instructions.len() <= 4096,
        "Enter between 1 and 4096 bytes of task instructions."
    );
    Ok(Content {
        title,
        markdown: serde_json::to_string(task)?,
        knowledge_source: None,
        tags: Vec::new(),
        pinned: false,
    })
}

fn task(note: &Note) -> Result<Task> {
    Ok(serde_json::from_str(&note.content.markdown)?)
}

fn render(note: Note) -> Result<Value> {
    let payload = task(&note)?;
    Ok(json!({
        "id":note.id,"title":note.content.title,"revision":note.revision,"task":payload,
    }))
}

fn state(notes: &Notes, op: Operation) -> Result<Reply> {
    let reply = match op {
        Operation::List => json!({"tasks":notes.list(0)?}),
        Operation::Open { id } => {
            let Some(record) = notes.get(&id)? else {
                return Ok(error(StatusCode::NOT_FOUND, "Task not found."));
            };
            render(record)?
        }
        Operation::Create {
            title,
            instructions,
        } => render(notes.create(content(
            title,
            &Task {
                instructions,
                phase: Phase::Pending,
                output: String::new(),
            },
        )?)?)?,
        Operation::Edit {
            id,
            revision,
            title,
            instructions,
        } => {
            let Some(record) = notes.get(&id)? else {
                return Ok(error(StatusCode::NOT_FOUND, "Task not found."));
            };
            if task(&record)?.phase == Phase::Running {
                return Ok(error(
                    StatusCode::CONFLICT,
                    "Close or wait for this run before editing.",
                ));
            }
            render(notes.update(
                &id,
                revision,
                content(
                    title,
                    &Task {
                        instructions,
                        phase: Phase::Pending,
                        output: String::new(),
                    },
                )?,
            )?)?
        }
        Operation::Close { id, revision } => {
            let Some(record) = notes.get(&id)? else {
                return Ok(error(StatusCode::NOT_FOUND, "Task not found."));
            };
            let mut payload = task(&record)?;
            payload.phase = if payload.phase == Phase::Running {
                Phase::NeedsReview
            } else {
                Phase::Done
            };
            render(notes.update(
                &id,
                revision,
                content(record.content.title.clone(), &payload)?,
            )?)?
        }
        Operation::Delete { id, revision } => {
            notes.delete(&id, revision)?;
            json!({"ok":true})
        }
        Operation::Run { .. } => return Ok(error(StatusCode::BAD_REQUEST, "Invalid task action.")),
    };
    Ok(data(StatusCode::OK, reply))
}

fn local_error(result: Result<Option<Reply>>) -> Reply {
    match result {
        Ok(Some(reply)) => reply,
        Ok(None) => error(
            StatusCode::FORBIDDEN,
            "Tasks are not enabled for this account or profile.",
        ),
        Err(err) if err.is::<workspace_notes::Conflict>() => error(
            StatusCode::CONFLICT,
            "Task changed. Reload before continuing.",
        ),
        Err(_) => error(
            StatusCode::BAD_REQUEST,
            "Task action could not be completed.",
        ),
    }
}

pub(super) async fn handle(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Option<Zeroizing<String>>,
    body: Value,
) -> Reply {
    let Some(session) = session else {
        return error(StatusCode::UNAUTHORIZED, "Sign in to Lauren.");
    };
    let Ok(Request { name, operation }) = serde_json::from_value(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid task request.");
    };
    if !lauren::config::profile_name_valid(&name) {
        return error(StatusCode::BAD_REQUEST, "Choose a valid profile.");
    }
    if let Operation::Run { id, revision } = operation {
        return run(accounts, path, session, name, id, revision).await;
    }
    local_error(
        tokio::task::spawn_blocking(move || {
            accounts
                .store
                .with_workspace(&session, &name, Permission::Tasks, false, |actor| {
                    let (_, config) = settings_store::snapshot(&path)?;
                    if !config.profiles.contains_key(&name) {
                        return Ok(error(StatusCode::NOT_FOUND, "Profile not found."));
                    }
                    state(&store(&path, actor, &name)?, operation)
                })
        })
        .await
        .unwrap_or_else(|_| anyhow::bail!("Tasks unavailable.")),
    )
}

async fn run(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Zeroizing<String>,
    name: String,
    id: String,
    revision: u64,
) -> Reply {
    let (start_accounts, start_path, start_session, start_name, start_id) = (
        Arc::clone(&accounts),
        path.clone(),
        session.clone(),
        name.clone(),
        id.clone(),
    );
    let claim = tokio::task::spawn_blocking(move || {
        let member = start_accounts.store.member(&start_session)?;
        if member.is_none_or(|m| {
            m.phase != 2
                || !m.chat
                || m.profile != start_name
                || !m.workspace.contains(&Permission::Tasks)
        }) {
            return Ok(None);
        }
        start_accounts.store.with_workspace(
            &start_session,
            &start_name,
            Permission::Tasks,
            false,
            |actor| {
                let notes = store(&start_path, actor, &start_name)?;
                let record = notes.get(&start_id)?.context("Task not found.")?;
                let mut payload = task(&record)?;
                ensure!(payload.phase == Phase::Pending, "Task must be pending.");
                payload.phase = Phase::Running;
                notes.update(
                    &start_id,
                    revision,
                    content(record.content.title.clone(), &payload)?,
                )
            },
        )
    })
    .await;
    let record = match claim {
        Ok(Ok(Some(record))) => record,
        Ok(Err(err)) if err.is::<workspace_notes::Conflict>() => {
            return error(StatusCode::CONFLICT, "Task changed. Reload before running.");
        }
        _ => return error(StatusCode::FORBIDDEN, "Task unavailable or not pending."),
    };
    let Ok(mut payload) = task(&record) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Task unavailable.");
    };
    let answer = super::team_portal::task_answer(
        Arc::clone(&accounts),
        path.clone(),
        session.clone(),
        &name,
        payload.instructions.clone(),
    )
    .await;
    match answer {
        Ok(Some(reply)) => {
            payload.output = reply.chars().take(2000).collect();
            payload.phase = Phase::Done;
        }
        _ => {
            payload.output.clear();
            payload.phase = Phase::NeedsReview;
        }
    }
    local_error(
        tokio::task::spawn_blocking(move || {
            accounts
                .store
                .with_workspace(&session, &name, Permission::Tasks, false, |actor| {
                    let notes = store(&path, actor, &name)?;
                    let document = content(record.content.title.clone(), &payload)?;
                    Ok(data(
                        StatusCode::OK,
                        render(notes.update(&id, record.revision, document)?)?,
                    ))
                })
        })
        .await
        .unwrap_or_else(|_| anyhow::bail!("Tasks unavailable.")),
    )
}
