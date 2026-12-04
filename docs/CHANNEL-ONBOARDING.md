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

### Slack (planned)

Use a distributed Slack app with **Add to Slack**. The user selects a
workspace and grants the requested scopes. Slack may require a workspace
admin to approve, and some workspaces only allow Marketplace apps. Keep bot
tokens and installation records scoped to the workspace or enterprise, and
do not invite the bot into any channels automatically.

For Marketplace distribution, keep Socket Mode as the self-hosted option and
use a separate receiver for signed Slack HTTPS events for the distributed app.
The callback and event receiver must be separate from the owner-only portal.
An installation should stay inactive until a portal owner binds it to a
profile and approves the channels and people it can serve. Test two unrelated
workspaces, duplicate deliveries, revoked installs and wrong-workspace events
before recommending the distributed flow.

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
