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
- **Telegram:** Existing self-hosted installs use a bot token, with allowed user
  IDs set in Channel settings.

## One-click setup design, not enabled yet

### Slack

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

Telegram supports a manager bot and a link that lets the user create their
bot inside Telegram. A manager configured once by the operator receives the
creation event and can request the new token through the Bot API. A self-hosted
instance should be able to use its own manager or continue using BotFather.
Do not bundle a shared manager credential.

Bind the new bot to the initiating owner and pending profile before saving
its token. Do not enroll another chat or send live replies automatically.
Test mismatched owner, expired requests, and replayed events before enabling
this flow. Keep the manual token option.

References: [Telegram Managed Bots](https://core.telegram.org/bots/features#managed-bots)
and [Telegram Bot API](https://core.telegram.org/bots/api#getmanagedbottoken).
