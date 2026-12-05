# Local Agent2Agent preview

Lauren can receive a single text turn from an external agent using the Linux
Foundation [A2A v1.0 JSON-RPC binding](https://a2a-protocol.org/v1.0.1/specification/#94-core-methods).
This preview is a dedicated local process. It does not reuse the portal session,
enable ACP over HTTP, or turn the signed webhook into an A2A endpoint.

## Start

Use a dedicated profile with only the model credential it needs. Review that
profile's persona and rules for content that should not be sent to the model
or disclosed to a peer. A2A uses only that profile's model and optional
configured decision check; it does not inherit account, chat history, memory,
knowledge, MCP, shell, filesystem, or channel actions.

Create a fresh 32-byte random token using a private directory:

```sh
token_dir="$(mktemp -d)"
(umask 077; openssl rand -hex 32 > "$token_dir/a2a.token")
lauren a2a personal --token-file "$token_dir/a2a.token" --config /absolute/path/to/lauren.toml
```

The listener uses IPv4 loopback only, with default port 35150. Use
`--port PORT` to override it, or `--port 0` to request an unused ephemeral
port. Supply the private Vault unlock file to the trusted launcher when the
profile uses Vault; see [ACP setup](ACP.md). The bearer token is independent of
that file. Keep it out of logs, shell history, browser storage, and repository
files. Replacing the token and restarting revokes the old token. Do not
publish this preview through a tunnel, LAN proxy, or public hostname.

## Client contract

Configure the peer with the URL printed by Lauren. Both the
`/.well-known/agent-card.json` descriptor and `/a2a/v1` require an
`Authorization: Bearer …` header. The descriptor is not suitable for
unauthenticated discovery. Use a native client, not browser JavaScript.
POST JSON-RPC 2.0 with `Content-Type: application/json` and
`A2A-Version: 1.0`. Older versions and unversioned RPC requests are rejected.

```json
{
  "jsonrpc": "2.0",
  "id": "request-1",
  "method": "SendMessage",
  "params": {
    "message": {
      "messageId": "message-1",
      "role": "ROLE_USER",
      "parts": [{"text": "Summarize these two sentences."}]
    }
  }
}
```

Lauren returns `result.message` with role `ROLE_AGENT`, a new message ID,
a fresh one-shot context ID, and text, not a task. That context ID is not
retained and cannot be supplied back to Lauren. Each request uses a fresh,
unique message ID of up to
128 ASCII letters, digits, dots, underscores, or hyphens. Use up to 16
parts and 16 KiB of combined UTF-8 text. The process allows one model turn
at a time and at most 120 newly accepted messages per rolling ten minutes.
It rejects duplicate IDs in that window, including after a provider error.
The window and its hashed IDs are in memory only, not retained on restart.
No peer content is stored by this endpoint; the selected model and decision
provider can still receive it according to their configured destinations.

The preview does not implement outbound peers, asynchronous tasks, job
polling, streaming, cancellation, multi-turn context, callbacks, file
parts, agent skills execution, or A2A protocol certification. Clients that
always create a context ID or require task results must be adapted for this
subset. Use a directly configured local peer with the minimal request above;
compatibility with every third-party peer is not implied.
