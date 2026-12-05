//! Minimal Linux Foundation A2A v1.0 JSON-RPC adapter for one local profile.
use crate::agent_chat::AgentChat;
use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode,
    body::{Body, Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use ring::{
    digest::{self, SHA256},
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    ffi::OsString,
    fs::File,
    io::Read,
    net::Ipv4Addr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{Mutex, Semaphore},
};
use zeroize::Zeroizing;

const RPC: &str = "/a2a/v1";
const CARD: &str = "/.well-known/agent-card.json";
const VERSION: &str = "1.0";
const MAX_FRAME: usize = 32_768;
const MAX_TEXT: usize = 16_384;
const SEEN_MAX: usize = 120;
const SEEN_TTL: Duration = Duration::from_secs(600);
const TOKEN_LABEL: &[u8] = b"lauren-a2a-v1 bearer";
const USAGE: &str = "Usage: lauren a2a PROFILE --token-file PATH [--port PORT] [--config PATH]";

struct State {
    token_tag: hmac::Tag,
    port: u16,
    in_flight: Semaphore,
    seen: Mutex<HashMap<[u8; 32], Instant>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    jsonrpc: String,
    id: Value,
    method: String,
    params: SendParams,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendParams {
    message: TextMessage,
    #[serde(default)]
    configuration: Configuration,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Configuration {
    #[serde(default)]
    accepted_output_modes: Vec<String>,
    #[serde(default)]
    history_length: u32,
    #[serde(default)]
    return_immediately: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TextMessage {
    message_id: String,
    role: String,
    parts: Vec<TextPart>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TextPart {
    text: String,
    media_type: Option<String>,
}

struct Turn {
    id: Value,
    message_id: String,
    text: String,
}

struct RpcFailure {
    id: Value,
    code: i32,
    message: &'static str,
}

fn rpc_id(value: &Value) -> Option<Value> {
    value
        .get("id")
        .filter(|id| {
            id.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128)
                || id.as_i64().is_some()
                || id.as_u64().is_some()
        })
        .cloned()
}

fn parse_turn(body: &[u8]) -> std::result::Result<Turn, RpcFailure> {
    let bad_envelope = |id| RpcFailure {
        id,
        code: -32600,
        message: "Expected a single JSON-RPC 2.0 request with an id.",
    };
    // Inspect generic syntax first to segregate parse errors and unsupported methods.
    // Decode from the original bytes again below: struct decoding rejects duplicates.
    let value: Value = serde_json::from_slice(body).map_err(|_| RpcFailure {
        id: Value::Null,
        code: -32700,
        message: "Invalid JSON.",
    })?;
    let id = rpc_id(&value).ok_or_else(|| bad_envelope(Value::Null))?;
    if value["jsonrpc"] != "2.0" {
        return Err(bad_envelope(id));
    }
    match value["method"].as_str() {
        Some("SendMessage") => {}
        Some(
            "CreateTaskPushNotificationConfig"
            | "GetTaskPushNotificationConfig"
            | "ListTaskPushNotificationConfigs"
            | "DeleteTaskPushNotificationConfig",
        ) => {
            return Err(RpcFailure {
                id,
                code: -32003,
                message: "A2A push notifications are not supported.",
            });
        }
        Some(
            "SendStreamingMessage"
            | "SubscribeToTask"
            | "GetTask"
            | "ListTasks"
            | "CancelTask"
            | "GetExtendedAgentCard",
        ) => {
            return Err(RpcFailure {
                id,
                code: -32004,
                message: "Only a synchronous stateless text message is supported.",
            });
        }
        Some(_) => {
            return Err(RpcFailure {
                id,
                code: -32601,
                message: "Unknown method.",
            });
        }
        None => return Err(bad_envelope(id)),
    }
    if value["params"]["configuration"]
        .get("taskPushNotificationConfig")
        .is_some()
    {
        return Err(RpcFailure {
            id,
            code: -32003,
            message: "A2A push notifications are not supported.",
        });
    }
    let bad_params = || RpcFailure {
        id: id.clone(),
        code: -32602,
        message: "Expected fresh text parts with no context, tasks, metadata, or callbacks.",
    };
    let env: Envelope = serde_json::from_slice(body).map_err(|_| bad_params())?;
    debug_assert!(env.id == id && env.jsonrpc == "2.0" && env.method == "SendMessage");
    let SendParams {
        message,
        configuration,
    } = env.params;
    if configuration.return_immediately || configuration.history_length != 0 {
        return Err(RpcFailure {
            id,
            code: -32004,
            message: "Asynchronous responses and task history are not supported.",
        });
    }
    if !configuration.accepted_output_modes.is_empty()
        && !configuration
            .accepted_output_modes
            .iter()
            .any(|mode| mode == "text/plain")
    {
        return Err(RpcFailure {
            id,
            code: -32005,
            message: "Only text/plain output is supported.",
        });
    }
    if message.role != "ROLE_USER"
        || !(1..=128).contains(&message.message_id.len())
        || !message
            .message_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || !(1..=16).contains(&message.parts.len())
    {
        return Err(bad_params());
    }
    if message.parts.iter().any(|part| {
        part.media_type
            .as_deref()
            .is_some_and(|mode| mode != "text/plain")
    }) {
        return Err(RpcFailure {
            id,
            code: -32005,
            message: "Only text/plain parts are supported.",
        });
    }
    let text = message
        .parts
        .into_iter()
        .map(|part| part.text)
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() || text.len() > MAX_TEXT || text.contains('\0') {
        return Err(bad_params());
    }
    Ok(Turn {
        id,
        text,
        message_id: message.message_id,
    })
}

fn token_shape(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn token_from_file(path: &Path) -> Result<hmac::Tag> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .context("Cannot open the private A2A token file.")?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "A2A token file must be an owner-only regular file."
    );
    let mut text = Zeroizing::new(String::new());
    file.take(68).read_to_string(&mut text)?;
    let token = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    ensure!(
        token_shape(token),
        "Expected a 32-byte random hex A2A token."
    );
    Ok(hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, token.as_bytes()),
        TOKEN_LABEL,
    ))
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn authorized(headers: &HeaderMap, tag: &hmac::Tag) -> bool {
    let Some((scheme, token)) =
        single_header(headers, "authorization").and_then(|v| v.split_once(' '))
    else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer")
        && token_shape(token)
        && hmac::verify(
            &hmac::Key::new(hmac::HMAC_SHA256, token.as_bytes()),
            TOKEN_LABEL,
            tag.as_ref(),
        )
        .is_ok()
}

fn expected_host(headers: &HeaderMap, port: u16) -> bool {
    single_header(headers, "host").is_some_and(|value| {
        value == format!("127.0.0.1:{port}")
            || value.eq_ignore_ascii_case(&format!("localhost:{port}"))
    })
}

fn agent_card(port: u16) -> Value {
    json!({
        "name": "Lauren Local A2A",
        "description": "A stateless text-only Linux Foundation A2A preview.",
        "version": env!("CARGO_PKG_VERSION"),
        "supportedInterfaces": [{
            "url": format!("http://127.0.0.1:{port}{RPC}"),
            "protocolBinding": "JSONRPC",
            "protocolVersion": VERSION
        }],
        "capabilities": {"streaming":false,"pushNotifications":false,"extendedAgentCard":false},
        "securitySchemes": {"bearer":{"httpAuthSecurityScheme":{"scheme":"bearer"}}},
        "securityRequirements": [{"schemes":{"bearer":{}}}],
        "defaultInputModes": ["text/plain"],
        "defaultOutputModes": ["text/plain"],
        "skills": [{
            "id":"isolated-text",
            "name":"Isolated text response",
            "description":"Single-turn text response using the locally selected profile.",
            "tags":["text","stateless"]
        }]
    })
}

fn response(code: StatusCode, value: Value) -> Response<Full<Bytes>> {
    Response::builder()
        .status(code)
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .header("A2A-Version", VERSION)
        .header("X-Content-Type-Options", "nosniff")
        .body(Full::new(Bytes::from(value.to_string())))
        .expect("static response headers")
}

fn reject(code: StatusCode, message: &str) -> Response<Full<Bytes>> {
    response(code, json!({"error":message}))
}

fn rpc_error(id: Value, code: i32, message: &str) -> Response<Full<Bytes>> {
    let mut error = json!({"code":code,"message":message});
    let reason = match code {
        -32003 => Some("PUSH_NOTIFICATION_NOT_SUPPORTED"),
        -32004 => Some("UNSUPPORTED_OPERATION"),
        -32005 => Some("CONTENT_TYPE_NOT_SUPPORTED"),
        -32006 => Some("INVALID_AGENT_RESPONSE"),
        -32008 => Some("EXTENSION_SUPPORT_REQUIRED"),
        -32009 => Some("VERSION_NOT_SUPPORTED"),
        _ => None,
    };
    if let Some(reason) = reason {
        error["data"] = json!([{
            "@type":"type.googleapis.com/google.rpc.ErrorInfo",
            "domain":"a2a-protocol.org",
            "reason":reason
        }]);
    }
    response(
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"error":error}),
    )
}

