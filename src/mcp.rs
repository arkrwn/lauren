use anyhow::{Context, Result, bail, ensure};
use lauren::config::{McpServer, credential, endpoint};
use reqwest::{Client, Response, header};
use serde_json::{Value, json};

const VERSION: &str = "2025-06-18";
const MAX_RESPONSE: usize = 64 * 1024;

pub(crate) async fn call(
    client: &Client,
    profile: &str,
    server: &McpServer,
    tool: &str,
    arguments: Value,
) -> Result<String> {
    ensure!(
        server.tools.iter().any(|allowed| allowed == tool),
        "MCP tool is disabled"
    );
    let url = endpoint(&server.endpoint)?;
    let token = server
        .token_env
        .as_deref()
        .map(|key| credential(profile, key))
        .transpose()?;
    let post = |message: Value, session: Option<&header::HeaderValue>, version: &str| {
        let mut request = client
            .post(url.clone())
            .timeout(std::time::Duration::from_secs(15))
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", version)
            .json(&message);
        if let Some(token) = &token {
            request = request.bearer_auth(token);
        }
        if let Some(session) = session {
            request = request.header("MCP-Session-Id", session);
        }
        async move {
            let response = request
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("MCP request failed"))?;
            ensure!(
                response.status().is_success(),
                "MCP server rejected request"
            );
            Ok(response)
        }
    };
    let initialized = post(
        json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{"protocolVersion":VERSION,"capabilities":{},
                "clientInfo":{"name":"lauren","version":env!("CARGO_PKG_VERSION")}}
        }),
        None,
        VERSION,
    )
    .await?;
    let session = initialized.headers().get("MCP-Session-Id").cloned();
    let init = receive(initialized, 1).await?;
    let version = init["protocolVersion"]
        .as_str()
        .context("MCP server omitted its protocol version")?;
    ensure!(
        matches!(version, "2025-03-26" | "2025-06-18" | "2025-11-25"),
        "unsupported MCP protocol version"
    );
    post(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        session.as_ref(),
        version,
    )
    .await?;
    let response = post(
        json!({
            "jsonrpc":"2.0", "id":2, "method":"tools/call",
            "params":{"name":tool,"arguments":arguments}
        }),
        session.as_ref(),
        version,
    )
    .await?;
    let result = receive(response, 2).await?;
    ensure!(result["isError"] != true, "MCP tool returned an error");
    let content = result["content"]
        .as_array()
        .context("MCP tool omitted content")?;
    let mut output = content
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(token) = token {
        output = output.replace(&token, "[redacted]");
    }
    output.retain(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'));
    let mut end = output.len().min(768);
    while !output.is_char_boundary(end) {
        end -= 1;
    }
    output.truncate(end);
    Ok(if output.is_empty() {
        "MCP tool returned no text.".into()
    } else {
        output
    })
}

async fn receive(mut response: Response, id: u64) -> Result<Value> {
    let sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let mut raw = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("MCP response interrupted"))?
    {
        ensure!(
            raw.len() + chunk.len() <= MAX_RESPONSE,
            "MCP response too large"
        );
        raw.extend_from_slice(&chunk);
        if sse {
            while let Some(end) = [
                raw.windows(2)
                    .position(|part| part == b"\n\n")
                    .map(|i| (i, 2)),
                raw.windows(4)
                    .position(|part| part == b"\r\n\r\n")
                    .map(|i| (i, 4)),
            ]
            .into_iter()
            .flatten()
            .min()
            {
                let event = raw.drain(..end.0 + end.1).collect::<Vec<_>>();
                let text = std::str::from_utf8(&event)
                    .map_err(|_| anyhow::anyhow!("invalid MCP event"))?;
                let data = text
                    .lines()
                    .filter_map(|line| line.strip_prefix("data:"))
                    .map(|line| line.strip_prefix(' ').unwrap_or(line))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !data.is_empty() {
                    let value: Value = serde_json::from_str(&data)
                        .map_err(|_| anyhow::anyhow!("invalid MCP event"))?;
                    if value["id"] == id {
                        return outcome(value, id);
                    }
                }
            }
        }
    }
    if sse {
        bail!("MCP stream ended before its reply");
    }
    outcome(
        serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid MCP reply"))?,
        id,
    )
}

fn outcome(value: Value, id: u64) -> Result<Value> {
    ensure!(
        value["jsonrpc"] == "2.0"
            && value["id"] == id
            && value["error"].is_null()
            && value["result"].is_object(),
        "invalid or failed MCP reply"
    );
    Ok(value["result"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn negotiates_session_and_reads_one_result_from_sse() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = McpServer {
            endpoint: format!("http://{}/mcp", listener.local_addr().unwrap()),
            token_env: None,
            tools: vec!["find".into()],
        };
        let fixture = async {
            for method in ["initialize", "notifications/initialized", "tools/call"] {
                let (socket, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(socket);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("POST /mcp "));
                let mut size = 0;
                let mut session = false;
                loop {
                    line.clear();
                    stream.read_line(&mut line).await.unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let (key, value) = line.split_once(':').unwrap();
                    if key.eq_ignore_ascii_case("content-length") {
                        size = value.trim().parse().unwrap();
                    }
                    if key.eq_ignore_ascii_case("mcp-session-id") {
                        session = value.trim() == "fixture-session";
                    }
                }
                assert_eq!(session, method != "initialize");
                let mut input = vec![0; size];
                stream.read_exact(&mut input).await.unwrap();
                let input: Value = serde_json::from_slice(&input).unwrap();
                assert_eq!(input["method"], method);
                let (status, headers, body) = match method {
                    "initialize" => ("200 OK", "Content-Type: application/json\r\nMCP-Session-Id: fixture-session\r\n",
                        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":VERSION,"capabilities":{"tools":{}}}}).to_string()),
                    "notifications/initialized" => ("202 Accepted", "", String::new()),
                    _ => {
                        assert_eq!(input["params"], json!({"name":"find","arguments":{"q":"fixture"}}));
                        ("200 OK", "Content-Type: text/event-stream\r\n",
                         format!("event: message\r\ndata: {}\r\n\r\n",
                            json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"fixture result"}]}})))
                    }
                };
                stream.write_all(format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        };
        let client = Client::builder().no_proxy().build().unwrap();
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(
                call(&client, "fixture", &server, "find", json!({"q":"fixture"})),
                fixture
            )
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap(), "fixture result");
    }
}
