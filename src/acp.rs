//! ACP v1 stdio endpoint for a single explicitly selected profile.
use crate::agent_chat::AgentChat;
use anyhow::{Context, Result, bail, ensure};
use lauren::provider::History;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
};
use tokio::{sync::mpsc, task::JoinHandle};

const FRAME: usize = 131_072;
const PROMPT: usize = 16_384;
const SESSIONS: usize = 16;
const HISTORY: usize = 4;
const HISTORY_BYTES: usize = 2048;

type Job = JoinHandle<Result<String>>;
struct Flight {
    id: Value,
    session: String,
    prompt: String,
    job: Job,
}
enum Event {
    Input(Option<io::Result<Vec<u8>>>),
    Reply(Result<Result<String>, tokio::task::JoinError>),
}
fn emit(out: &mut impl Write, message: Value) -> Result<()> {
    serde_json::to_writer(&mut *out, &message)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}
fn rpc_result(out: &mut impl Write, id: Value, result: Value) -> Result<()> {
    emit(out, json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn rpc_error(out: &mut impl Write, id: Value, code: i32, message: &str) -> Result<()> {
    emit(
        out,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}
fn done(out: &mut impl Write, id: Value, reason: &str) -> Result<()> {
    rpc_result(out, id, json!({"stopReason":reason}))
}
fn input() -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::channel(4);
    // A dedicated, detached reader lets the server stop without waiting for an
    // outstanding OS read when the client disconnects or stdout is broken.
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        loop {
            let mut line = Vec::new();
            let read = (&mut stdin)
                .take((FRAME + 1) as u64)
                .read_until(b'\n', &mut line);
            match read {
                Ok(0) => return,
                Ok(n) if n <= FRAME => {
                    if tx.blocking_send(Ok(line)).is_err() {
                        return;
                    }
                }
                Ok(_) => {
                    let _ = tx.blocking_send(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ACP frame too large",
                    )));
                    return;
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    return;
                }
            }
        }
    });
    rx
}
fn session_id() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot allocate ACP session."))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn session_params(params: &Value) -> bool {
    params["cwd"]
        .as_str()
        .is_some_and(|s| s.len() <= 4096 && !s.contains('\0') && Path::new(s).is_absolute())
        && params
            .get("mcpServers")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
}
fn text_prompt(params: &Value) -> Option<String> {
    let blocks = params["prompt"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 32)?;
    let mut result = String::new();
    for block in blocks {
        if block["type"] != "text" {
            return None;
        }
        let text = block["text"].as_str()?;
        if text.contains('\0') || result.len() + text.len() + 1 > PROMPT {
            return None;
        }
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(text);
    }
    if result.trim().is_empty() {
        None
    } else {
        Some(result)
    }
}
fn remember(history: &mut History, prompt: &str, reply: &str) {
    history.push((
        prompt[..prompt.floor_char_boundary(HISTORY_BYTES)].into(),
        reply[..reply.floor_char_boundary(HISTORY_BYTES)].into(),
    ));
    if history.len() > HISTORY {
        history.remove(0);
    }
}
pub(crate) async fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let usage = "Usage: lauren acp PROFILE [--config PATH]";
    let profile = args
        .next()
        .and_then(|s| s.into_string().ok())
        .filter(|n| crate::settings_store::name_valid(n))
        .context(usage)?;
    let path = match args.next() {
        None => crate::bootstrap::default_settings(),
        Some(arg) if arg == "--config" => PathBuf::from(args.next().context(usage)?),
        _ => bail!(usage),
    };
    ensure!(args.next().is_none(), usage);
    // The launcher selects the only profile; client input cannot select tools or paths.
    let agent = AgentChat::open(&path, profile)?;
    let mut inbox = input();
    let mut stdout = io::stdout().lock();
    let mut initialized = false;
    let mut sessions: HashMap<String, History> = HashMap::new();
    let mut pending: Option<Flight> = None;
    loop {
        let event = if let Some(f) = pending.as_mut() {
            tokio::select! {
                value=inbox.recv()=>Event::Input(value),
                result=&mut f.job=>Event::Reply(result)
            }
        } else {
            Event::Input(inbox.recv().await)
        };
        let frame = match event {
            Event::Reply(result) => {
                let f = pending.take().context("No ACP turn pending.")?;
                match result {
                    Ok(Ok(reply)) => {
                        if !reply.is_empty() {
                            emit(
                                &mut stdout,
                                json!({"jsonrpc":"2.0","method":"session/update","params":{
                                    "sessionId":f.session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":reply}}
                                }}),
                            )?;
                            if let Some(history) = sessions.get_mut(&f.session) {
                                remember(history, &f.prompt, &reply);
                            }
                        }
                        done(&mut stdout, f.id, "end_turn")?;
                    }
                    _ => rpc_error(
                        &mut stdout,
                        f.id,
                        -32603,
                        "The selected profile could not answer this turn.",
                    )?,
                }
                continue;
            }
            Event::Input(Some(Ok(frame))) => frame,
            Event::Input(Some(Err(_))) => {
                if let Some(f) = pending.take() {
                    f.job.abort();
                }
                rpc_error(&mut stdout, Value::Null, -32700, "Invalid ACP input frame.")?;
                return Ok(());
            }
            Event::Input(None) => {
                if let Some(f) = pending.take() {
                    f.job.abort();
                }
                return Ok(());
            }
        };
        let message: Value = match serde_json::from_slice(&frame) {
            Ok(v) => v,
            Err(_) => {
                rpc_error(&mut stdout, Value::Null, -32700, "Invalid JSON.")?;
                continue;
            }
        };
        let id = message.get("id").cloned();
        let rpc_id = id.clone().unwrap_or(Value::Null);
        let Some(method) = message["method"].as_str().filter(|_| {
            message.is_object()
                && message["jsonrpc"] == "2.0"
                && id
                    .as_ref()
                    .is_none_or(|v| v.is_string() || v.as_i64().is_some() || v.as_u64().is_some())
        }) else {
            rpc_error(&mut stdout, Value::Null, -32600, "Invalid ACP request.")?;
            continue;
        };
        let params = &message["params"];
        if method == "session/cancel" && id.is_none() {
            if let Some(f) =
                pending.take_if(|f| params["sessionId"].as_str() == Some(f.session.as_str()))
            {
                f.job.abort();
                done(&mut stdout, f.id, "cancelled")?;
            }
            continue;
        }
        if id.is_none() {
            continue;
        }
        if pending.as_ref().is_some_and(|f| f.id == rpc_id) {
            // Do not emit a second, ambiguous response against the active id.
            continue;
        }
        if method == "initialize" {
            if initialized
                || params["protocolVersion"]
                    .as_u64()
                    .filter(|v| *v > 0)
                    .is_none()
            {
                rpc_error(&mut stdout, rpc_id, -32602, "Invalid ACP initialization.")?;
            } else {
                initialized = true;
                rpc_result(
                    &mut stdout,
                    rpc_id,
                    json!({
                        "protocolVersion":1,
                        "agentInfo":{"name":"lauren","version":env!("CARGO_PKG_VERSION")},
                        "agentCapabilities":{"loadSession":false,"promptCapabilities":{"image":false,"audio":false,"embeddedContext":false},"mcpCapabilities":{"http":false,"sse":false}},
                        "authMethods":[]
                    }),
                )?;
            }
            continue;
        }
        if !initialized {
            rpc_error(
                &mut stdout,
                rpc_id,
                -32600,
                "Initialize the ACP connection first.",
            )?;
            continue;
        }
        match method {
            "session/new" if session_params(params) && sessions.len() < SESSIONS => {
                let name = session_id()?;
                sessions.insert(name.clone(), Vec::new());
                rpc_result(&mut stdout, rpc_id, json!({"sessionId":name}))?;
            }
            "session/new" => rpc_error(
                &mut stdout,
                rpc_id,
                -32602,
                "An absolute cwd and no MCP servers are required; a connection supports up to 16 sessions.",
            )?,
            "session/prompt" => {
                let Some((sid, history)) = params["sessionId"]
                    .as_str()
                    .and_then(|s| sessions.get(s).map(|h| (s, h.clone())))
                else {
                    rpc_error(&mut stdout, rpc_id, -32602, "Unknown ACP session.")?;
                    continue;
                };
                let Some(prompt) = text_prompt(params) else {
                    rpc_error(
                        &mut stdout,
                        rpc_id,
                        -32602,
                        "Expected a bounded prompt containing only text.",
                    )?;
                    continue;
                };
                if pending.is_some() {
                    rpc_error(
                        &mut stdout,
                        rpc_id,
                        -32603,
                        "This connection already has an active turn.",
                    )?;
                    continue;
                }
                let model_prompt = prompt.clone();
                let agent = agent.clone();
                let job = tokio::spawn(async move { agent.answer(&model_prompt, &history).await });
                pending = Some(Flight {
                    id: rpc_id,
                    session: sid.to_owned(),
                    prompt,
                    job,
                });
            }
            _ => rpc_error(&mut stdout, rpc_id, -32601, "ACP method is not supported.")?,
        }
    }
}
