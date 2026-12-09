//! Legacy MCP 2024-11-05 HTTP + Server-Sent Events session.

use anyhow::{Context, Result, ensure};
use reqwest::{Client, Response, Url, header};
use serde_json::Value;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

const MAX_EVENT: usize = 64 * 1024;
const MAX_WIRE_BYTES: usize = 4 * MAX_EVENT;
const MAX_EVENTS: usize = 64;
const STEP_LIMIT: Duration = Duration::from_secs(15);
const SESSION_LIMIT: Duration = Duration::from_secs(45);

pub(crate) struct Session {
    client: Client,
    headers: header::HeaderMap,
    target: Url,
    stream: Response,
    events: Events,
    expires: Instant,
}

impl Session {
    /// The caller must supply an explicitly approved URL and a client built
    /// with redirect policy `none`. Never use a client with automatic
    /// redirects here: the same validated headers accompany GET and POST.
    pub(crate) async fn connect(
        client: &Client,
        url: &Url,
        headers: &header::HeaderMap,
    ) -> Result<Self> {
        let started = Instant::now();
        let deadline = started + STEP_LIMIT;
        let mut stream = timeout_at(
            deadline,
            client
                .get(url.clone())
                .headers(headers.clone())
                .header(header::ACCEPT, "text/event-stream")
                .send(),
        )
        .await
        .context("Legacy MCP endpoint timed out")?
        .map_err(|_| anyhow::anyhow!("Legacy MCP connection failed"))?;
        ensure!(
            stream.status().is_success() && stream.url() == url,
            "Legacy MCP rejected the connection"
        );
        ensure!(
            stream
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next())
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream")),
            "Legacy MCP endpoint did not return an event stream"
        );
        let mut events = Events::default();
        let first = timeout_at(deadline, read_event(&mut stream, &mut events))
            .await
            .context("Legacy MCP did not announce a message endpoint in time")??;
        ensure!(
            first.kind == "endpoint",
            "Legacy MCP omitted the message endpoint"
        );
        let target = post_target(url, &first.data)?;
        Ok(Self {
            client: client.clone(),
            headers: headers.clone(),
            target,
            stream,
            events,
            expires: started + SESSION_LIMIT,
        })
    }

    /// Opaque server-issued query values should be redacted from any result.
    pub(crate) fn query_values(&self) -> impl Iterator<Item = String> + '_ {
        self.target
            .query_pairs()
            .filter(|(_, value)| !value.is_empty())
            .map(|(_, value)| value.into_owned())
    }

    fn deadline(&self) -> Instant {
        self.expires.min(Instant::now() + STEP_LIMIT)
    }

    async fn post(&self, deadline: Instant, message: &Value) -> Result<()> {
        ensure!(Instant::now() < deadline, "Legacy MCP session expired");
        let encoded = serde_json::to_vec(message)
            .map_err(|_| anyhow::anyhow!("Invalid legacy MCP message"))?;
        ensure!(
            encoded.len() <= MAX_EVENT,
            "Legacy MCP message exceeded its size limit"
        );
        let response = timeout_at(
            deadline,
            self.client
                .post(self.target.clone())
                .headers(self.headers.clone())
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header(header::CONTENT_TYPE, "application/json")
                .body(encoded)
                .send(),
        )
        .await
        .context("Legacy MCP message timed out")?
        .map_err(|_| anyhow::anyhow!("Legacy MCP message failed"))?;
        ensure!(
            response.status().is_success() && response.url() == &self.target,
            "Legacy MCP rejected the message"
        );
        Ok(())
    }

    pub(crate) async fn notify(&self, message: Value) -> Result<()> {
        ensure!(
            message["jsonrpc"] == "2.0"
                && message["method"].is_string()
                && message.get("id").is_none(),
            "Invalid legacy MCP notification"
        );
        self.post(self.deadline(), &message).await
    }

    pub(crate) async fn request(&mut self, message: Value, id: u64) -> Result<Value> {
        ensure!(
            message["jsonrpc"] == "2.0"
                && message["method"].is_string()
                && message["id"].as_u64() == Some(id),
            "Invalid legacy MCP request"
        );
        let deadline = self.deadline();
        self.post(deadline, &message).await?;
        timeout_at(deadline, async {
            loop {
                let event = read_event(&mut self.stream, &mut self.events).await?;
                ensure!(
                    event.kind != "endpoint",
                    "Legacy MCP attempted to change its message endpoint"
                );
                if event.kind != "message" {
                    continue;
                }
                let mut reply: Value = serde_json::from_str(&event.data)
                    .map_err(|_| anyhow::anyhow!("Invalid legacy MCP response"))?;
                ensure!(reply["jsonrpc"] == "2.0", "Invalid legacy MCP response");
                if reply["id"].as_u64() != Some(id) {
                    continue;
                }
                ensure!(
                    reply.get("error").is_none() && reply.get("method").is_none(),
                    "Legacy MCP returned a protocol error"
                );
                return reply
                    .get_mut("result")
                    .map(Value::take)
                    .context("Legacy MCP omitted a result");
            }
        })
        .await
        .context("Legacy MCP response timed out")?
    }
}

