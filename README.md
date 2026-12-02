# Lauren

**Quick setup:** Run `lauren setup` for the Ratatui wizard. Configure providers, models, Telegram, Slack, WhatsApp settings, and the encrypted vault without editing TOML. See the [interactive setup guide](docs/SETUP.md).

A self-hosted personal assistant in Rust. One daemon can host multiple
independent profiles, each with its own model, persona and chat bindings.
Configure it with TOML, a CLI, or a terminal settings menu. No web dashboard is
required.

The current development build includes Slack, Telegram and the WhatsApp test-handset adapter. See the [readiness gates](docs/V0.1.0-READINESS.md) for owner acceptance.
Use a separate test bot and a private test channel.

## Install for a trial

The [trial packages](https://github.com/arkrwn/lauren/releases/latest)
cover macOS and Linux (glibc) on both x86_64 and ARM64. No Rust toolchain
or root access is needed to install a binary. The installer verifies the
archive SHA-256 checksum and defaults to `~/.local/bin`.

```sh
curl -fsSL https://raw.githubusercontent.com/arkrwn/lauren/v0.0.3/install.sh | sh -s -- v0.0.3
```

To review before executing, download the same tagged script to a file and
run `sh install.sh v0.0.3`. Binary checksum verification does not replace
reviewing the installer or trusting the release publisher.

- [Full trial guide](docs/TRIAL.md): configure a custom provider, connect a
  Slack or Telegram test bot, verify thread/DM behavior, and troubleshoot.
- [Build status and handoff](builds.md)
- [Development guide](docs/DEVELOPMENT.md): build, run local tests, and package releases.

## Quick start

To try the development candidate with the setup wizard before a binary is published:

```sh
cargo install --git https://github.com/arkrwn/lauren --branch main --locked --force
lauren setup
```

Install a current stable Rust toolchain, then:

```sh
cargo build --release --locked
./target/release/lauren setup
./target/release/lauren run
```

`lauren profiles` lists the effective profile bindings without showing secrets.
`lauren setup` and `lauren tui` open the same interactive editor.
`lauren edit` remains available for advanced manual administration. Commands accept an optional alternate config path. Config changes
apply on restart. `VISUAL` or `EDITOR`, if set, should be an executable path.

### Providers

Define a provider's endpoint and wire format under `[providers.NAME]`. Select it,
the exact model ID, and a credential reference under
`[profiles.NAME]`. Each profile can choose different credentials for the same
provider. Set `stream_replies = true` under a profile to enable chat previews.
Without the vault, references resolve to environment variables. Do not
put key values in TOML or pass them as CLI arguments.

- `openai_compatible` appends `/chat/completions` to the base URL. OpenRouter's
  base URL is `https://openrouter.ai/api/v1`.
- `anthropic_compatible` appends `/messages` to the base URL and uses the
  Anthropic API version and key headers. Supply the endpoint's API prefix,
  typically ending in `/v1`, not the full method path.

HTTPS is required except for loopback. Only use a trusted endpoint: it receives
the selected credential, persona, and conversation context.

### Streaming CLI

```sh
printf '%s\n' 'Summarize this idea' | lauren ask personal --output text
printf '%s\n' 'Summarize this idea' | lauren ask personal --output jsonl
```

Both provider dialects stream over SSE. JSONL writes one record per event:
`{"type":"delta","text":"..."}`, followed by `{"type":"done"}` on success or
`{"type":"error"}` and a nonzero exit on a stream failure. Diagnostics go to
stderr. CLI turns are stateless. Slack can edit one threaded preview in place; Telegram uses temporary drafts and
sends one completed DM. Existing profiles keep buffered delivery unless
`stream_replies = true`. Failed Slack previews are cleaned up when possible
and ambiguous sends are not blindly retried.

### Encrypted vault

The setup wizard creates an encrypted vault for new credentials. For manual administration only, enable it in a directory accessible only to the daemon account:

```toml
[vault]
path = "secrets.vault"
```

Then add entries using their existing config reference names. The command
prompts without echoing the secret.

```sh
lauren vault set personal LAUREN_PERSONAL_API_KEY
lauren vault set personal LAUREN_SLACK_BOT_TOKEN
lauren vault remove personal UNUSED_KEY
```

When enabled, every configured credential resolves from the vault by profile
and reference. Missing entries do not fall back to environment variables.
The vault uses ChaCha20-Poly1305 with a randomly salted PBKDF2-HMAC-SHA256 key.
Use a strong unique passphrase. For unattended start, set
`LAUREN_VAULT_PASSWORD_FILE` to a file owned by the service account with mode
`0600`, preferably provided by the service manager at runtime. Keep the unlock
file and encrypted backups separate. Restart Lauren after rotating entries.
Secrets are available in the daemon's memory while it runs; the vault does not
protect against a compromised host or configured provider.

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

### WhatsApp

Use a dedicated test handset. Configure it in Ratatui and run
`lauren whatsapp-pair PROFILE` to link it. Lauren holds an allowlisted direct
message for five minutes before invoking the model. A manual handset reply
observed during that window cancels the turn. See the
[test-handset procedure](docs/WHATSAPP.md).

### Sessions, permissions and profile state

Conversation history is bounded and held in memory. Use `/new` to reset the
current session and `/history` to request the preceding session in the same
chat. The [permissions guide](docs/PERMISSIONS.md) covers the action policy,
hooks, and manager-reviewed pins.

The local operator curates [profile memory, knowledge and reviewed answers](docs/PROFILE-STATE.md).
Lookups require an explicit chat command scoped to the profile, actor and
conversation. Voice, STT/TTS and System One are experimental and off by default.

Slack and Telegram record authorized event IDs before dispatch and retain them
for 48 hours. Keep the hidden receipt files in a private settings directory
across restarts. A crash after a receipt is saved can leave a message
unanswered. Send a new message to retry an unanswered turn.

## Versions and license

The initial development baseline is `0.0.1`. Subsequent releases follow
[Semantic Versioning](https://semver.org/); `1.0.0` marks a stable public
interface. Lauren is licensed under [Apache-2.0](LICENSE). Third-party notices are in [ATTRIBUTION.md](ATTRIBUTION.md).
