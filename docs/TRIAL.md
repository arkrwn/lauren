# First run: Slack, Telegram, and a custom provider

Use a **test Slack workspace/channel and a separate Telegram bot**. Do not
reuse a production bot token or commit this setup’s config and credentials.
Never paste a real token into a GitHub issue, CI variable for pull requests,
chat, or a screenshot.

## 1. Install and create a private configuration

Use the binary for your OS/CPU from [GitHub Releases](https://github.com/arkrwn/lauren/releases).
See the README for the one-command installer and source build. The binary has
no web server or installer service. All adapters connect outbound.

```sh
export PATH="$HOME/.local/bin:$PATH"
umask 077
mkdir -p "$HOME/.config/lauren"
cd "$HOME/.config/lauren"
lauren init
lauren version
```

Most users should follow the [local portal setup guide](SETUP.md) and skip manual TOML editing. For advanced manual setup, use `lauren edit`. Run all commands in this directory or
pass a config path explicitly. Keep a separate TOML for experiments.

## 2. Choose the provider

OpenRouter (OpenAI protocol):

```toml
[providers.openrouter]
protocol = "openai_compatible"
base_url = "https://openrouter.ai/api/v1"

[profiles.personal]
provider = "openrouter"
model = "openrouter/free"
api_key_env = "LAUREN_PERSONAL_API_KEY"
soul = "You are Lauren, a friendly and concise personal assistant."
stream_replies = true
```

Replace the model with a model ID currently available to your key. For another
OpenAI-compatible adapter use its trusted API prefix; Lauren appends
`/chat/completions`. For an Anthropic-compatible endpoint set
`protocol = "anthropic_compatible"` and use the documented API prefix; Lauren
appends `/messages`, sends `x-api-key`, and uses `anthropic-version: 2023-06-01`.
The endpoint must support SSE when streaming is enabled. Non-loopback URLs
require HTTPS. A local model endpoint may omit the key reference.

Enable the encrypted vault by adding a top-level table anywhere **between**
complete tables, not as a key inside a profile:

```toml
[vault]
path = "secrets.vault"
```

Then run `lauren vault set personal LAUREN_PERSONAL_API_KEY` and paste the
value at the hidden prompt. Commands that use the vault prompt for its
passphrase when interactive. For `lauren run`, set
`LAUREN_VAULT_PASSWORD_FILE` to a private mode-0600 file outside the repository
or use a service-manager credential. Keep it separate from vault backups.
If you don't enable the vault, use a private local secret environment; don't
place the values in TOML. Vault entries are per profile and vault mode does
not fall back to environment variables.

Before connecting chat, check the provider:

```sh
printf '%s\n' 'Reply with only LAUREN_OK' | lauren ask personal
printf '%s\n' 'Count from one to four' | lauren ask personal --output jsonl
```

Expected: text arrives before the request finishes. JSONL produces one
`delta` record per chunk and one `done` record. On an interrupted stream it
returns nonzero and emits `error` rather than `done`.

## 3. Connect Slack

1. Open [Slack app settings](https://api.slack.com/apps), choose **Create New
   App**, and install into a workspace you control. Use [the example
   manifest](slack-app.example.yaml) if creating from a manifest.
2. In **Socket Mode**, enable Socket Mode. Under **Basic Information → App-Level
   Tokens**, create a token with `connections:write` (starts with `xapp-`).
3. In **OAuth & Permissions**, use bot scopes `chat:write`,
   `app_mentions:read`, and `im:history` for DM events. Install or reinstall
   after any scope change; obtain the bot token (starts with `xoxb-`).
4. In **Event Subscriptions**, subscribe to bot events `app_mention` and
   `message.im`. Invite the bot to the test channel. No public request URL is
   needed with Socket Mode.
5. Copy your member ID from your Slack profile and the channel ID from
   channel details. Use IDs, not display names.

Append to TOML:

```toml
[profiles.personal.slack]
app_token_env = "LAUREN_SLACK_APP_TOKEN"
bot_token_env = "LAUREN_SLACK_BOT_TOKEN"
allowed_users = ["U0123456789"]
allowed_channels = ["C0123456789"]
```

Store both tokens with `lauren vault set personal <REFERENCE>`, or provide
both environment variables if the vault is off. Start Lauren with
`lauren check && lauren run`. In the test Slack channel, send
`@Lauren Reply with SLACK_OK`. It should post **inside the new thread**.
Mention it inside that thread again; it should stay in that thread. A member
or channel not allowlisted should get no reply. A DM does not need a mention.

If no reply appears, check that the app was reinstalled after the last scope
change, that the bot is in the channel, and that the Slack member and channel
IDs match. An app token cannot substitute for a bot token.

## 4. Connect Telegram

1. Open the official [BotFather](https://t.me/BotFather) and run `/newbot`.
   Keep its token private. Use a separate bot so Lauren does not conflict
   with another poller or webhook.
2. For your numeric user ID, forward a message from your own account to a
   private test bot you control or inspect the update locally. One way is the
   following one-off Python command **before launching Lauren**, with no other
   consumer on that test bot:
   
   ```sh
   python3 - <<'PY'
   import getpass, json, urllib.request
   token = getpass.getpass("Test bot token: ")
   try:
       with urllib.request.urlopen(f"https://api.telegram.org/bot{token}/getUpdates", timeout=10) as r:
           response = json.load(r)
       for update in response.get("result", []):
           message = update.get("message", {})
           if message.get("chat", {}).get("type") == "private":
               print(message.get("from", {}).get("id"))
   except Exception:
       raise SystemExit("Could not read test updates; verify token and polling setup.")
   PY
   ```
   
   Send a message to the bot first. If more than one ID appears, use a fresh
   bot rather than guessing. A Telegram @username is not a numeric ID.
3. Configure and store the token:

   ```toml
   [profiles.personal.telegram]
   token_env = "LAUREN_TELEGRAM_BOT_TOKEN"
   allowed_users = [123456789]
   ```
   
   Run `lauren vault set personal LAUREN_TELEGRAM_BOT_TOKEN` or provide the
   referenced environment variable. Restart Lauren to apply settings.
4. DM the bot `Reply with TELEGRAM_OK`. It should send one normal direct
   message, not a quote of the trigger. Try `!new` to reset that conversation.
   Groups are intentionally ignored.

If long polling fails, confirm there is no active webhook or second poller
for the token. Lauren does not delete webhooks or change bot settings.
A preview may not appear if Telegram rejects drafts; the completed answer
should still arrive. Tokens and private message text are not printed in errors.

## 5. Verify the pilot

- CLI: both provider protocols work on the model and key you select.
- Slack: root mention and nested mention stay threaded; a non-allowlisted
  actor gets no response. With streaming enabled, a preview is finalized by
  editing the same message, not sending a second reply.
- Telegram: receive a normal DM. With streaming enabled, a draft may appear
  temporarily; there should still be only one durable final message.
- Restart: repeat on both channels. Recent accepted deliveries are deduplicated
  across restart. Conversation history starts empty after a daemon restart.
- Verify WhatsApp separately on a [dedicated test handset](WHATSAPP.md).
- Use two profiles with different personas and credentials. Submit private
  fixture records to one profile and try to recall them in the other. Run
  through a [manager approval](PERMISSIONS.md) and a
  [reviewed answer promotion and rollback](PROFILE-STATE.md).
- Keep feedback to version, OS/CPU, adapter, time, and redacted errors.

## v0.1.0 owner acceptance run

Use the exact candidate revision and checksum in the build handoff. Start in
a private scratch directory with two profiles, a provider that can count test
requests, separate bot identities and synthetic messages. Record the OS,
architecture, provider request count and exact revision.

1. Run setup from an empty private home. Open the portal, add a provider and enter a model ID,
   save, reopen and rotate the test key. Confirm each profile still calls its
   own model and uses its own persona and rules. Verify `lauren check` and a
   streamed `lauren ask`.
2. Slack: mention the test app at the root and again in its thread. Each reply
   should stay under the same root. Try a denied actor and channel, reconnect
   and check for duplicate replies. Repeat with a second profile.
3. Telegram: send a private DM and confirm one direct reply. Try a denied
   sender, then restart after an accepted update. Use `/new` and `/history`
   and check that another actor or profile cannot retrieve that session.
4. WhatsApp: use the dedicated linked number. Repeat manual takeover while
   Lauren is running and while it is stopped. After restart, record zero
   provider calls for those turns. Let a fresh message wait five minutes, then
   verify an immediate follow-up during the active window and a new wait
   after expiry. Use the handset procedure to check bot echoes and reconnect.
5. Review a word-count request from a different manager. Confirm the same
   approval ID fails on reuse and that its scope and arguments appear in the
   audit. Exercise explicit memory and knowledge recall, a backup restore,
   and promotion and rollback of an approved synthetic answer.
