# Setup and configuration

Lauren keeps settings in TOML and stores secrets separately. No chat account is
needed to try a terminal conversation.

## First login

1. Run `lauren setup`, then open the private URL it prints. The default port is
   **35148** on **127.0.0.1**. The secret part after the hash grants local admin
   access for this portal process. Do not share the URL or forward the port.
2. Select **personal**. Set a provider and model under **Model**. For a custom
   API use **Add a custom provider** and select OpenAI-compatible or
   Anthropic-compatible. Enter the model ID, use a new key reference when switching providers, and save.
3. Use **Vault** to set the API key. Enter and confirm a new passphrase on first use.
   Existing environment references must be present for automatic vault migration;
   remove unused references or start before configuring additional profiles.
4. Open a new terminal and run `lauren chat personal`. Use `/model` to inspect the
   configured route, `/reset` to clear just the session, and `/quit` to leave.

Run `lauren portal` later to manage settings, or close it with Ctrl+C. The
portal never starts the messaging gateway and cannot execute agent tools.

## Channels

Set the channel's allowlist and enable it in **Channels**. Save the profile,
then add any token in **Vault**. Slack uses app and bot tokens; Telegram uses a
bot token. For WhatsApp, save the linked handset and at least one different
allowed contact, then use **Show linking QR** with the phone's Linked Devices
screen. If another gateway is using the same handset, stop it first.
The CLI can link by phone number and a pairing code:
`lauren whatsapp-pair personal`. Use dedicated test accounts.

Start messaging with `lauren run`. Changes are read on startup, so stop and
restart the gateway after updating it. An unattended service can use a private
`LAUREN_VAULT_PASSWORD_FILE`; terminal use can prompt for the passphrase. To create a new unlock file without overwriting an existing one, use `lauren config unlock-file PATH`. See
[release setup](RELEASING.md) and [WhatsApp acceptance](WHATSAPP.md).

## Files and CLI

```shell
lauren bootstrap
lauren profiles
lauren check
lauren config set personal --model openrouter/free
lauren edit
lauren doctor
lauren portal --config ./lauren.toml
lauren run --config ./lauren.toml
lauren config --help
```

Read path: `$LAUREN_HOME/lauren.toml` or `~/.lauren/lauren.toml`. A
project-local `lauren.toml` is a compatibility fallback before home
initialization. Use `--config PATH` to select an explicit project. Manual edits
take effect when the profile is reloaded in the portal. A stale portal form
cannot overwrite a file changed since the form loaded.

`SOUL.md`, `RULES.md`, memory, knowledge and skills live under the profile.
The portal edits persona **paths**, not their contents. Fine-grained grants,
MCP definitions, fallback routes, and reviewer roles are managed in TOML.