fn json_media(headers: &HeaderMap) -> bool {
    let Some(value) = single_header(headers, "content-type") else {
        return false;
    };
    let mut fields = value.split(';').map(str::trim);
    if !fields
        .next()
        .is_some_and(|value| value.eq_ignore_ascii_case("application/json"))
    {
        return false;
    }
    match fields.next() {
        None => true,
        Some(field) => {
            fields.next().is_none()
                && field.split_once('=').is_some_and(|(name, value)| {
                    name.trim().eq_ignore_ascii_case("charset")
                        && ["utf-8", "\"utf-8\""]
                            .iter()
                            .any(|accepted| value.trim().eq_ignore_ascii_case(accepted))
                })
        }
    }
}

fn message_reply(id: Value, text: String) -> Result<Response<Full<Bytes>>> {
    let mut random = [0_u8; 32];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| anyhow::anyhow!("Randomness unavailable."))?;
    let hex = |data: &[u8]| {
        data.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let message_id = hex(&random[..16]);
    // The v1 response shape carries a context ID. This is a fresh one-shot label,
    // not an addressable resource: no request may use it to fetch or resume state.
    let context_id = hex(&random[16..]);
    Ok(response(
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"result":{
            "message":{"role":"ROLE_AGENT","messageId":message_id,"contextId":context_id,"parts":[{"text":text}]}
        }}),
    ))
}

