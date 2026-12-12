use super::{
    PortalAccounts, Reply, data, error, settings_store, workspace_access::Permission,
    workspace_notes,
};
use anyhow::{Context, Result};
use hyper::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Request {
    name: String,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Action {
    List {
        #[serde(default)]
        offset: u32,
    },
    Get {
        id: String,
    },
    Search {
        #[serde(default)]
        query: String,
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        pinned: bool,
    },
    Export {
        #[serde(default)]
        offset: u32,
    },
    Create {
        title: String,
        markdown: String,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        pinned: bool,
    },
    CopyKnowledge {
        title: String,
        revision: String,
    },
    Update {
        id: String,
        revision: u64,
        title: String,
        markdown: String,
        /// Left out, the note keeps its current tags.
        #[serde(default)]
        tags: Option<Vec<String>>,
        /// Left out, the note keeps its pin.
        #[serde(default)]
        pinned: Option<bool>,
    },
    Delete {
        id: String,
        revision: u64,
    },
}

fn directory(path: &Path) -> Result<PathBuf> {
    let path = path
        .parent()
        .context("Notes directory unavailable.")?
        .join("private-notes");
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    Ok(path)
}

/// Opens a profile workspace for reading, with the key for its Private notes
/// when one exists. It never makes a key.
pub(super) fn reader(
    path: &Path,
    root: &Path,
    protected: &[&Path],
    name: &str,
) -> Result<super::workspace_files::WorkspaceFiles> {
    let files = super::workspace_files::WorkspaceFiles::open(root, protected)?;
    let seal = super::workspace_seal::Seal::load(&directory(path)?, name, false)?;
    Ok(files.with_seal(seal))
}

fn run(path: &Path, scope: &str, name: &str, action: Action) -> Result<Reply> {
    // Source provenance cannot be asserted by a browser. A later Knowledge
    // import will call the existing permission-checked Knowledge reader.
    let store = workspace_notes::Notes::open(&directory(path)?, scope, name)?;
    let reply = match action {
        Action::List { offset } => data(StatusCode::OK, json!({"notes":store.list(offset)?})),
        Action::Get { id } => match store.get(&id)? {
            Some(note) => {
                let backlinks = store.backlinks(&note)?;
                data(
                    StatusCode::OK,
                    json!({
                        "id": note.id,
                        "revision": note.revision,
                        "content": note.content,
                        "backlinks": backlinks,
                    }),
                )
            }
            None => error(StatusCode::NOT_FOUND, "Note not found."),
        },
        Action::Search { query, tag, pinned } => {
            let query = Zeroizing::new(query);
            let filter = workspace_notes::Search {
                query: &query,
                tag: tag.as_deref(),
                pinned_only: pinned,
            };
            if let Err(e) = filter.parse() {
                return Ok(error(StatusCode::BAD_REQUEST, &e.to_string()));
            }
            data(StatusCode::OK, json!(store.search(&filter)?))
        }
        Action::Export { offset } => data(StatusCode::OK, json!(store.export(offset)?)),
        Action::Create {
            title,
            markdown,
            tags,
            pinned,
        } => {
            let tags = match workspace_notes::normalize_tags(tags) {
                Ok(tags) => tags,
                Err(e) => return Ok(error(StatusCode::BAD_REQUEST, &e.to_string())),
            };
            data(
                StatusCode::OK,
                json!(store.create(workspace_notes::Content {
                    title,
                    markdown,
                    knowledge_source: None,
                    tags,
                    pinned,
                })?),
            )
        }
        Action::CopyKnowledge { title, revision } => {
            let request = serde_json::from_value(
                json!({"name":name,"document":{"action":"read","title":title}}),
            )?;
            let mut source = super::knowledge::dispatch(path, request)?;
            if source["revision"].as_str() != Some(revision.as_str()) {
                return Ok(error(
                    StatusCode::CONFLICT,
                    "Knowledge document changed. Reopen it before copying.",
                ));
            }
            let Some(markdown) = source["text"].take().as_str().map(str::to_owned) else {
                return Ok(error(
                    StatusCode::NOT_FOUND,
                    "Knowledge document not found.",
                ));
            };
            if markdown.len() > 65_536 {
                return Ok(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "The source exceeds the Notes size limit.",
                ));
            }
            let origin = format!("/portal/{title}");
            data(
                StatusCode::OK,
                json!(store.create(workspace_notes::Content {
                    title,
                    markdown,
                    knowledge_source: Some(origin),
                    tags: Vec::new(),
                    pinned: false,
                })?),
            )
        }
        Action::Update {
            id,
            revision,
            title,
            markdown,
            tags,
            pinned,
        } => {
            let tags = match tags.map(workspace_notes::normalize_tags).transpose() {
                Ok(tags) => tags,
                Err(e) => return Ok(error(StatusCode::BAD_REQUEST, &e.to_string())),
            };
            let Some(mut original) = store.get(&id)? else {
                return Err(workspace_notes::Conflict.into());
            };
            data(
                StatusCode::OK,
                json!(store.update(
                    &id,
                    revision,
                    workspace_notes::Content {
                        title,
                        markdown,
                        knowledge_source: original.content.knowledge_source.take(),
                        tags: tags.unwrap_or_else(|| std::mem::take(&mut original.content.tags)),
                        pinned: pinned.unwrap_or(original.content.pinned),
                    }
                )?),
            )
        }
        Action::Delete { id, revision } => {
            store.delete(&id, revision)?;
            data(StatusCode::OK, json!({"ok":true}))
        }
    };
    Ok(reply)
}

