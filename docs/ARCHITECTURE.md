# Lauren architecture

Lauren is one Rust package and one executable. Its terminal commands and
operator web portal are separate entry points; neither surface owns the
agent runtime. A gateway process can serve multiple configured profiles.

```text
src/
  main.rs, cli_help.rs       Command routing, arguments and help
  portal/                    Local HTTP, profile forms, QR display; no agent turns
    settings.rs              Profile/provider/vault operations exposed to the portal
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

The portal only serves HTTPS on loopback, accepts its own origin, requires a per-process admin
credential, and validates updates under the same settings lock used by CLI
writes. Save operations use an atomic replacement and reject stale revisions.
Browser responses do not expose vault values. Do not proxy the portal publicly.

## Delegation boundaries

- **Peer profile handoff:** available via the reviewed handoff flow. Two
  configured profiles must both opt in. The recipient uses its own model,
  model policy and veto hook. Only the reviewed note crosses the boundary;
  it does not carry memory, credentials or tool permissions. See [Handoffs](HANDOFFS.md).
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
