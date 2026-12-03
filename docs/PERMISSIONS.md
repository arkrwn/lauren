# Chat sessions and approvals

The daemon first authorizes the transport sender against the profile allowlist.
For Slack channel mentions it also checks the profile channel allowlist. The
daemon keeps conversation history in memory. Slack keys history by channel,
thread and actor. Telegram keys it by private chat and actor. WhatsApp keys it by the direct chat. A new chat starts
with empty history. Use `/new` to start again in the same chat and `/history` to
retrieve the immediately preceding session. A restart clears session history.
Slack replies, including history commands, are visible to the thread audience.

Action capabilities default to denied. The model only generates reply text. Profile
ignore prefixes can suppress turns. System One is optional and can veto model
turns when enabled. Post-turn logging is optional and records the profile and
completion without prompt or reply text.

A local operator can opt in to manager-reviewed pins in the profile settings:

```toml
[profiles.personal.permissions]
managers = ["telegram:123456"]
reviewed_pins = true
```

A manager must also be on the transport's allowlist. Use `slack:USER_ID`,
`telegram:USER_ID` or `whatsapp:NUMBER@s.whatsapp.net` for manager identifiers. An allowed user can send
`/request pin NOTE`. A different manager can see the proposed note with
`/requests` and decide with `/approve ID` or `/deny ID`. Review works in the
original conversation or the manager's private chat on the same transport and
profile. A request expires after ten minutes and can be approved once. The
requester can read approved notes using `/pins` in the originating conversation.

Run each configuration from a dedicated private directory. The private
`.lauren-actions-PROFILE.json` holds requests, pins and a bounded audit of
request and decision times, IDs and actors. Stop the daemon before copying the
file for backup or recovery. It contains note text and belongs on private
backup media.

## Reviewed action access

| Capability | Allowlisted user | Allowlisted manager |
| --- | --- | --- |
| Pin | Request with the legacy `reviewed_pins` switch or a `pin` role grant | Same, and can review other eligible requests |
| Tool | `tool_word_count` grants a request to count words in one line | Same with a manager role grant, and can review other eligible requests |
| System | `system_version` grants a request to read the Lauren version | Same with a manager role grant, and can review other eligible requests |
| MCP | `mcp_tool` grants requests for profile-allowlisted tools | Same with a manager role grant, and can review eligible requests |
| Other external integrations, terminal and other system operations | Denied | Denied |

Set `user_actions` and `manager_actions` under profile permissions. Both lists
default to empty. For example, `user_actions = ["tool_word_count"]` lets an
allowlisted user send `/request tool word-count some text`. A different
manager can inspect the exact arguments with `/requests` and approve once
with `/approve ID`. The requester can read the output with `/results` in the
original conversation. The version request is `/request system version`.
Approval rechecks the original transport allowlist and requester's role grant.
Audit entries include the decision, reviewer, requester, profile, conversation
and arguments. Keep action inputs and audit files private. Model output and
hook responses have no path to the action dispatcher.

## Optional history across restart

Each profile can opt in to an encrypted local archive. Generate a separate
32-byte random key encoded as 64 hex digits and store it in the profile vault
with `lauren vault set PROFILE LAUREN_HISTORY_KEY`. In environment credential
mode, supply it through the profile's environment reference instead.

```toml
[profiles.personal.history]
key_env = "LAUREN_HISTORY_KEY"
days = 7
```

Use `/history` in the same authorized chat to read the saved session after a
restart. A fresh session still sends no archived turns to the model. The
archive allows 1–30 days since the last save per conversation and keeps up to
128 actor/conversation records per profile. Expired records are ignored on
read and removed on the next archive write. Back up the private history
database and its key separately. Restore it with the same settings filename and original key. Early
candidate archives bound to an absolute path still require that path. Keep
backups private.

## Profile MCP tools and skills

Declare each Streamable HTTP MCP server and the exact tool names a profile may
use. Choose a trusted server. MCP endpoints accept HTTPS or loopback HTTP.
A configured bearer token is resolved through the profile credential store.

```toml
[profiles.personal.mcp.catalog]
endpoint = "https://tools.example.com/mcp"
token_env = "LAUREN_CATALOG_TOKEN"
tools = ["search"]

[profiles.personal.permissions]
managers = ["telegram:123456"]
user_actions = ["mcp_tool"]

[profiles.personal.skills]
research = "Summarize source material and include dates when present."
```

An authorized requester can list tools with `/mcp` and send
`/request mcp catalog/search {"q":"fixture"}`. A different authorized
manager reviews the target and exact JSON arguments with `/requests` and uses
`/approve ID`. Changing the approved server configuration invalidates the
pending request. Lauren durably consumes the approval before the HTTP call.
The requester reads bounded text output with `/results` in the original chat.
Failed or interrupted remote calls require a new reviewed request. Check the
server first if the previous result was unconfirmed.

The MCP client supports Streamable HTTP initialization, optional session IDs,
and JSON or SSE tool responses. Configure tool names explicitly. The model and
tool output cannot invoke another tool. Skills are trusted profile
instructions sent to that profile's provider and listed with `/skills`.
Skills have no execution or permission-granting behavior.

## System One decision deadlines

The optional System One hook runs before the model request for ordinary prompts.
Set `timeout_ms` on the profile hook to 100–15000 ms. The default is 3000 ms.
The reply must be a JSON object under 16 KiB with a `decision` of
`allow`, `deny`, or `review`. A denial or review response blocks generation
and gives the user a short status. A timeout, oversized reply, or unknown
decision also blocks generation. Server-provided metadata is excluded from
chat replies and the hook has no authority over approvals.

To use a shared Markdown skill document, enable it explicitly in each profile
that needs it. Paths are relative to the settings directory. Files are
limited to 4 KiB, and paths that escape that directory are rejected.

```toml
[profiles.personal.skill_files]
triage = "skills/triage/SKILL.md"
```

Restart after editing skill instructions. Lauren reads the document's text
as profile instructions. Keep required third-party notices when reusing
skill content.