pub(super) async fn notes(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Option<Zeroizing<String>>,
    body: Value,
) -> Reply {
    let Some(session) = session else {
        return error(StatusCode::UNAUTHORIZED, "Sign in to Lauren.");
    };
    let Ok(Request { name, action }) = serde_json::from_value(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid Notes request.");
    };
    if !lauren::config::profile_name_valid(&name) {
        return error(StatusCode::BAD_REQUEST, "Choose a valid profile.");
    }
    match tokio::task::spawn_blocking(move || {
        accounts.store.with_workspace(
            &session,
            &name,
            Permission::Notes,
            matches!(&action, Action::CopyKnowledge { .. }),
            |scope| {
                let (_, cfg) = settings_store::snapshot(&path)?;
                if !cfg.profiles.contains_key(&name) {
                    return Ok(error(StatusCode::NOT_FOUND, "Profile not found."));
                }
                run(&path, scope, &name, action)
            },
        )
    })
    .await
    {
        Ok(Ok(Some(reply))) => reply,
        Ok(Ok(None)) => error(
            StatusCode::FORBIDDEN,
            "Notes are not allowed for this account or profile.",
        ),
        Ok(Err(e)) if e.is::<workspace_notes::Conflict>() => {
            error(StatusCode::CONFLICT, "Note changed. Reload before saving.")
        }
        _ => error(StatusCode::SERVICE_UNAVAILABLE, "Notes unavailable."),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilesRequest {
    name: String,
    op: FilesAction,
    #[serde(default)]
    path: String,
    text: Option<String>,
    revision: Option<String>,
    to: Option<String>,
    id: Option<String>,
    query: Option<String>,
    tag: Option<String>,
    #[serde(default)]
    pinned: bool,
    /// Base64 file contents for an upload.
    data: Option<String>,
    /// Keep the text a write replaces as a saved version, even right after
    /// another one, as restoring a version does.
    #[serde(default)]
    keep: bool,
}

/// Largest Files request body: a [`MAX_FILE`] upload in base64 with room for
/// the JSON around it, or a [`MAX_TEXT`] edit with escaped characters.
///
/// [`MAX_FILE`]: super::workspace_files::MAX_FILE
/// [`MAX_TEXT`]: super::workspace_files::MAX_TEXT
pub(super) const FILES_REQUEST_LIMIT: usize =
    super::workspace_files::MAX_FILE.div_ceil(3) * 4 + 64 * 1024;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum FilesAction {
    List,
    Preview,
    Vault,
    Search,
    TrashList,
    Download,
    History,
    Version,
    Zip,
    Find,
    Write,
    Upload,
    Mkdir,
    Rename,
    Trash,
    Restore,
}

impl FilesAction {
    fn writes(self) -> bool {
        matches!(
            self,
            Self::Write | Self::Upload | Self::Mkdir | Self::Rename | Self::Trash | Self::Restore
        )
    }
}

type Roots = std::result::Result<(PathBuf, Vec<PathBuf>), Reply>;

pub(super) fn files_root(accounts: &PortalAccounts, path: &Path, name: &str) -> Result<Roots> {
    let Some(root) = std::env::var_os("LAUREN_FILES_ROOT").map(PathBuf::from) else {
        return Ok(Err(error(
            StatusCode::NOT_FOUND,
            "File Explorer is not enabled by the server operator.",
        )));
    };
    let (_, cfg) = settings_store::snapshot(path)?;
    if !cfg.profiles.contains_key(name) {
        return Ok(Err(error(StatusCode::NOT_FOUND, "Profile not found.")));
    }
    let config = path.parent().context("Workspace unavailable.")?;
    let vault = cfg.vault_path(path);
    let exe = std::env::current_exe()?;
    let mut protected = vec![
        config.to_path_buf(),
        accounts.store.workspace_protected_directory().to_path_buf(),
    ];
    if let Some(dir) = vault.as_deref().and_then(Path::parent) {
        protected.push(dir.to_path_buf());
    }
    if let Some(dir) = exe.parent() {
        protected.push(dir.to_path_buf());
    }
    // Do not add HOME as a path supplied by the browser. It is only an extra
    // exclusion around the process's private host data.
    if let Some(dir) = std::env::var_os("HOME").filter(|x| !x.is_empty()) {
        protected.push(PathBuf::from(dir));
    }
    Ok(Ok((root.join(name), protected)))
}

pub(super) async fn files(
    accounts: Arc<PortalAccounts>,
    path: PathBuf,
    session: Option<Zeroizing<String>>,
    body: Value,
) -> Reply {
    let Some(session) = session else {
        return error(StatusCode::UNAUTHORIZED, "Sign in to Lauren.");
    };
    let Ok(request) = serde_json::from_value::<FilesRequest>(body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid Files request.");
    };
    if !lauren::config::profile_name_valid(&request.name) {
        return error(StatusCode::BAD_REQUEST, "Choose a valid profile.");
    }
    match tokio::task::spawn_blocking(move || -> Result<Option<Reply>> {
        let name = request.name.clone();
        let probe = |permission| {
            accounts
                .store
                .with_workspace(&session, &name, permission, false, |_| Ok(()))
                .map(|granted| granted.is_some())
        };
        let writable = request.op.writes() || request.op == FilesAction::List;
        let writable = writable && probe(Permission::FilesWrite)?;
        if request.op.writes() && !writable {
            return Ok(None);
        }
        accounts
            .store
            .with_workspace(&session, &name, Permission::Files, false, |_| {
                let (root, protected) = match files_root(&accounts, &path, &name)? {
                    Ok(found) => found,
                    Err(reply) => return Ok(reply),
                };
                let protected = protected.iter().map(PathBuf::as_path).collect::<Vec<_>>();
                let keys = directory(&path)?;
                file_reply(&root, &protected, &keys, request, writable)
            })
    })
    .await
    {
        Ok(Ok(Some(reply))) => reply,
        Ok(Ok(None)) => error(
            StatusCode::FORBIDDEN,
            "Files are not allowed for this account or profile.",
        ),
        _ => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Workspace files unavailable.",
        ),
    }
}

fn file_reply(
    root: &Path,
    protected: &[&Path],
    keys: &Path,
    request: FilesRequest,
    writable: bool,
) -> Result<Reply> {
    use super::{
        workspace_files::Conflict,
        workspace_seal::{Locked, Seal},
        workspace_vault,
    };
    let explorer = super::workspace_files::WorkspaceFiles::open(root, protected)?;
    // The key is made on the first change that may encrypt a note. It is never
    // replaced while encrypted notes exist: a new key could not open them.
    let mut seal = Seal::load(keys, &request.name, false)?;
    if seal.is_none()
        && matches!(
            request.op,
            FilesAction::Write | FilesAction::Upload | FilesAction::Rename
        )
        && !explorer.has_sealed()?
    {
        seal = Seal::load(keys, &request.name, true)?;
    }
    let explorer = explorer.with_seal(seal);
    let path = request.path.as_str();
    let outcome = match request.op {
        FilesAction::List => explorer.list(path).map(|listing| {
            let mut value = json!(listing);
            value["writable"] = json!(writable);
            value
        }),
        FilesAction::Preview => explorer.preview(path).map(|doc| json!(doc)),
        FilesAction::Vault => workspace_vault::index(&explorer).map(|vault| json!(vault)),
        FilesAction::Search => workspace_vault::search(
            &explorer,
            request.query.as_deref().unwrap_or_default(),
            request.tag.as_deref(),
            request.pinned,
        )
        .map(|found| json!(found)),
        FilesAction::TrashList => explorer
            .trash_list()
            .map(|entries| json!({"entries":entries})),
        FilesAction::Write => match request.text.as_deref() {
            Some(text) => explorer
                .save(path, text, request.revision.as_deref(), request.keep)
                .map(|doc| json!({"path":doc.path,"revision":doc.revision,"sealed":doc.sealed})),
            None => return Ok(error(StatusCode::BAD_REQUEST, "Invalid Files request.")),
        },
        FilesAction::Download => explorer.download(path).map(|file| {
            use base64::{Engine, engine::general_purpose::STANDARD};
            json!({
                "path": file.path,
                "mime": file.mime,
                "image": file.image,
                "revision": file.revision,
                "size": file.bytes.len(),
                "data": STANDARD.encode(&file.bytes),
            })
        }),
        FilesAction::Upload => {
            use base64::{Engine, engine::general_purpose::STANDARD};
            let Some(bytes) = request
                .data
                .as_deref()
                .and_then(|data| STANDARD.decode(data).ok())
            else {
                return Ok(error(StatusCode::BAD_REQUEST, "Invalid Files request."));
            };
            explorer
                .upload(path, &bytes)
                .map(|written| json!({"path":written,"sealed":super::workspace_seal::is_sealed(&written)}))
        }
        FilesAction::History => explorer
            .history(path)
            .map(|versions| json!({"path":path,"versions":versions})),
        FilesAction::Version => match request.id.as_deref() {
            Some(id) => explorer.version(path, id).map(|old| json!(old)),
            None => return Ok(error(StatusCode::BAD_REQUEST, "Invalid Files request.")),
        },
        FilesAction::Zip => explorer.zip_folder(path).map(|archive| {
            use base64::{Engine, engine::general_purpose::STANDARD};
            let mut value = json!(archive);
            value["size"] = json!(archive.bytes.len());
            value["data"] = json!(STANDARD.encode(&archive.bytes));
            value
        }),
        FilesAction::Find => explorer
            .find_text(path, request.query.as_deref().unwrap_or_default())
            .map(|found| json!(found)),
        FilesAction::Mkdir => explorer.mkdir(path).map(|()| json!({"path":path})),
        FilesAction::Rename => match request.to.as_deref() {
            Some(to) => explorer.rename(path, to).map(|moved| json!({"path":moved})),
            None => return Ok(error(StatusCode::BAD_REQUEST, "Invalid Files request.")),
        },
        FilesAction::Trash => explorer.trash(path).map(|id| json!({"id":id})),
        FilesAction::Restore => match request.id.as_deref() {
            Some(id) => explorer
                .restore(id)
                .map(|restored| json!({"path":restored})),
            None => return Ok(error(StatusCode::BAD_REQUEST, "Invalid Files request.")),
        },
    };
    Ok(match outcome {
        Ok(value) => data(StatusCode::OK, value),
        Err(e) if e.is::<Locked>() => error(StatusCode::LOCKED, &e.to_string()),
        Err(e) if e.is::<Conflict>() => error(
            StatusCode::CONFLICT,
            "That entry changed or already exists. Reload and try again.",
        ),
        Err(e)
            if (request.op.writes()
                || matches!(
                    request.op,
                    FilesAction::Search
                        | FilesAction::Download
                        | FilesAction::Version
                        | FilesAction::Zip
                        | FilesAction::Find
                ))
                && e.downcast_ref::<rustix::io::Errno>().is_none()
                && e.downcast_ref::<std::io::Error>().is_none() =>
        {
            error(StatusCode::BAD_REQUEST, &e.to_string())
        }
        Err(_) => error(
            StatusCode::NOT_FOUND,
            match request.op {
                FilesAction::List => "Directory unavailable.",
                FilesAction::Preview => "File is unavailable or cannot be previewed.",
                FilesAction::Download => "File is unavailable or too large to download.",
                FilesAction::Zip => "Folder is unavailable.",
                FilesAction::History | FilesAction::Version => "Version history unavailable.",
                FilesAction::Find => "Folder is unavailable.",
                FilesAction::Vault | FilesAction::Search => "Notes vault unavailable.",
                FilesAction::TrashList | FilesAction::Restore => "Trash unavailable.",
                _ => "That change could not be made.",
            },
        ),
    })
}
