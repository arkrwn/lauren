# Connect an ACP client

Lauren supports a text-only [Agent Client Protocol v1](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v1/overview.mdx)
endpoint over standard input and output. The ACP client launches Lauren rather
than opening a public URL. It can send prompts, keep a small conversation in
each session and request cancellation. The launcher selects one profile;
requests cannot switch profiles, access files, add MCP servers or run tools.

| Client setting | Value |
| --- | --- |
| Command | Absolute path to the Lauren executable |
| Arguments | `acp personal --config /absolute/path/to/lauren.toml` |
| Transport | stdio, newline-delimited JSON-RPC |

Use a dedicated profile and give it only the model credential it needs.
If Lauren uses a vault, set `LAUREN_VAULT_PASSWORD_FILE` in the trusted
launcher's environment to a private unlock file. Do not pass secret values
in the launch arguments. The selected profile's model, persona, rules and
configured decision check still apply. Turns go to the configured model
provider. The client-supplied working directory is validated for protocol
compatibility and never accessed; profile memory and other conversations
are not loaded. Session history is kept in memory only.

This is the Agent **Client** Protocol used by ACP clients, not the former
IBM Agent Communication Protocol, which merged into A2A. The current endpoint
does not expose ACP on HTTP, enable external agent execution, or expose any remote listener. For an HTTP integration, use the separate signed webhook.

Linux validation: build the binary and run
`python3 tests/acp_stdio.py target/debug/lauren`. This uses a synthetic model
and tests exchange, isolation and cancellation without live credentials.

## Signed webhook

In the portal, choose a profile and go to **Settings → Operations → Webhook**.
You can generate a signing key, save a port, and start or stop that profile's
loopback listener. The portal shows only whether the key is ready and its
server-side file path. It never returns the key, starts the process at login,
or exposes the listener externally. Portal-managed listeners stop when the
portal stops. A vault-backed profile needs the private server unlock file.

For a separate process managed outside the portal:
Run `lauren webhook personal --key-file /absolute/path/to/key --config /absolute/path/to/lauren.toml`.
Create the owner-only file with `(umask 077; openssl rand -hex 32 > /absolute/path/to/key)`.
Give the signing key only to the trusted caller, ideally with a dedicated profile
and key for each caller. The endpoint listens on `127.0.0.1:35149` by default;
`--port PORT` overrides it. Never expose this loopback listener directly to
the internet. A later remote deployment needs a separately configured
private HTTPS route and an independent machine access policy; it should not
reuse the browser portal's login or publish the portal.

Send `POST /v1/agent/message` with `Content-Type: application/json` and a body
like `{"prompt":"Hello"}`. Send Unix seconds as `X-Lauren-Timestamp`, a unique
random 16 to 64 character ID (ASCII letters, digits, hyphen or underscore) as
`X-Lauren-Delivery`, and `X-Lauren-Signature: v1=<hex HMAC-SHA256>`.
The HMAC input is the UTF-8 bytes of `v1:<timestamp>:<delivery>:` followed by
the exact raw request body bytes. Timestamp skew is limited to five minutes.
A repeated delivery returns HTTP 409 even after restarting; no response
is cached and an accepted delivery is never automatically re-sent to the
model. Other requests can return 429 while a turn is active. A 200 reply
contains `{"text":"..."}`.

The webhook is stateless for conversations. It never loads ACP history,
recalls other chats, or grants tool access. The replay ledger keeps only
delivery IDs and timestamps. The processing policy and credential come
from the profile chosen by the trusted launcher, not from the request.
