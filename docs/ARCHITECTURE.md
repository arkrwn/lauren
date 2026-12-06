# Lauren architecture

Lauren is one Rust package and one executable. Its terminal commands and
operator web portal are separate entry points; neither surface owns the
agent runtime. A gateway process can serve multiple configured profiles.

```text
src/
  main.rs, cli_help.rs       Command routing, arguments and help
  portal/                    HTTPS, browser chat, accounts, settings and QR linking
    settings.rs              Profile/provider/vault operations exposed to the portal
    models.rs                Read-only catalog for the saved provider route
    pairing.rs               Operator-controlled, expiring WhatsApp QR display
    tls.rs                   HTTPS identity and loopback certificate setup
  settings_store/            Validated TOML transactions shared by CLI and portal
  config.rs, bootstrap.rs    Schema, persona files and private starter structure
  daemon.rs, local_chat.rs   Messaging and terminal turn entry points
  provider.rs                Provider adapters and model routing
  actions.rs, mcp.rs         Tool policy, approvals and MCP transport
  handoff*.rs                Manager-reviewed peer-profile handoffs
  profile_state/, history.rs Persistent memory, knowledge and session state
  whatsapp/, telegram_poll.rs
                             Channel adapters; Slack Socket Mode lives in daemon.rs
  vault.rs, backup.rs        Local secrets and installation snapshots
starter/                     Default profile, persona files, skills and MCP example
tests/                       CLI, portal, native packages and channel simulations
```

The default local setup serves HTTPS on IPv4 loopback and enables team
accounts. Remote access requires a verified identity-aware connector over a
private Unix socket and a matching HTTPS origin. The connector validates
the access assertion; Lauren independently checks the application session
in account mode. Do not expose the portal through an unauthenticated proxy.
CLI and portal settings writes share a lock, atomically replace files, and
reject stale revisions. Saved Vault credentials are not returned in full.

See the [request flow and platform support](../README.md#how-it-works),
[verified proxy setup](SETUP.md#browser-access-through-a-verified-proxy),
and [account lifecycle](TEAM-ACCOUNTS.md).

## Delegation boundaries

- **Peer profile handoff:** available via the reviewed handoff flow. Two
  configured profiles must both opt in. The recipient uses its own model
  policy and veto hook. Only the reviewed note crosses the boundary;
  it does not carry memory, credentials or tool permissions. See [Peer handoff commands](#peer-handoff-commands).
- **Temporary subagent:** a separate planned runtime feature, not another
  profile and not a tool exposed from the portal. The parent stays responsible
  for the conversation, writes and approvals. A child gets a bounded task,
  explicit context, a read-only tool subset and a deadline. Its result goes to
  the parent, not the user's chat. Record queued, running and terminal status;
  expose cancellation without assuming a cancellation request means the work
  has stopped. Start without recursive workers or inherited secrets.

Keep policy checks at the runtime boundary. Move channel adapters into a shared
module when there is clear benefit; split external crates only when a stable
embedding interface has a caller. Don't duplicate config, state or permission
models to satisfy a directory layout.

## State and approvals

- A profile owns its route and credential references. Changing providers
  requires a new credential reference instead of forwarding the old key.
  Fallback is opt-in (up to five ordered alternatives) and advances only on
  explicit 429/503 before an output delta. It never replays a partial stream.
- Terminal Markdown lookup is bounded and opt-out. Remote state is scoped
  by profile, actor and conversation. Slack uses the thread audience;
  Telegram uses its private chat, and WhatsApp uses its direct chat. Work and
  daily notes expire after one hour and one day; curated memory and knowledge
  revisions persist. Reviewed answers require separate example and test
  records, verified evaluation and explicit promotion. Rollback is local.
- Default tool access is denied. Managers can review documented, exact
  actions for pins, word count, version lookup and allowlisted MCP calls,
  when their role and transport allowlist permit it. The model doesn't
  grant permissions. System One can veto a turn, not authorize tools.
- Profile allowlists are not OS process isolation. Do not share a local
  operating-system account or its data directory with untrusted admins.
  Treat vault files, linked-device keys and snapshots as sensitive.
- Slack and Telegram keep receipt IDs to suppress replay after restart. A
  claim interrupted by a crash may leave the message unanswered; diagnostics
  report it rather than replaying. WhatsApp's direct reply queue waits five
  minutes for owner takeover before model dispatch, subject to successful
  channel synchronization. Test both aspects on a dedicated handset.

Example operator-managed note:

```sh
printf '%s\n' 'Use UTC for the exercise.' |
  lauren state personal put curated telegram:17 telegram:17 runbook-1
lauren state personal find memory telegram:17 telegram:17 UTC
```

## Peer handoff commands

For a peer handoff, opt both profiles in via `handoff_peers`; request it
privately with `/handoff request PROFILE EXACT_ACTOR_ID NOTE`. Both managers
review the exact note with `/handoff inspect ID` and approve independently
via `/handoff approve ID`. Only the intended recipient can take it or ask
for a one-turn answer. Sending the answer back requires a separately
reviewed handoff. There is no automatic tool delegation or temporary
subagent runtime.

### Account boundary

The account database lives outside portable settings. The owner gate is separate from group
sessions. Invited accounts have an expiring password-rotation session, then an expiring
authenticator-enrollment session, then a member session. All normal management APIs require
the owner cookie checked against the owner session table and, in team mode, enrolled TOTP.
Member APIs resolve their group again on each request, share only explicitly granted
capabilities, and do not reuse the owner's persona or context in model requests. Member
history is stored separately, scoped to the account installation, member
identity and resolved profile. Shared Knowledge filters exact source paths
in local SQL before loading excerpts. A member's effective tool set is its
group allowlist minus individual restrictions, and tool calls use a closed
local registry, not the owner runtime. See
[account lifecycle, deployment and limits](TEAM-ACCOUNTS.md).
