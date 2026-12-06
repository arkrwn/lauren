# Channel onboarding

The portal separates linking an account from deciding who Lauren can answer.
A connection does not grant a conversation, a tool, or a model any access.
The existing self-hosted token flow remains usable without a hosted service.

## Supported flow

- **WhatsApp:** Enter the handset's international number to bind the link to
  the right account. Scan the QR from WhatsApp's Linked Devices screen. A
  successful link saves the existing private device state, not a new profile
  configuration. Configure allowed contacts and enable replies separately.
  QR linking uses the existing linked-device adapter; it is not Meta's
  WhatsApp Business Platform Cloud API. Test with a dedicated number first.
- **Slack:** Existing self-hosted installs use Socket Mode and an app token
  plus a bot token. Configure the allowed people and rooms in Channel settings.
- **Telegram:** With the optional manager configured, choose **Connect Telegram**,
  tap **Start** in the manager chat, then use **Create bot in Telegram**. Keep
  the suggested username so it can be matched to this connection. Return to the
  portal: Lauren saves the bot token in the existing vault without showing it
  and opens **Channel settings**. You can choose **Allow only my Telegram account**
  or enter other allowed IDs, then save and start or restart the gateway. No
  Telegram messages are processed just because a bot was linked. The manual
  BotFather token path still works.

## Managed setup details

### Slack OAuth (foundation only; not yet available in the portal)

Use a distributed Slack app with **Add to Slack**. The user selects a
workspace and grants the requested scopes. Slack may require a workspace
admin to approve, and some workspaces only allow Marketplace apps. The OAuth
core prepares a Slack-hosted consent link with three bot scopes
(`app_mentions:read`, `chat:write`, and `im:history`) and an exact, registered
HTTPS callback on a separately configured ingress. OAuth state expires in
five minutes, is single-use, and is bound to the owner session and the
selected Lauren profile. The code exchange is pinned to Slack over HTTPS.
Only a bot token for the configured app and a specific workspace can advance
to explicit confirmation. User tokens, enterprise installs, incoming webhook
grants, and rotating credentials are rejected in this first slice.

This code does not open a listener, store a credential, enable a route, or
allow any Slack room or user. The self-hosted Socket Mode flow is unchanged.
To enable the distributed flow, the separate callback must stage the code
briefly without exchanging it and return only an opaque handoff to the existing
Access-protected portal. The authenticated portal must consume the state before
exchange; only a subsequently confirmed workspace can be stored in Vault.
The dormant Events foundation checks the five-minute signed timestamp and a
64 KiB limit before parsing the original body. It records only delivery IDs
and timestamps in a private SQLite ledger (48-hour retention, bounded size).
A retry is recognized after restart. Only a single bot installation matching
the exact app, workspace, and bot user can record a receipt. It rejects
enterprise authorization, shared channels, missing shared-channel evidence,
and conflicting workspace IDs. Only human mentions and one-to-one DM events
are recognized; **no payload is stored or forwarded, and a receipt grants no
channel, user, tool, or model access**. Slack's URL verification challenge and
other callbacks are not enabled by this foundation.

A future separate HTTP adapter needs bounded reads and concurrency, signed
URL verification, and an atomic inbox if it will dispatch events. It must
independently apply owner-approved channel and user rules. Do not use the
owner portal as the receiver or invite the bot to channels automatically.
Live compatibility still requires validation against a dedicated Slack
workspace before enabling distribution.

See [Slack request verification](https://docs.slack.dev/authentication/verifying-requests-from-slack/)
and [Events API envelopes](https://docs.slack.dev/apis/events-api/).

References: [Viktor's Slack install](https://viktor.com/docs/add-viktor-to-slack),
[Slack distribution](https://docs.slack.dev/app-management/distribution/),
[Slack OAuth](https://docs.slack.dev/authentication/installing-with-oauth/),
and [Socket Mode](https://docs.slack.dev/apis/events-api/using-socket-mode/).

### Telegram

For self-hosting, create a dedicated manager in BotFather, enable **Bot
Management Mode**, and set its token as `LAUREN_TELEGRAM_MANAGER_TOKEN` in the
portal service's private environment. Keep it separate from a chat bot. Only
one portal should receive updates for that manager token; do not use its
webhook or share its token with another poller. Create a Lauren vault first.
A portal that already has a private `LAUREN_VAULT_PASSWORD_FILE` can save the
connection without another unlock. Otherwise, the owner unlocks the vault
once to save it. Without these prerequisites the manual path remains usable.

The pairing link lasts five minutes and connects only the Telegram account
that used its private Start challenge. It also requires the exact generated
bot username. No historical chats are imported and no allowlist is granted
until the owner saves Channel settings. If you cancel after creating a bot
but before saving it in the portal, manage that bot directly in BotFather.

References: [Telegram Managed Bots](https://core.telegram.org/bots/features#managed-bots)
and [Telegram Bot API](https://core.telegram.org/bots/api#getmanagedbottoken).

## Verify runtime and reply evidence

Open **Settings → Operations → Gateway**, start or restart the portal-managed
gateway, and select **Refresh status**. The row separates three observations:

1. **Saved setup**: a local WhatsApp link or configured credentials and an
   explicit reply policy. This does not contact the platform.
2. **Transport ready**: in this process, WhatsApp has finished its initial
   offline sync and is logged in, Telegram has returned a successful poll, or
   Slack has sent a Socket Mode `hello`. Reconnecting is reported separately
   from a process merely running.
3. **Last reply accepted by platform**: the platform acknowledged a final send.
   WhatsApp success requires a matching message-class server ACK, not just the
   local SDK accepting a send; missing or ambiguous acknowledgments time out.
   This does not prove the intended device received or read it. Failed or timed
   out sends report **Unconfirmed**; this signal never triggers retries.

This observation is for the gateway this portal started, not an independently
launched `lauren run`. After saving new settings, restart the gateway before
testing. Status snapshots contain only channel, profile, state and coarse
timestamps; no handset number, channel ID, message ID, text, credentials or
third-party transport URLs. The snapshot is held in memory and is cleared
when a process stops or restarts. This is an operational view, not an audit
or retention system.

### Physical WhatsApp acceptance

Use a dedicated test handset and a **different** allowed contact. Do not use an
owner's or customer's existing number, and do not enable replies for an entire
address book.

1. QR-link the handset. Confirm **Linked locally · Replies paused** before
   enabling replies or starting the gateway. Save the separate allowlist and
   enable replies, then start the gateway.
2. Refresh until **Transport ready**. From the allowed contact, send a unique
   test text. Check that **Allowed message observed** or a session in the bot
   inspector appears, then wait for the first-message takeover window (up to
   five minutes). Confirm exactly one reply on the sending phone and a
   corresponding platform acceptance in Gateway. A denied sender must not
   produce a model request.
3. Repeat with a different message. Reply manually from the linked handset
   during the takeover window: there must be no bot reply and no model call.
   Restart the gateway and confirm neither event produces a duplicate.
4. Exercise one reconnect and check a brand-new message. Do not count
   **Configured** or a platform acknowledgment as a substitute for the phone
   check. Record each tested platform and device separately.

The browser fixture models the readiness states with synthetic metadata. The
Rust tests exercise bounded private-pipe frames, the WhatsApp queue's durable
deduplication and owner-takeover gates, and the Slack receipt queue. A fixture
does not verify a live provider or a physical handset.