fn post_target(endpoint: &Url, uri: &str) -> Result<Url> {
    ensure!(
        !uri.is_empty()
            && uri.len() <= 2048
            && uri
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && byte != b'\\'),
        "Invalid legacy MCP message endpoint"
    );
    let target = endpoint
        .join(uri)
        .map_err(|_| anyhow::anyhow!("Invalid legacy MCP message endpoint"))?;
    ensure!(
        target.has_host()
            && target.origin() == endpoint.origin()
            && target.username().is_empty()
            && target.password().is_none()
            && target.fragment().is_none(),
        "Legacy MCP message endpoint must stay on the approved origin"
    );
    Ok(target)
}

async fn read_event(stream: &mut Response, events: &mut Events) -> Result<Event> {
    loop {
        if let Some(event) = events.next()? {
            return Ok(event);
        }
        let chunk = stream
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("Legacy MCP stream interrupted"))?;
        if let Some(chunk) = chunk {
            events.push(&chunk)?;
        } else {
            events.ended = true;
            return events.next()?.context("Legacy MCP stream ended");
        }
    }
}

struct Event {
    kind: String,
    data: String,
}

#[derive(Default)]
struct Events {
    buffer: Vec<u8>,
    cursor: usize,
    scanned: usize,
    wire_bytes: usize,
    event_bytes: usize,
    event_count: usize,
    kind: String,
    data: String,
    first_line_seen: bool,
    ended: bool,
}

