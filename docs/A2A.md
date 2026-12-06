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
In direct-message mode no peer content is retained by this endpoint. The selected model
and decision provider can still receive it according to their configured destinations.

Clients that always create a context ID on their first turn must omit it
for this preview. No caller-supplied context or task ID can append messages
to an existing request.

## Opt-in task handoff (poll or cancel)

Add `--tasks` to the trusted launcher when the one authorized local peer
needs an addressable job. Do not give the same bearer to unrelated peers:
each launcher/token is one authorization scope. With multiple independent
peers, start separate loopback listeners, separate private token files and
dedicated profiles. A browser session or another listener does not authorize
polling or canceling a task on this listener. Do not expose this service as a
remote endpoint. The token holder is authorized to submit **text to the
configured model**; it receives no owner privileges.

Set `"configuration": {"returnImmediately": true}` alongside `message` in
`SendMessage.params`. The response contains `result.task` with the task's
server-generated `id`, `contextId` and `status.state`. Leave this option out to
keep the direct message behavior above.

```json
{"jsonrpc":"2.0","id":"status-1","method":"GetTask","params":{"id":"TASK_ID","historyLength":0}}
```

```json
{"jsonrpc":"2.0","id":"cancel-1","method":"CancelTask","params":{"id":"TASK_ID"}}
```

Both return a Task directly in `result`. Check for `TASK_STATE_WORKING`,
`TASK_STATE_COMPLETED`, `TASK_STATE_FAILED` or `TASK_STATE_CANCELED`. The
completed result contains one text artifact in `artifacts[0].parts`; no task
history is returned. Polling never triggers inference. Wait before polling
again; a missing or expired task returns `-32001`. Canceling a terminal job
returns `-32002`. A confirmed cancellation stops Lauren from waiting for the
provider and ignores a late result. It does not undo work already received
by the provider or guarantee no charge.

Acceptance is bounded to one model request at a time, a 60-second task
deadline and sixteen retained task records. Completed output over 16 KiB
fails; only final result text is retained, in memory. It becomes inaccessible
five minutes after the terminal transition and is pruned periodically. No
job, output, pending input, or task ID survives a process restart, and no
task is automatically retried. Replayed `messageId` values remain refused
during the existing ten-minute replay window. The configured model and
optional decision provider still see the submitted text per their own policies.

This preview does not implement outbound peers, task listing, push
notifications, streaming, callbacks, files, or multi-turn context. It has a
JSON-RPC loopback simulator regression and an optional interoperability
check using the official pinned Python SDK. Neither is protocol
certification or a test of every third-party agent. The provider is always
a synthetic local fixture in these tests.

```sh
python3 tests/a2a_local.py target/release/lauren
python3 -m venv /tmp/lauren-a2a-sdk
/tmp/lauren-a2a-sdk/bin/pip install 'a2a-sdk==1.4.0'
LAUREN_TEST_A2A_SDK=1 /tmp/lauren-a2a-sdk/bin/python tests/a2a_local.py target/release/lauren
```