enum Claim {
    Accepted,
    Duplicate,
    Full,
}

fn claim(seen: &mut HashMap<[u8; 32], Instant>, id: &str, now: Instant) -> Claim {
    seen.retain(|_, accepted| now.duration_since(*accepted) < SEEN_TTL);
    let fingerprint: [u8; 32] = digest::digest(&SHA256, id.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256 has 32 bytes");
    if seen.contains_key(&fingerprint) {
        return Claim::Duplicate;
    }
    if seen.len() >= SEEN_MAX {
        return Claim::Full;
    }
    seen.insert(fingerprint, now);
    Claim::Accepted
}

async fn handle<B, F, Fut>(req: Request<B>, state: &State, answer: F) -> Response<Full<Bytes>>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<String>>,
{
    use StatusCode as C;
    let headers = req.headers();
    if req.uri().authority().is_some()
        || !expected_host(headers, state.port)
        || headers.contains_key("origin")
    {
        return reject(C::FORBIDDEN, "Expected a native local client.");
    }
    match (req.method(), req.uri().path(), req.uri().query()) {
        (&Method::GET, CARD, None) | (&Method::POST, RPC, None) => {}
        (_, CARD | RPC, None) => return reject(C::METHOD_NOT_ALLOWED, "Unsupported method."),
        _ => return reject(C::NOT_FOUND, "Unknown route."),
    }
    if !authorized(headers, &state.token_tag) {
        let mut reply = reject(C::UNAUTHORIZED, "An A2A bearer token is required.");
        reply.headers_mut().insert(
            "WWW-Authenticate",
            hyper::header::HeaderValue::from_static("Bearer"),
        );
        return reply;
    }
    if req.method() == Method::GET {
        return response(C::OK, agent_card(state.port));
    }
    if !json_media(headers) {
        return reject(C::UNSUPPORTED_MEDIA_TYPE, "Use application/json.");
    }
    let extensions = headers.contains_key("a2a-extensions");
    let valid_version = single_header(headers, "a2a-version") == Some(VERSION);
    let Ok(Ok(body)) = tokio::time::timeout(
        Duration::from_secs(4),
        Limited::new(req.into_body(), MAX_FRAME).collect(),
    )
    .await
    else {
        return reject(C::PAYLOAD_TOO_LARGE, "Request too large or too slow.");
    };
    let body = body.to_bytes();
    if !valid_version || extensions {
        let id = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| rpc_id(&v))
            .unwrap_or(Value::Null);
        return if !valid_version {
            rpc_error(id, -32009, "Send A2A-Version: 1.0.")
        } else {
            rpc_error(id, -32004, "A2A extensions are not supported.")
        };
    }
    let Turn {
        id,
        message_id,
        text,
    } = match parse_turn(&body) {
        Ok(turn) => turn,
        Err(e) => return rpc_error(e.id, e.code, e.message),
    };
    let Ok(_permit) = state.in_flight.try_acquire() else {
        return rpc_error(id, -32000, "Another A2A turn is active.");
    };
    let decision = claim(&mut *state.seen.lock().await, &message_id, Instant::now());
    match decision {
        Claim::Duplicate => return rpc_error(id, -32000, "A2A message id already accepted."),
        Claim::Full => return rpc_error(id, -32000, "A2A request limit reached."),
        Claim::Accepted => {}
    }
    match tokio::time::timeout(Duration::from_secs(60), answer(text)).await {
        Ok(Ok(text)) if !text.trim().is_empty() => message_reply(id.clone(), text)
            .unwrap_or_else(|_| rpc_error(id, -32603, "Cannot construct the agent response.")),
        _ => rpc_error(
            id,
            -32006,
            "The selected profile could not answer this turn.",
        ),
    }
}

