# Chat sessions and approvals

The daemon first authorizes the transport sender against the profile allowlist.
For Slack channel mentions it also checks the profile channel allowlist. The
daemon keeps conversation history in memory. Slack keys history by channel,
thread and actor. Telegram keys it by private chat and actor. WhatsApp keys it by the direct chat. A new chat starts
with empty history. Use `/new` to start again in the same chat and `/history` to
retrieve the immediately preceding session. A restart clears session history.
Slack replies, including history commands, are visible to the thread audience.

Tools, MCP, external integrations, and terminal and system access are denied.
The model only generates reply text and cannot invoke an action. Profile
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
