# Lauren

A self-hosted personal assistant in Rust. One daemon can host multiple
independent profiles, each with its own model, persona and chat bindings.
Configure it with TOML, a CLI, or a terminal settings menu. No web dashboard is
required.

**0.0.1** is the initial Slack and Telegram test baseline, not a production
release. Use a separate test bot and a private test channel.

## Quick start

Install a current stable Rust toolchain, then:

```sh
cargo build --release --locked
./target/release/lauren init
./target/release/lauren edit
./target/release/lauren check
./target/release/lauren run
```

`lauren profiles` lists the effective profile bindings without showing secrets.
`lauren tui` opens a terminal menu for inspecting, validating, and editing the
same TOML. Commands accept an optional alternate config path. Config changes
apply on restart. `VISUAL` or `EDITOR`, if set, should be an executable path.

### Providers

Define a provider's endpoint and wire format under `[providers.NAME]`. Select it,
the exact model ID, and an environment-variable reference to its API key under
`[profiles.NAME]`. Each profile can choose different credentials for the same
provider. Do not put keys in TOML or pass them as CLI arguments.

- `openai_compatible` appends `/chat/completions` to the base URL. OpenRouter's
  base URL is `https://openrouter.ai/api/v1`.
- `anthropic_compatible` appends `/messages` to the base URL and uses the
  Anthropic API version and key headers. Supply the endpoint's API prefix,
  typically ending in `/v1`, not the full method path.

HTTPS is required except for loopback. Only use a trusted endpoint: it receives
the selected credential, persona, and conversation context.

### Slack

Create a test Slack app with Socket Mode on and an app token with
`connections:write`. Add bot scopes `chat:write`, `app_mentions:read`, and
`im:history` (for direct messages). Subscribe to `app_mention` and
`message.im`, install the app, and invite it to the test channel. Set the
app/token references and allowlisted user and channel IDs in the profile.
Start a channel thread by mentioning the bot. Replies use the existing thread
root or the timestamp of the triggering message.

### Telegram

Create a separate bot with BotFather. Add its token reference and permitted
numeric user IDs to the profile. Do not run a webhook or another polling process
for the same test bot. Send a text in a private chat. Replies are ordinary
messages in that chat, without reply quotes. Groups are not processed.

### Sessions and hooks

Context is bounded and held in memory. Slack keys it by thread and user;
Telegram keys it by private chat and user. A new Slack thread starts clean;
send `!new` to reset a conversation explicitly. Restart clears context.
Use separate bot accounts for independent profiles.

The pre-model hook can ignore configured prefixes without calling a model.
Experimental System One can veto model calls through a trusted decision
endpoint. Its optional pre-model adapter sends `{model,event,text}` and accepts
`{"decision":"allow"}`, `deny`, or `review`; only `allow` proceeds. Disabled by
default. Enabling it sends message text to that service. Custom plugin
attachment, post-hook actions, and compatibility with specific System One
implementations are not part of this baseline.

## Current limits

Text replies are non-streaming. No shell, external tools, MCP, or cross-profile
recall are enabled. Durable delivery deduplication, an encrypted vault,
manager approvals, scheduled jobs, tiered memory, knowledge, skill evaluation,
and WhatsApp are follow-up work. Live Talk, STT, and TTS are reserved for
optional experimental integrations. After a restart, an unconfirmed inbound
update can be replayed; do not connect a production bot.

## Versions and license

The initial development baseline is `0.0.1`. Subsequent releases follow
[Semantic Versioning](https://semver.org/); `1.0.0` marks a stable public
interface. Lauren is licensed under [Apache-2.0](LICENSE). Retained upstream
notices are in [NOTICE-MOLTIS](NOTICE-MOLTIS). The Slack reconnect backoff
module was adapted from Moltis at commit `8a12400d`.