pub(crate) async fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let name = args
        .next()
        .and_then(|a| a.into_string().ok())
        .filter(|n| crate::settings_store::name_valid(n))
        .context(USAGE)?;
    let (mut config, mut token, mut port) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--token-file") if token.is_none() => {
                token = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--config") if config.is_none() => {
                config = Some(PathBuf::from(args.next().context(USAGE)?))
            }
            Some("--port") if port.is_none() => {
                port = Some(
                    args.next()
                        .and_then(|a| a.into_string().ok())
                        .context(USAGE)?
                        .parse::<u16>()?,
                )
            }
            _ => bail!(USAGE),
        }
    }
    let token_tag = token_from_file(&token.context(USAGE)?)?;
    let config = config
        .unwrap_or_else(crate::bootstrap::default_settings)
        .canonicalize()?;
    let chat = AgentChat::open(&config, name)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port.unwrap_or(35150))).await?;
    let addr = listener.local_addr()?;
    let state = Arc::new(State {
        token_tag,
        port: addr.port(),
        in_flight: Semaphore::new(1),
        seen: Mutex::new(HashMap::new()),
    });
    let connections = Arc::new(Semaphore::new(24));
    println!("http://{addr}{RPC}");
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(slot) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let state = state.clone();
        let chat = chat.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(move |req: Request<Incoming>| {
                let state = state.clone();
                let chat = chat.clone();
                async move {
                    Ok::<_, Infallible>(
                        handle(req, &state, |text| async move {
                            // External agents never inherit tools, history, memory, or knowledge.
                            chat.answer(&text, &Vec::new()).await
                        })
                        .await,
                    )
                }
            });
            let conn = http1::Builder::new()
                .keep_alive(false)
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(5))
                .max_headers(32)
                .max_buf_size(32_768)
                .serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(Duration::from_secs(70), conn).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, fs, os::unix::fs::PermissionsExt};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const VALID: &str = r#"{"jsonrpc":"2.0","id":"req-1","method":"SendMessage","params":{"message":{"messageId":"message-1","role":"ROLE_USER","parts":[{"text":"first"},{"text":"second"}]}}}"#;

    fn state() -> State {
        State {
            token_tag: hmac::sign(
                &hmac::Key::new(hmac::HMAC_SHA256, TOKEN.as_bytes()),
                TOKEN_LABEL,
            ),
            port: 35150,
            in_flight: Semaphore::new(1),
            seen: Mutex::new(HashMap::new()),
        }
    }

    fn request(
        method: Method,
        path: &str,
        token: Option<&str>,
        body: impl Into<Bytes>,
    ) -> Request<Full<Bytes>> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1:35150")
            .header("a2a-version", VERSION)
            .header("content-type", "application/json");
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        builder.body(Full::new(body.into())).unwrap()
    }

    async fn payload(response: Response<Full<Bytes>>) -> Value {
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
    }

    #[test]
    fn strict_envelope_rejects_context_files_callbacks_and_duplicates() {
        let turn = parse_turn(VALID.as_bytes()).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(turn.text, "first\nsecond");
        for (old, injected) in [
            (
                r#""messageId":"message-1""#,
                r#""messageId":"message-1","contextId":"other-session""#,
            ),
            (
                r#""messageId":"message-1""#,
                r#""messageId":"message-1","taskId":"other-task""#,
            ),
            (
                r#""messageId":"message-1""#,
                r#""messageId":"message-1","messageId":"duplicate""#,
            ),
            (r#""text":"first""#, r#""text":"first","text":"duplicate""#),
            (
                r#""text":"first""#,
                r#""text":"first","url":"https://example.invalid/file""#,
            ),
            (r#""text":"first""#, r#""data":{"shell":"date"}"#),
            (r#""message":{"#, r#""tenant":"other-profile","message":{"#),
            (
                r#""message":{"#,
                r#""configuration":{"taskPushNotificationConfig":{"url":"https://example.invalid/"}},"message":{"#,
            ),
            (r#""ROLE_USER""#, r#""ROLE_AGENT""#),
            (r#""text":"first""#, r#""text":"\u0000""#),
        ] {
            let modified = VALID.replace(old, injected);
            assert!(
                parse_turn(modified.as_bytes())
                    .err()
                    .is_some_and(|failure| failure.code
                        == if injected.contains("taskPushNotificationConfig") {
                            -32003
                        } else {
                            -32602
                        }),
                "must reject boundary field {injected}"
            );
        }
        let async_request = VALID.replace(
            r#""message":{"#,
            r#""configuration":{"returnImmediately":true},"message":{"#,
        );
        assert_eq!(
            parse_turn(async_request.as_bytes()).err().unwrap().code,
            -32004
        );
    }

    #[tokio::test]
    async fn authenticates_before_invoking_a_turn_and_rejects_wrong_host_and_origin() {
        let state = state();
        let missing = request(Method::POST, RPC, None, VALID);
        let wrong = request(Method::POST, RPC, Some(&"f".repeat(64)), VALID);
        let mut twice = request(Method::POST, RPC, Some(TOKEN), VALID);
        twice.headers_mut().append(
            "authorization",
            hyper::header::HeaderValue::from_static("Bearer bogus"),
        );
        for req in [missing, wrong, twice] {
            let reply = handle(req, &state, |_| async { panic!("unauthorized model call") }).await;
            assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(reply.headers()["www-authenticate"], "Bearer");
        }
        for (header, value) in [
            ("host", "lookalike.invalid:35150"),
            ("origin", "http://127.0.0.1:35150"),
        ] {
            let mut req = request(Method::POST, RPC, Some(TOKEN), VALID);
            req.headers_mut().insert(header, value.parse().unwrap());
            let reply = handle(req, &state, |_| async { panic!("unexpected model call") }).await;
            assert_eq!(reply.status(), StatusCode::FORBIDDEN);
        }
        assert!(state.seen.lock().await.is_empty());
    }

    #[tokio::test]
    async fn returns_v1_message_without_retained_context_and_rejects_replays() {
        let state = state();
        let count = &Cell::new(0);
        let reply = handle(
            request(Method::POST, RPC, Some(TOKEN), VALID),
            &state,
            |text| async move {
                count.set(count.get() + 1);
                assert_eq!(text, "first\nsecond");
                Ok("fixture reply".into())
            },
        )
        .await;
        assert_eq!(reply.status(), StatusCode::OK);
        let reply = payload(reply).await;
        assert_eq!(reply["id"], "req-1");
        assert_eq!(reply["result"]["message"]["role"], "ROLE_AGENT");
        assert_eq!(
            reply["result"]["message"]["parts"],
            json!([{"text":"fixture reply"}])
        );
        let message = &reply["result"]["message"];
        assert_eq!(message["contextId"].as_str().unwrap().len(), 32);
        assert_ne!(message["contextId"], message["messageId"]);
        assert!(reply["result"].get("task").is_none());

        let retry = VALID.replace("req-1", "req-2");
        let reply = handle(
            request(Method::POST, RPC, Some(TOKEN), retry),
            &state,
            |_| async { panic!("duplicate model call") },
        )
        .await;
        assert_eq!(payload(reply).await["error"]["code"], -32000);
        assert_eq!(count.get(), 1);
    }

    #[tokio::test]
    async fn card_is_private_and_does_not_advertise_unavailable_capabilities() {
        let state = state();
        let forbidden = handle(request(Method::GET, CARD, None, ""), &state, |_| async {
            panic!("card invoked model")
        })
        .await;
        assert_eq!(forbidden.status(), StatusCode::UNAUTHORIZED);
        let card = payload(
            handle(
                request(Method::GET, CARD, Some(TOKEN), ""),
                &state,
                |_| async { panic!("card invoked model") },
            )
            .await,
        )
        .await;
        assert_eq!(
            card["supportedInterfaces"][0]["url"],
            format!("http://127.0.0.1:35150{RPC}")
        );
        assert_eq!(card["supportedInterfaces"][0]["protocolVersion"], "1.0");
        assert_eq!(
            card["securityRequirements"][0]["schemes"]["bearer"],
            json!({})
        );
        assert_eq!(card["capabilities"]["streaming"], false);
        assert_eq!(card["capabilities"]["pushNotifications"], false);
        assert!(!card.to_string().contains(TOKEN));
    }

    #[tokio::test]
    async fn request_bounds_and_version_errors_do_not_call_provider() {
        let state = state();
        let oversize = request(Method::POST, RPC, Some(TOKEN), vec![b'x'; MAX_FRAME + 1]);
        let reply = handle(oversize, &state, |_| async { panic!("oversized call") }).await;
        assert_eq!(reply.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let mut incompatible = request(Method::POST, RPC, Some(TOKEN), VALID);
        incompatible
            .headers_mut()
            .insert("a2a-version", "0.3".parse().unwrap());
        let reply = handle(incompatible, &state, |_| async {
            panic!("incompatible call")
        })
        .await;
        assert_eq!(payload(reply).await["error"]["code"], -32009);
        let streaming = VALID.replace("SendMessage", "SendStreamingMessage");
        let reply = handle(
            request(Method::POST, RPC, Some(TOKEN), streaming),
            &state,
            |_| async { panic!("streaming call") },
        )
        .await;
        assert_eq!(payload(reply).await["error"]["code"], -32004);
    }

    #[test]
    fn token_source_is_owner_only_and_refuses_symlinks_and_hard_links() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("token");
        let link = dir.path().join("link");
        fs::write(&source, format!("{TOKEN}\n")).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(token_from_file(&source).is_err());
        fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
        let tag = token_from_file(&source).unwrap();
        let request = request(Method::POST, RPC, Some(TOKEN), VALID);
        assert!(authorized(request.headers(), &tag));
        std::os::unix::fs::symlink(&source, &link).unwrap();
        assert!(token_from_file(&link).is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&source, &link).unwrap();
        assert!(token_from_file(&source).is_err());
    }

    #[test]
    fn replay_window_is_bounded_and_expires() {
        let mut seen = HashMap::new();
        let now = Instant::now();
        for n in 0..SEEN_MAX {
            assert!(matches!(
                claim(&mut seen, &n.to_string(), now),
                Claim::Accepted
            ));
        }
        assert!(matches!(claim(&mut seen, "0", now), Claim::Duplicate));
        assert!(matches!(claim(&mut seen, "new", now), Claim::Full));
        assert!(matches!(
            claim(&mut seen, "0", now + SEEN_TTL),
            Claim::Accepted
        ));
        assert_eq!(seen.len(), 1);
    }
}
