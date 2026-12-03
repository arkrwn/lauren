# Setup and configuration

Lauren keeps settings in TOML and stores secrets separately. No chat account is
needed to try a terminal conversation.

## First login

1. Run `lauren setup`, then open the private URL it prints. The default port is
   **35148** at **https://127.0.0.1:35148**. The secret part after the hash grants local admin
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

## HTTPS certificate

Lauren only serves HTTPS on loopback. If you do not supply a PEM certificate
and key, it creates and reuses a 90-day self-signed certificate for
`127.0.0.1`. It lives in `portal-tls/` beside the config; the directory and
private key are not accessible to other users. Do not commit that directory
or share the private key. The printed URL still needs a private admin token.

```shell
lauren bootstrap
lauren portal --init-cert
lauren portal
```

The first two commands let you confirm the certificate location and SHA-256
fingerprint without starting the listener. A normal browser warns about
a self-signed certificate. For local testing, trust only the exact
certificate after verifying its fingerprint, or use a certificate from
your own local CA. Do not disable certificate verification globally.

```shell
lauren portal --cert ./local-cert.pem --key ./local-key.pem
```

The PEM certificate must include the loopback IP as a subject alternative
name; the key must be a private regular file (mode `0600` or stricter).
Supply any necessary certificate chain in the cert file. To rotate a
generated certificate, stop the portal, move the old private
`portal-tls/` directory aside, and run `lauren portal --init-cert` again.
Reissue trust only for the replacement certificate.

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