impl Events {
    fn push(&mut self, bytes: &[u8]) -> Result<()> {
        let pending = self.buffer.len() - self.cursor;
        ensure!(
            bytes.len() <= MAX_EVENT - pending && bytes.len() <= MAX_WIRE_BYTES - self.wire_bytes,
            "Legacy MCP stream exceeded its size limit"
        );
        if self.cursor != 0 {
            self.buffer.drain(..self.cursor);
            self.scanned -= self.cursor;
            self.cursor = 0;
        }
        self.wire_bytes += bytes.len();
        self.buffer.extend_from_slice(bytes);
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Event>> {
        loop {
            let Some(relative) = self.buffer[self.scanned..]
                .iter()
                .position(|byte| matches!(byte, b'\n' | b'\r'))
            else {
                self.scanned = self.buffer.len();
                return Ok(None);
            };
            let end = self.scanned + relative;
            let ends_in_cr = self.buffer[end] == b'\r';
            if ends_in_cr && !self.ended && end + 1 == self.buffer.len() {
                // Wait for the next byte to distinguish CRLF from bare CR.
                self.scanned = end;
                return Ok(None);
            }
            let next =
                end + 1 + usize::from(ends_in_cr && self.buffer.get(end + 1) == Some(&b'\n'));
            self.event_bytes += next - self.cursor;
            ensure!(
                self.event_bytes <= MAX_EVENT,
                "Legacy MCP event exceeded its size limit"
            );
            let line = &self.buffer[self.cursor..end];
            let line = if self.first_line_seen {
                line
            } else {
                self.first_line_seen = true;
                line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
            };
            self.cursor = next;
            self.scanned = next;
            if line.is_empty() {
                self.event_bytes = 0;
                let kind = std::mem::take(&mut self.kind);
                if self.data.is_empty() {
                    continue;
                }
                ensure!(
                    self.event_count < MAX_EVENTS,
                    "Legacy MCP sent too many events"
                );
                self.event_count += 1;
                let mut data = std::mem::take(&mut self.data);
                data.pop(); // SSE joins data lines using LF and ignores the final LF.
                return Ok(Some(Event {
                    kind: if kind.is_empty() {
                        "message".into()
                    } else {
                        kind
                    },
                    data,
                }));
            }
            let line = std::str::from_utf8(line)
                .map_err(|_| anyhow::anyhow!("Invalid legacy MCP event encoding"))?;
            let (field, value) = line.split_once(':').map_or((line, ""), |(key, value)| {
                (key, value.strip_prefix(' ').unwrap_or(value))
            });
            match field {
                "event" => {
                    self.kind.clear();
                    self.kind.push_str(value);
                }
                "data" => {
                    self.data.push_str(value);
                    self.data.push('\n');
                }
                _ => {}
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_same_origin_post_destinations_are_accepted() {
        let site = Url::parse("https://example.test/sse").unwrap();
        assert_eq!(
            post_target(&site, "/messages?sessionId=opaque-token")
                .unwrap()
                .as_str(),
            "https://example.test/messages?sessionId=opaque-token"
        );
        assert!(post_target(&site, "https://example.test/messages?a=b").is_ok());
        for bad in [
            "https://elsewhere.test/messages?sessionId=opaque-token",
            "//elsewhere.test/messages",
            "http://example.test/messages",
            "https://example.test:8443/messages",
            "https://somebody@example.test/messages",
            "https://:synthetic-secret@example.test/messages",
            "data:text/plain,synthetic-secret",
            "mailto:synthetic-secret@example.test",
            "blob:https://example.test/messages",
            "/messages#fragment",
            " /messages",
            "",
        ] {
            let error = post_target(&site, bad).unwrap_err().to_string();
            assert!(!error.contains("opaque-token") && !error.contains("synthetic-secret"));
        }
    }

    #[test]
    fn parses_utf8_sse_across_arbitrary_chunk_boundaries() {
        let raw = ": ping\r\nevent: endpoint\rdata: /messages?session=one\r\n\r\n\
                   data: {\"kind\":\"test\",\n\
                   data: \"emoji\":\"🙂\"}\n\n";
        let mut parser = Events::default();
        let mut events = Vec::new();
        for byte in raw.bytes() {
            parser.push(&[byte]).unwrap();
            if let Some(event) = parser.next().unwrap() {
                events.push(event);
            }
        }
        assert_eq!(events.len(), 2);
        assert_eq!(
            (&*events[0].kind, &*events[0].data),
            ("endpoint", "/messages?session=one")
        );
        assert_eq!(
            (&*events[1].kind, &*events[1].data),
            ("message", "{\"kind\":\"test\",\n\"emoji\":\"🙂\"}")
        );
    }

    #[test]
    fn final_carriage_return_delimits_a_complete_event() {
        let mut parser = Events::default();
        parser.push(b"data: fixture\r\r").unwrap();
        assert!(parser.next().unwrap().is_none());
        parser.ended = true;
        assert_eq!(parser.next().unwrap().unwrap().data, "fixture");
    }

    #[test]
    fn incomplete_oversized_event_is_rejected() {
        let mut parser = Events::default();
        assert!(parser.push(&vec![b'x'; MAX_EVENT + 1]).is_err());
    }
    #[tokio::test]
    async fn authenticates_legacy_handshake_posts_and_matches_streamed_reply() {
        use serde_json::json;
        use tokio::{
            io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
            net::{TcpListener, TcpStream},
            time::timeout,
        };

        async fn request(stream: &mut BufReader<TcpStream>, path: &str) -> Vec<u8> {
            let mut first = String::new();
            stream.read_line(&mut first).await.unwrap();
            assert_eq!(first.trim_end(), path);
            let mut size = 0;
            let mut credentials_present = false;
            loop {
                let mut line = String::new();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (key, value) = line.split_once(':').unwrap();
                if key.eq_ignore_ascii_case("content-length") {
                    size = value.trim().parse().unwrap();
                }
                if key.eq_ignore_ascii_case("x-workspace-key") {
                    credentials_present = value.trim() == "synthetic-legacy-fixture";
                }
            }
            assert!(credentials_present);
            let mut body = vec![0; size];
            stream.read_exact(&mut body).await.unwrap();
            body
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/sse", listener.local_addr().unwrap())).unwrap();
        let server = async {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            assert!(request(&mut stream, "GET /sse HTTP/1.1").await.is_empty());
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n: heartbeat\r\nevent: endpoint\r\ndata: /message?session=isolated%20value&empty=\r\n\r\n").await.unwrap();
            for expected in ["initialize", "notifications/initialized", "tools/list"] {
                let mut post = BufReader::new(listener.accept().await.unwrap().0);
                let body = request(
                    &mut post,
                    "POST /message?session=isolated%20value&empty= HTTP/1.1",
                )
                .await;
                let sent: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(sent["method"], expected);
                post.write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
                if let Some(id) = sent["id"].as_u64() {
                    let result = if expected == "initialize" {
                        json!({"protocolVersion":"2024-11-05"})
                    } else {
                        json!({"tools":[{"name":"fixture"}]})
                    };
                    let event = format!(
                        "event: message\ndata: {}\n\n",
                        json!({"jsonrpc":"2.0","id":id,"result":result})
                    );
                    stream.write_all(b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":99,\"result\":{}}\n\n").await.unwrap();
                    stream.write_all(event.as_bytes()).await.unwrap();
                }
            }
        };
        let client = async {
            let client = Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let mut headers = header::HeaderMap::new();
            headers.insert(
                "x-workspace-key",
                header::HeaderValue::from_static("synthetic-legacy-fixture"),
            );
            let mut session = Session::connect(&client, &url, &headers).await.unwrap();
            assert_eq!(
                session.query_values().collect::<Vec<_>>(),
                ["isolated value"]
            );
            let initialize = session
                .request(json!({"jsonrpc":"2.0","id":1,"method":"initialize"}), 1)
                .await
                .unwrap();
            assert_eq!(initialize["protocolVersion"], "2024-11-05");
            session
                .notify(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .await
                .unwrap();
            let tools = session
                .request(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), 2)
                .await
                .unwrap();
            assert_eq!(tools, json!({"tools":[{"name":"fixture"}]}));
        };
        timeout(Duration::from_secs(3), async {
            tokio::join!(server, client)
        })
        .await
        .unwrap();
    }
}
