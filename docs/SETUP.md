# Setup and operations

Lauren keeps settings in TOML and stores secrets separately. No chat account is
needed to try a terminal conversation.

## Install and find the executable

Linux x86-64 is the primary target. Start with the [Linux prerequisites](../README.md#quick-start-linux) or [macOS instructions](../README.md#macos).

```sh
cargo install --git https://github.com/arkrwn/lauren --branch main --locked
"${CARGO_HOME:-$HOME/.cargo}/bin/lauren" --version
"${CARGO_HOME:-$HOME/.cargo}/bin/lauren" setup
```

For a candidate that has not been released, put the candidate archive and its
`SHA256SUMS` side by side in a trusted local directory. From this checkout:

```sh
LAUREN_RELEASE_DIR=/absolute/path/to/candidate sh install.sh v0.0.4
"$HOME/.local/bin/lauren" setup
```

The installer checks the candidate archive against the supplied checksum before
running it. A checksum does not authenticate an untrusted download by itself.

If the install completes but the shell says `lauren: command not found`, do
not reinstall or install a similarly named OS package. Use the full path
above or run `export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"` in your current
shell. For future Bash sessions put that export in `~/.bashrc`; for interactive
Zsh use `~/.zshrc`. If you selected `cargo install --root DIR` or set
`CARGO_INSTALL_ROOT`, use that directory's `bin/` instead.

## First login

1. Run `lauren setup`, then open the private owner-claim URL it prints. Create the owner password and set up an authenticator in the browser before opening the model wizard. See [Account setup and groups](TEAM-ACCOUNTS.md). The default port is
   **35148** at **https://127.0.0.1:35148**. The secret part after the hash authorizes first-owner registration.
   Do not share the URL or forward the port.
2. On a fresh install, Lauren opens the setup guide for **personal**. On an
   existing install, use **Overview → Get started** to reopen it. Choose
   a provider, pick a model or enter its ID, and add its API key if needed.
   **Find models** sends the entered key only to the displayed provider's
   catalog endpoint. It doesn't save the key or run inference.
3. Verify the endpoint before adding a key. To use a custom API, go to
   **Model → Add a custom provider**, enter its base URL and protocol, then
   return to the guide. When saving a new key, set or unlock your vault.
   Turning on the vault migrates configured environment credentials; missing
   ones stay unconfigured. The first reply confirms the selected route works.
4. **Save and open chat** opens the web conversation. No Slack, Telegram,
   WhatsApp, or gateway setup is required. For terminal chat, run
   `lauren chat personal` and use `/help`, `/model`, or `/quit`.

For the default local team-account workspace, run `lauren setup` again to
reopen the same configuration and accounts. Close it with Ctrl+C. Plain
`lauren portal` without account flags is the separate legacy bearer mode.
Starting the portal does not start the gateway or grant agent tools.

## HTTPS certificate

Lauren only serves HTTPS on loopback. If you do not supply a PEM certificate
and key, it creates and reuses a 90-day self-signed certificate for
`127.0.0.1`. It lives in `portal-tls/` beside the config; the directory and
private key are not accessible to other users. Do not commit that directory
or share the private key. Use the private claim link on the first account-enabled run and your owner
login thereafter. A loopback bearer-mode run prints a private admin URL instead.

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

## Chat workspace and browser history

The prompt stays in the center of the chat column and grows while you type.
Type `/` for local command suggestions. **Bot details** opens the profile photo,
model state, channel setup links, and recent assistant and task activity. Channel
badges show saved configuration, not live gateway health. Optional profile
photos are kept in the current browser and are not uploaded or synced.

The portal does not sync chats to the server by default. A limited,
unencrypted copy survives reload in the current browser tab. Owners can opt
into [server sync for a particular conversation](CHAT-SYNC.md). To disable this,
open **Settings → Data Control** and turn on **Temporary mode for this profile**. **Delete chat** removes only the selected conversation and its
retained copy after confirmation. It does not erase profile memory or messages
already delivered to a provider or channel.

In **Settings → Data Control**, **Encrypted chat backup** saves a manual snapshot of up to six
non-empty conversations, with up to twelve completed turns each. It requires a
separate passphrase of at least 16 characters (no recovery). The browser saves
only ciphertext, never the passphrase, and sends neither to Lauren's server.
Restore uses the same browser origin, profile, model route and passphrase.
It restores into the active tab, replacing existing chats only after
confirmation. Restoration turns off unencrypted tab retention for that profile.
Delete the archive separately if you no longer want that copy. **Export encrypted backup** creates a
separately encrypted file from the saved snapshot. Keep the file and its
passphrase somewhere safe. To move it to another browser or installation,
select the same profile name and model route, choose the backup file, enter
the original passphrase, and select **Import encrypted backup**. It saves a
new encrypted local archive; **Restore archive** separately opens the chats.
Neither the backup file nor its passphrase is uploaded. To replace an archive
protected by a different passphrase, export or remove that archive first.

In **Tasks → Runs**, the profile that started a task can use **Stop
task** while it is running. Lauren stops waiting locally and discards any
late result. A provider that already received the request may still finish
or bill for it.

## Channels

For Slack and Telegram, set the allowlist in **Channel settings** under
**Channels**. Enable the channel, save the profile, then add credentials in
**Vault**. Slack uses app and bot tokens; Telegram uses a bot token. For WhatsApp, open **Channels → WhatsApp**, enter the handset
number with its country code, and select **Show linking QR**. Scan from
WhatsApp's **Linked devices** screen. You do not need to enable the channel,
save the profile, or choose contacts before scanning. Once pairing succeeds,
Lauren remembers the local link even if you refresh or keep replies paused.
For replies, open **Channel settings**, add at least one different allowed
contact, explicitly enable replies, save the profile, and start or restart
the gateway. The linked handset itself cannot be an allowed sender. Lauren
queues the first reply immediately once the gateway is ready. A manual handset
reply cancels pending bot work before it is sent. A locally linked device does
not prove the gateway is online. If
another gateway is using the same handset, stop that gateway first.

**Channel settings → Reply mode** controls WhatsApp replies. Bot mode starts
immediately. Owner-first waits only for the number of seconds you set. Hybrid
is immediate unless you select the existing System One decision check; when
that check declines a turn, Lauren does not reply. The existing profile-level
System One guard still applies when you enable it. Temporary handoff works
with any mode: a manual reply cancels pending work and pauses bot replies to
that contact for the configured duration. Replies during the pause are not
queued for later. All modes require an explicitly allowed direct contact.
For Slack, create an app from the [example manifest](../examples/slack-app.yaml),
enable Socket Mode, generate an app token with `connections:write`, then install
the app to the test workspace to get a bot token. Invite it into each allowed
channel. It replies to the root Slack thread and doesn't turn a channel into a
private conversation. For Telegram, create a separate bot with BotFather and
allowlist exact numeric test user IDs. Use private bot chats; Telegram replies
are direct.

See [channel onboarding](CHANNEL-ONBOARDING.md) for the connection and access
model, including the planned one-click Slack and Telegram flows.

The CLI can link WhatsApp by phone number and a pairing code:
`lauren whatsapp-pair personal`. Use dedicated test accounts.

After WhatsApp is enabled, open **Chat → Bot details → WhatsApp sessions**
to see up to five recent or still-open sessions for currently approved contacts.
Only the last four digits, queue state, and time are shown. A bot reply attempt
does not prove delivery. Chat does not import WhatsApp messages or add new
WhatsApp history retention; the view reads metadata from the existing
gateway queue (up to 48 hours).

Start messaging with `lauren run`. Only profiles with a channel enabled start
a gateway, so draft and terminal-only profiles do not block it. Changes are read on startup, so stop and
restart the gateway after updating it. An unattended service can use a private
`LAUREN_VAULT_PASSWORD_FILE`; terminal use can prompt for the passphrase. To create a new unlock file without overwriting an existing one, use `lauren config unlock-file PATH`. See
[dedicated-account acceptance](DEVELOPMENT.md#owner-acceptance).

If setup stopped after creating `secrets.vault` but before saving its TOML
reference, verify that the file belongs to this installation and run
`lauren config vault-recover`. The command requires the existing passphrase;
it keeps existing vault entries. Vault and unattended unlock files must be
private, regular files owned by the Lauren process's account. Do not use a
symlink or a shared/writable credential directory.

## Chat provider access

`/` opens the command list, with keyboard and touch selection. `/model` fetches
the saved provider's catalog automatically and offers a searchable picker.
For the standard OpenRouter route it uses the public catalog without a key;
account filters may differ. If a private catalog cannot be read, the picker
still lists the profile's saved models and labels that limited list. Listing
models does not grant access to send a message or read account billing.
The provider selector includes every configured route, including custom
OpenAI-compatible and Anthropic-compatible endpoints. Browsing a different
provider never reuses the current provider's key. Lauren can discover its
catalog with a credential already bound to a fallback on that same provider,
or use a supported public or local catalog. If it needs a new credential,
set up the route in Model settings. Picking a different provider's model
opens a draft there and leaves the previous key reference blank.
Picking a model saves it for this profile without sending a message or
clearing the conversation. If that model is already a fallback on the same
provider, confirm the swap to move the old primary into its slot. Provider
credential references stay in their original slots. Configure or change the provider itself in Model
settings. `/usage` shows provider-reported tokens in the current tab and the
saved profile's last seven days. It separately fetches OpenRouter key usage
or DeepSeek account balance from the saved official route when available.
These figures are not interchangeable; unsupported routes report no balance
rather than estimating one.

Chat and Live Mode never ask for or send a Vault passphrase. Set up a
provider under **Settings → Configurations → Model**. On a trusted host
configured for persistent provider access, saving a provider key enables
server-side chat use automatically. For a key already saved before that was
enabled, use **Reconnect saved key** once in Model settings. Your drafts
stay intact. Previewing or editing credentials in Vault still requires
independent verification.

A trusted operator can set `LAUREN_VAULT_PASSWORD_FILE`, or configure
`LAUREN_PORTAL_UNLOCK_DIR` as a dedicated 0700 directory outside the settings
tree, owned by the Lauren service. Use one directory per installation.
Model setup or a verified reconnect stores a 0600 unlock file there so
provider access persists across restarts. Treat this as a host secret;
exclude the directory from backups. Vault’s Server credential policy
can revoke the saved unlock. This does not enable tasks, schedules, gateways
or channels. Never send a Vault passphrase in chat.

### Official provider catalog

Open **Settings → Model → Open model setup wizard**. The official presets are grouped
by subscription, account billing, API key/token, and local. Each preset links to its
provider's setup docs. Choose **Find models** to fetch the catalog where supported,
or enter a model ID from the provider's console. Custom endpoints are separate.

- **OpenCode Go:** enter an API key for an eligible workspace. Lauren discovers
  chat models at the official public Go endpoint and sends a stable opaque session
  ID with interactive web Chat turns. `/usage` shows the 5-hour, weekly and monthly
  allowances reported by OpenCode. [Turn off Extra Usage](https://opencode.ai/docs/console/go/#usage-beyond-limits)
  in OpenCode if you don't want it to charge your Console balance after quota.
  The separate **OpenCode Console** preset spends workspace credits and only
  lists paid text chat models supported by third-party clients.
- **Kimi Code:** use a Kimi Code membership key for personal interactive coding.
  The model list is from [Kimi's documentation](https://www.kimi.com/code/docs/en/);
  your plan determines which entries are enabled. This preset cannot run in
  Tasks, channel bots or fallback routes. The metered **Kimi Platform** preset is separate.
- **Synthetic:** uses the official Synthetic API; account settings and model choice
  determine subscription or metered billing. Check [Synthetic's setup guide](https://dev.synthetic.new/docs/api/getting-started).

Provider keys are never imported from another app. A catalog and an eligible
account are different: some providers do not publish a model-list endpoint, and
models can be gated by account, plan or region. An API preset is not a subscription
connection. For example, Google Gemini API and Anthropic Console use their own billing.

### MiniMax subscription for personal chat

Under **Settings → Models**, use the model setup flow and select **MiniMax (subscription)**.
Paste your [MiniMax subscription key](https://platform.minimax.io/console/plan) in Lauren's Vault, not a standard API key.
You can fetch the official model catalog or enter a model included in your plan.
The preset uses MiniMax's official global endpoint; Lauren won't fall back to another provider when this route is primary.
MiniMax may use any existing MiniMax credit packs after quota; check the [plan usage page](https://platform.minimax.io/console/usage).
This option is for personal use, not sharing a subscription account among users.

### Personal ChatGPT plan preview (local CLI)

This separate preview uses [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source)
to list the current account's models and stream a text-only response.
It does not access ChatGPT conversation history, use the API-key billing route, or
automatically buy credits. Your plan and workspace settings control availability.

Run the shell and browser on the same machine:

```sh
install -d -m 700 "$HOME/.lauren-chatgpt-plan"
lauren chatgpt-plan connect "$HOME/.lauren-chatgpt-plan"
lauren chatgpt-plan models "$HOME/.lauren-chatgpt-plan"
printf '%s\n' 'Say hello.' | lauren chatgpt-plan ask "$HOME/.lauren-chatgpt-plan" MODEL_ID
```

Only the local terminal displays the official one-time sign-in link. Don't share
it or the private session file. Access expires in at most one hour in this
preview; rerun `connect` to sign in again. `disconnect` removes the local
session. Revoke the connection on the account side in ChatGPT settings if
needed. Use a separate private directory for a different account or workspace.
Not a web-portal, gateway, channel, task, or Live Mode provider yet. Don't import
another application's cookies, session, or credentials; don't host its
loopback callback or put the preview's private directory in backups.

## Settings and appearance

Open **Settings** from the dock to see its dialog without leaving Chat or
other workspace pages. Close it with **Close settings** or Escape.
**Configurations** contains Model, Persona, Vault, and Memory & knowledge.
**Operations** contains Channels, Gateway, Webhook, Voice, and Tools & handoff.
Older direct links to individual settings still open the corresponding section.

Under **Appearance**, choose a theme and font, or type the name of an
installed font, and set the reading size to Small, Normal, Medium, Large, or X-Large.
Appearance follows the current browser; it does not affect other users or
devices. Lauren does not download font files. If the custom font is not
available on your device, the portal uses the system font.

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
The portal edits persona **paths**, not their contents. Fine-grained grants
and reviewer roles are managed in TOML. Use **Fallback models**
in the portal to set up to five ordered routes with their own credential references.
Save the route first, then choose it in **Vault → Credential** to save its actual key.

## Connect an MCP server

1. As the workspace owner, select the profile that should use the server.
2. Open **Settings → Operations → MCP servers → Add MCP server**.
3. Enter a server ID, the HTTPS Streamable HTTP endpoint, and a comma-separated
   allowlist of exact tool names. Use **None**, **Bearer API key or token**,
   or **API key in a named header**, as required by your server. Add other
   custom headers only if the MCP server requires them.
4. If you enter a credential, verify with your Vault passphrase. If no Vault
   exists yet, choose and confirm a passphrase. The portal writes credential
   values to Vault and stores references in the profile configuration. It does
   not show unmasked values or run a tool on save. Use only endpoints you trust;
   credentials are sent to that configured endpoint.
5. Select **Test connection** to check the server handshake without running
   a tool. Enter the Vault passphrase if the saved connection uses Vault
   credentials. Restart an already running gateway to load the new configuration.
   Keep the allowed-tool list minimal and review tool calls before approving them.

For a server with supported OAuth authorization over HTTPS, choose
**OAuth (advanced, pre-registered client)**. Register the exact callback shown
in the form with the authorization server. Enter the public client ID, protected
resource metadata URL, issuer, authorization and token endpoints, and scopes
if required. Select **Continue to authorize** and review the provider's consent
screen in the same browser tab. This uses authorization code with PKCE.
Do not enter client secrets or API keys in the OAuth fields. Use a public
HTTPS Lauren origin and an issuer that supports PKCE S256 with a
resource-bound bearer token and explicit expiry. Confirm your Vault
passphrase on return; Lauren stores the grant encrypted and rejects it if
expired or attached to a different endpoint. To reconnect, repeat the same
server ID, endpoint, and allowlist. Automatic token refresh, confidential
clients and dynamic client registration are not supported. Configure the
HTTPS proxy not to log query strings on the OAuth callback route.

Use **Legacy HTTP + SSE** only if the server implements the older MCP
protocol (2024-11-05). Lauren requires its session POST endpoint to remain on
the same HTTPS origin. Streamable HTTP can also return SSE-framed responses;
that isn't the legacy transport. Keep credentials out of server URLs.

### Local stdio MCP (host operators)

Only an operator with access to the Lauren host and configuration can add a
stdio server. On the server, edit your profile's TOML, then restart the gateway:

```toml
[profiles.personal.mcp.local_catalog]
tools = ["list_items"]

[profiles.personal.mcp.local_catalog.stdio]
program = "/opt/mcp/bin/catalog"
args = ["--stdio"]

[profiles.personal.mcp.local_catalog.stdio.env]
CATALOG_API_KEY = "CATALOG_API_KEY_REF"
```

Install and verify the absolute executable separately. Lauren does not invoke
a shell implicitly, does not inherit environment variables, and supplies only
the explicitly mapped credentials. Do not put secrets in arguments. Local
servers run with the Lauren service's OS permissions, not inside a sandbox.
Use only trusted executables or a separately isolated service. The browser lists
local servers but cannot create or start them. All tool requests still require
the same reviewed MCP invocation and allowlist.

## Local dashboard

The sidebar separates Workspace, Configuration, and Operations. Start at
**Overview** for a profile summary and setup checklist. On narrow screens,
use **Navigation** to open the page menu. Channels are separate views for
Telegram, Slack, and WhatsApp; **Save profile** saves the displayed profile.

- **Chat:** pick a bot and conversation in the left rail. No messaging platform
  is needed. The selected route uses the profile's provider and fallbacks.
  Replies stream when the provider supports it. Completed replies format
  common Markdown (headings, lists, quotes, code, bold, and HTTPS links).
  Raw HTML and embedded assets never render. Copying a reply keeps its source
  text. **Edit in new chat** copies the turns before that message into a
  separate chat, without sending anything yet. The original stays unchanged.
  Use **Stop reply** to cancel
  locally; this does not undo a request already received by the provider.
  Chats are temporary and profile-separated. For optional reload recovery in
  the same tab, **Keep chats in this browser tab after reload** stores a bounded,
  unencrypted copy in browser session storage. It stores no keys or vault
  passphrase. Turn it off to clear the stored copy. A changed model route
  clears the old state. Use `/help`, `/model`, `/new`, `/activity`, or `/usage`;
  usage shows completed turns and any input/output token counts returned
  by the model for completed browser chat replies in the current tab.
  No token counts are inferred; failed or aborted requests, missing
  reports, and other channels are not included. This is not a bill.
- **Tasks:** open **Tasks** from Workspace or type `/activity` in Chat.
  Start a text-only worker or consult a mutually allowed profile. Recent runs
  are visible only to the initiating or receiving profile and clear when the
  portal exits. Only the initiating profile can stop a running task. This
  discards its result locally, not work the provider has already received.
  Reviewed channel handoffs remain under **Chat → Handoffs**.
  **Schedule once** runs one text-only task up to seven days ahead in the
  browser’s local time zone. Unless explicitly kept, a schedule is held in
  memory and lost when the portal exits. Tasks do not retry a missed run
  or send a message to any channel. For a vault-backed route the running portal must have
  `LAUREN_VAULT_PASSWORD_FILE` pointing to the operator's private unlock file
  (permissions `0600` on Unix); no password is accepted by the scheduling
  form. Schedule again after editing the configuration: pending tasks use the
  confirmed configuration revision or fail closed. A profile with an
  external decision hook enabled cannot be scheduled.
  To keep pending tasks after a restart, start the portal with
  `LAUREN_DURABLE_SCHEDULES=1` and a private `LAUREN_VAULT_PASSWORD_FILE`,
  then check **Keep this schedule after portal restart**. The encrypted
  queue is separate from chat and credentials, and only one portal may
  run it per configuration. A pending task is consumed before dispatch;
  if the portal stops mid-run or restarts after the scheduled time,
  that task is not replayed. **Schedule recurring plan** uses the same
  encrypted queue for two to four runs. Choose a first run at least a
  minute ahead. Intervals are fixed at 24 hours or seven days, so the
  local display can shift on a daylight-saving change. Cancel one pending
  occurrence or use **Cancel future repeats** for the entire remaining
  plan. Neither action reverses a provider request already underway.
- **Prepared:** review completed worker, consultation, and scheduled-task
  results as drafts under the initiating profile. Copy, mark as reviewed,
  dismiss, or return a draft for review. These actions do not publish,
  send, or approve a tool. Drafts and review state are kept only for the
  current portal process. Consulted profiles see their activity in
  Tasks, not the originating profile’s Prepared queue.
- **Skills:** in **Tools & handoff**, save text instructions under a skill name.
  New skills are disabled. Enable only instructions you trust: active skills
  are included in model requests for that profile, not installed as code or
  granted tools. File-backed skills can be toggled in the portal; edit their
  content on disk. Restart a running messaging gateway after skill changes.
- **Voice:** in **Voice**, enter an OpenAI-compatible speech endpoint,
  transcription model, speech model, and voice. For a remote service, set a
  speech key reference and save its secret in **Vault → Speech API key**.
  To start a voice conversation, open **Chat → Live Mode (Experimental)**,
  unlock if needed, and allow browser microphone access. The browser detects
  speech locally and sends each utterance to the configured speech provider,
  then reads the model's reply aloud. Start and stop are explicit. Speak
  louder to interrupt playback, or use **Interrupt**. Background noise and
  speakers can affect detection; a headset helps. Live Mode sends both audio
  and reply text to the speech service and is not a full-duplex provider API.
  It intentionally does not enable external tools or chat memory context.
- **Activity & handoffs:** run a single text-only worker or explicitly share
  one task with a mutually allowed profile. Neither includes saved chat or
  references or grants tools. Jobs and their results stay in portal memory.
  Reviewed remote handoffs are shown as metadata only; approval and delivery
  stay in the existing manager-reviewed channel workflow.
- **Vault:** verify referenced credentials for the active profile. The
  dashboard returns presence status, not secret values or secret suffixes.
  Provider presets fill endpoints only; they do not validate credentials.
  Configure **System One** under Tools & handoff and save its token in Vault.
- **Memory & knowledge:** add private work, daily, or long-term notes and
  versioned knowledge. Reuse a knowledge key to save a new version. The panel
  shows local-owner records, not private remote channel records. Search by
  text or knowledge key, filter by type, and browse ten records per page.
- **Gateway:** start, stop, or restart only the child launched by this
  dashboard. Starting it opens the configured chat connections across all
  profiles using the last saved settings. Link WhatsApp and save any required
  tokens first. **Start** and **Restart** ask for the Vault passphrase only if
  the gateway cannot already access it; **Refresh status** and **Stop** never
  ask. Remembering Chat access alone does not authorize the gateway. A running
  status means the gateway initialized, not that live delivery is confirmed.
  The dashboard never takes over a separately started gateway.

If the ChatGPT in-app browser shows a black page for a self-signed certificate,
open the private URL in a normal browser on the same computer. Verify the
certificate fingerprint against the one printed by `lauren portal --init-cert`
before accepting the local exception. Do not disable browser-wide TLS checks.

## Memory and audio

`lauren chat` uses matching excerpts from that profile's local Markdown
knowledge and memory directories. Symlinks and files writable by group or
others are ignored. Use `--no-context` to send none. In
terminal chat, `/remember TEXT` saves an explicit note, and `/reset` starts
a fresh session without deleting notes. Remote channels don't inherit
the terminal's local-owner notes.

`lauren state PROFILE [--config PATH] COMMAND` manages conversation-scoped
work, daily, and curated memories, versioned knowledge and reviewed answers.
See [state and approvals](ARCHITECTURE.md#state-and-approvals). The command does
not need model access.

Experimental speech is opt-in, separate from text generation. Configure
`[profiles.personal.speech]` with an OpenAI-compatible audio base URL, STT
model, TTS model, voice and optional key reference. Commands:

```sh
lauren voice personal transcribe recording.wav
printf '%s\n' 'Hello' | lauren voice personal speak greeting.wav
lauren voice personal talk recording.wav reply.wav
lauren voice personal live
```

`live` needs SoX's `rec` and `play`. Enter records a five-second clip and
plays the response before the next turn; `q` quits. This is not a continuous
call. Chat cannot start audio capture. Verify microphone permissions and
playback with test input before relying on it.

## Recovery

Use `lauren doctor` for local checks; stop Lauren first for a consistent view
of channel receipts and pairing state. Use `lauren backup CONFIG DIRECTORY`
to snapshot an idle instance and `lauren restore SNAPSHOT DIRECTORY` to restore
to a new private directory. Review restored profile paths before restarting.
The snapshot includes the referenced persona, rules, and skill files.
For the usual `lauren.toml` layout it also creates the standard profile
folders and includes their scoped Markdown references. It is a private
backup, not an encrypted archive: WhatsApp linked-device state and pending
text may be included. Do not send or commit it as an ordinary file.

Portal automatic memory, knowledge indexes, jobs, handoffs, and webhook
port/replay databases are not restored by this command. Managed webhook
signing keys are excluded. Rotate the webhook key after a disaster restore
instead of reusing an older key with a fresh replay database. Keep vault
unlock material outside all backed-up profile/state paths; the CLI only
recognizes an unlock file named by the invoking environment. Keep separate
protected offline copies of the encrypted vault, unlock material, and
previous binary. Keep the Lauren executable in a trusted install directory
that is not writable by untrusted users. Restart the portal after upgrading
the binary; its Linux children use the image already running in the portal.

### Browser access through a verified proxy

The default local setup binds to HTTPS loopback. For a browser-facing
deployment, configure an identity-aware connector and use a launcher of this
form with the [remote team account flags](TEAM-ACCOUNTS.md#verified-access-reverse-proxy):

```bash
lauren setup --access-socket /absolute/private-dir/lauren.sock \
  --access-origin https://bot.example.com --cert origin.pem --key origin-key.pem \
  --team-accounts --owner-accounts /absolute/private-accounts-dir \
  --owner-totp-key /absolute/private-accounts-dir/owner-totp-key \
  --owner-bootstrap-key /absolute/private-accounts-dir/owner-setup-code
```

The bootstrap key is for first enrollment. Provision it and the long-lived
TOTP key as described in the [account guide](TEAM-ACCOUNTS.md) and the private
file setup below. An existing launcher without team flags is not converted
automatically.
The socket directory must already exist, be owned by the Lauren service user, and
have mode 0700. The socket has mode 0600; only root or the service UID is accepted.
Do not proxy this socket from an unauthenticated route or place it in a shared
runtime directory. Configure the connector to validate the access JWT, including
its application audience, on every request and forward its assertion and the
public Host/Origin unchanged. By default Lauren checks the presence/shape of that
assertion and delegates signature verification to the trusted connector. There is no public
TCP listener in this mode; the local HTTPS and browser bearer defaults are
unchanged otherwise. Use an ephemeral private runtime directory in your service
manager so the socket file is cleaned up even after an unclean termination.

The connector must verify the origin's certificate and hostname. A Cloudflare
Origin CA certificate authenticates this origin hop; visitors still receive the
edge's public certificate. Authentication via the connector survives a Lauren
restart as long as the identity-provider session is valid. Local tab chat
history and temporary Vault access are separate from the Access session.

To have Lauren verify the Access JWT itself as well, add the team domain and
the application's Audience (AUD) tag from the Access application overview:

```bash
  --access-team example.cloudflareaccess.com \
  --access-aud 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
```

Both flags are required together and apply only to the Access socket, not to
`--native-auth-proxy`. Lauren then rejects every request whose
`Cf-Access-Jwt-Assertion` is not an RS256 token signed by a current team key,
issued by `https://<team domain>`, addressed to that AUD tag and inside its
`exp`/`nbf` window (60 seconds of clock leeway). Keys come from
`https://<team domain>/cdn-cgi/access/certs` over direct HTTPS without
redirects. Startup fails if they cannot be loaded, so the service needs
outbound HTTPS to that host. Keys refresh hourly and when a token names an
unknown key, at most once every 30 seconds; a failed refresh keeps the
previous keys and an unknown key is still rejected. Keep the clock synchronized.

## Optional owner sign-in

This section covers the older single-owner mode and private key provisioning.
Use [team accounts](TEAM-ACCOUNTS.md) for fresh owner and invited member setup.
Legacy deployments can add their own single-owner username/password gate. Keep the existing HTTPS
loopback or verified Cloudflare Access boundary. This is a single owner for
the whole workspace, **not** self-service multi-user registration or tenant
isolation. Do not publish the login form outside the existing network or
Access policy: the three-attempt lockout deliberately disables the account
until local recovery.

### Clean install or an existing portal

On a clean install, the normal welcome wizard offers **Sign-in & security**.
In an existing workspace, open **Settings → Account**. Both paths explain the
current access mode and show the host-side enrollment steps. **Choose a model**
and Vault setup never create a portal owner or change its access policy.

1. As the Lauren service user, create a new canonical owner-only directory
   (mode 0700) outside the settings and backup tree. Run this once and do not
   replace existing key files:

   ```sh
   owner="$HOME/.config/lauren-owner"
   (
     umask 077
     mkdir -p -- "$(dirname -- "$owner")"
     mkdir -m 700 -- "$owner" &&
       openssl rand -hex 32 > "$owner/owner-setup-code" &&
       openssl rand -hex 32 > "$owner/owner-totp-key"
   )
   ```

   The first file is a one-time enrollment code. The second is the separate
   long-lived key for encrypting authenticator seeds; keep it private and
   retain it separately from profile backups. Do not reuse the code or the
   Vault passphrase, put secrets in command arguments, or send either file
   through chat.
2. Append these options to the existing portal command. Keep the same
   local HTTPS or verified Cloudflare Access socket, origin and TLS options:

   ```sh
   --owner-accounts "$owner" \
   --owner-bootstrap-key "$owner/owner-setup-code" \
   --owner-totp-key "$owner/owner-totp-key"
   ```

   Enabling owner accounts requires owner registration or sign-in immediately
   after the service restarts. For an existing live portal, keep a copy of the
   prior service configuration and plan a short enrollment window rather than
   changing server authentication from an active browser session.
3. Restart the portal, then open its usual address on the same trusted origin.
   If there is no owner, the portal opens the registration form (also reachable
   at /register). Paste the private setup code,
   choose a username and confirm a password. The registration form creates
   exactly one owner and opens **Settings → Account**. You can continue to
   model setup afterward; configuring a model is not required for enrollment.
4. Verify you can sign in as the owner (including a separate browser window)
   before removing the bootstrap argument and its code file. Restart with
   `--owner-accounts` and any configured long-lived keys still present. The
   server refuses to start an empty owner database without the bootstrap key;
   keep access to the service host and a copy of the pre-change service
   configuration. If a restart or enrollment fails, restore the prior
   launcher configuration instead of changing the outer Access rules.
   Sessions last up to eight hours; logout revokes the current session.

Without `--owner-accounts`, existing localhost or Access-only authorization is
unchanged. An Account page in this mode shows instructions, not an open signup
form or a browser control that changes the service's authentication policy.

Passwords are salted and hashed, never stored as decryptable passwords.
Three consecutive unsuccessful passwords for the owner disable the account
and invalidate all sessions. Stop the portal and update the private
`owners.sqlite3` database as the service owner, then restart:

```sql
UPDATE owner SET enabled=1, failed_attempts=0 WHERE id=1;
```

No browser route can unlock a disabled account. The next sign-in issues
a new session; older sessions do not resume. Preserve the owner DB separately
from profile backups, and do not publish the database.

### Vault, manual tasks, and usage

Portal authentication gives access to the workspace, not permission to
inspect or edit credential values. **Vault → Check credential status**
opens only a short masked preview, never the full saved value. Edits require
the current Vault passphrase. Environment-managed credentials cannot be
changed in the browser. Vault credential data remains in the existing
authenticated encrypted Vault format, not in the owner SQLite database.

To run a Vault-backed manual Task without typing a passphrase in Tasks,
configure an operator-managed `LAUREN_VAULT_PASSWORD_FILE`, or enable
**Also allow Run Task on this server** in Vault using the existing private
`LAUREN_PORTAL_UNLOCK_DIR`. The latter is a separate explicit permission
from Remember for Chat. It creates a mode-0600 host-local unlock file outside
profile backups, affects all profiles that use this Vault, and can be revoked
from Vault. It does not grant any peer access or enable scheduling. Consults
still require both participating profiles to approve each other. Do not
reuse the login password as your Vault passphrase.

Overview's seven-day figures cover this profile's successful portal model
replies since upgrade. Reports contain only daily aggregates, not chat
text, prompts or credentials. Providers do not always return token usage;
counts shown are reported totals, not billing. Task state counts are for
recent jobs in the current portal process.

### Owner password, authenticator and passkey

Use **Settings → Account** after registering the single portal owner. A
password change requires the current password and, when enrolled, a fresh
authenticator code. Changing the password or enrolled factors revokes other
sessions.

- For an authenticator app (TOTP), generate a separate private 32-byte hex
  key file as the Lauren service user (`umask 077; openssl rand -hex 32 >
  owner-totp-key`) outside settings and backups. Pass its absolute path
  using `--owner-totp-key`. Keep this file safe: the database only holds the
  authenticated encrypted seed. The setup view displays the seed once; use
  SHA-1, six digits, and 30 seconds. The code used during enrollment cannot
  be used again to sign in.
- For passkeys, use `--owner-passkeys` with the owner account flags and a
  certificate valid for the exact origin. Keep the existing Cloudflare
  Access socket and `--access-origin` in production. The optional loopback
  test mode uses HTTPS `localhost` and requires a matching PEM certificate.
  Choose **Add passkey** in Account, then enter the current password and,
  when enrolled, a fresh authenticator code. Save the passkey in a compatible
  password manager such as Bitwarden, or use a platform or physical
  authenticator. Use the passkey once more to finish enrollment. You can
  enroll several and revoke them individually. On the sign-in page, verify
  your username and password first, then choose the passkey instead of TOTP.
  The optional outer proxy access policy is independent.

Use **Settings → Users and Groups** for team management. The owner must
have an enrolled factor to manage membership and group permissions.

- The owner SQLite schema upgrade is forward-only for older Lauren
  binaries. Keep a private pre-upgrade owner DB snapshot before rolling out
  to an existing enrolled owner. Don't restore the owner DB as a profile import.

See [Passkeys](PASSKEYS.md) for protocol and acceptance details.

### Files and Terminal on a Linux host

Open **Files** from the owner dock. The server reads only the dedicated
`LAUREN_FILES_ROOT/<profile>` directory, not a system home or Lauren's
configuration, accounts, or Vault. If Files reports that it is not enabled,
provision a directory outside those protected locations on a Linux host
with `openat2` support. Set the service environment:

```ini
Environment=LAUREN_FILES_ROOT=/var/lib/lauren-workspace
```

Create one mode-`0700` directory per profile (for example
`/var/lib/lauren-workspace/personal`), owned by the unprivileged Lauren service
user. Do not link, mount, or copy credentials into that folder. Restart Lauren
and select **Retry** in Files.

Files shows the workspace as a folder tree. Text files open with line numbers
and Markdown files render. The owner can create, edit, rename, move and delete
anywhere in the profile workspace. Team members need the **Files** permission
to read and the separate **Edit files** permission to change anything. Other
rules for these changes:

- Text files up to 1 MiB open and can be edited. Other files open a details
  view with **Download**, and PNG, JPEG, GIF and WebP pictures show a preview
  when their contents really are that kind of picture. Files up to 4 MiB can
  be downloaded.
- **Upload**, or dropping files on Files, saves them into the open folder or
  the folder under the pointer, up to 4 MiB each. An upload never replaces a
  file: a name that is taken gets a number, such as `Report (2).pdf`. A
  Markdown note uploaded into `Private` is encrypted and saved as `.md.enc`.
- A save carries the revision that was opened. If the file changed in the
  meantime, the save is refused and nothing is overwritten.
- Each save keeps the text it replaces in a hidden `.history` folder, at most
  once every five minutes and up to 50 versions or 8 MiB per file. **History**
  on a text file, or on a note in Notes, shows them and can restore one; the
  text a restore replaces is kept as a version too. Versions follow a file
  when it is renamed or moved. Versions of `Private` notes are encrypted, and
  moving a note into `Private` encrypts its plain versions. Readers can see
  versions, and only people who can edit can restore them.
- **Download folder**, or **Download as zip** on a folder, saves its files as
  one zip archive of up to 4 MiB. Encrypted notes are left out, as they are
  from single downloads.
- **Search in files** finds lines in the text files under the open folder,
  ignoring case, including `Private` notes that this server's key opens. It
  reads up to 2000 files and shows up to 200 matching lines.
- Writes go to a temporary file that replaces the target in one step. New
  files are created with mode `0600` and folders with `0700`.
- Delete moves the item to a hidden `.trash` folder in the same workspace,
  from where **Trash** in Files can restore it. Lauren does not empty the trash;
  remove items there on the host when you no longer need them.
- Hidden names, links, hard links and names that look like credentials stay
  out of reach, as before. A Markdown note may use any of those words in its
  name, such as `Token rotation.md`.
- Every change is recorded in the audit log as `workspace.file.write`,
  `workspace.file.upload`, `workspace.file.mkdir`, `workspace.file.rename`, `workspace.file.trash` or
  `workspace.file.restore`, without the path or contents.

Workspace files are plain files on disk and are not encrypted by Lauren,
except notes in the `Private` folder described below. Use
full disk or volume encryption on the host if the workspace holds anything
sensitive.

### Notes vault

**Notes** works on the Markdown files (`.md` and `.markdown`) in the same
workspace, in the style of a desktop notes app. The vault is shared by
everyone who can open that profile's workspace. It offers:

- A folder tree, pinned notes, tags and full text search.
- Tabs, Source, Visual and Preview modes (Ctrl+E switches to Preview), and
  autosave about a second after you stop typing (Ctrl+S saves at once).
- `[[Note name]]` links with suggestions as you type, links that open the note
  or create it, backlinks, outgoing links and an outline of headings.
- Quick switcher on Ctrl+O to open or create a note by name.
- **Today** opens `Daily/<date>.md`, creating it from `Templates/Daily.md`
  when that note exists. **From template** makes a new note from any note in
  the top level `Templates` folder. In a template, `{{date}}`, `{{time}}`,
  `{{weekday}}` and `{{title}}` are filled in.
- **History** lists earlier versions of the open note and restores one.
- Tags and pins kept in YAML front matter (`tags: [a, b]`, `pinned: true`).
  Other front matter keys are kept as they are.
- Pictures pasted or dropped into a note (PNG, JPEG, GIF or WebP, up to
  4 MiB each) are saved in the top level `Attachments` folder and embedded as
  `![[Attachments/name.png]]`. Preview shows them, and `![[name.png|300]]` sets
  a width. Pictures are not encrypted, so notes in `Private` don't accept them.
- **Graph** draws notes as dots and `[[links]]` as lines. Click a dot or press
  Enter on it to open the note. It can show only the open note and its
  neighbours. Large vaults show the 300 most linked notes.
- **Share** (owner only) makes a read-only link to a plain Markdown note
  outside `Private`, working for 1 hour, 1 day or 7 days. The link is shown
  once; Lauren stores only a SHA-256 hash of its random 256-bit token in
  `note-shares.json` next to the configuration file (mode 0600). The page shows
  the last saved text without front matter, pictures or links to other notes,
  and stops working when the link expires, is removed, or the note is moved,
  renamed or encrypted. Creating and removing links is in the audit log.
  Shared pages pass the same gates as the rest of the portal. Behind
  Cloudflare Access, the person opening the link must still sign in through
  Access; Lauren does not add a bypass. On the private 127.0.0.1 URL the link
  only works on that machine.
- **Chat** can search Notes for one turn when **Search Notes for this turn** is
  ticked. The matching lines go to the model as untrusted data and the reply
  lists the notes it used. Private notes are searched only when that option is
  ticked too. **Save to note** on a reply saves it as a new note in `Chat` or
  adds it to today's daily note.

Because the notes are ordinary files, other editors such as Obsidian can open
the same folder. Links resolve the way those editors do: by path or by file
name, preferring the note in the same folder, then the shortest path. The index
reads at most 2000 notes, 16 folders deep and 32 MiB in total.

Notes in the top level `Private` folder of the workspace are encrypted on
disk. Each one is saved as `Name.md.enc` with ChaCha20-Poly1305, so another
editor or anyone reading the disk sees only ciphertext. The portal still edits,
searches, tags and links them like any other note, and shows a lock next to
them in Notes and File Explorer. Create one with **Private note**, move a note
into `Private` to encrypt it, or move it out to turn it back into a plain `.md`
file. **Encrypt now** on a plain note does the same move. Existing Markdown
files are never changed on their own. The `Private` folder keeps its name and
place, and a folder that holds notes cannot be moved across it in one step.

The key is created on the first encrypted save and kept in `vault.key` inside
the `private-notes` folder next to the configuration file (folder mode 0700,
file mode 0600). Each profile gets its own key derived from it, so no password
is asked for. `lauren backup` includes `vault.key` and the older `notes.key`,
and `lauren restore` puts them back with the same private modes. The workspace
folder itself is not part of that snapshot, so back it up as well: without
`vault.key` the `.md.enc` files cannot be read, and the portal shows them as
locked. `lauren doctor` checks the key modes and size, and when
`LAUREN_FILES_ROOT` is set it fails if a profile has encrypted notes but
`vault.key` is missing. Anyone who
can open the profile's workspace in the portal can read these notes. The
encryption protects them on disk, in other editors and in copies of the
workspace folder.

Notes saved by earlier versions stay encrypted and private to the person who
wrote them. Find them under **Private notes (encrypted)** in the Notes sidebar.
**Move to Private folder** writes the note into the encrypted `Private` folder
first and removes the old copy only after that succeeds. Once moved, the note
is readable by everyone with access to the workspace.

**Terminal** has its own dock entry for the owner. The host must explicitly set
`LAUREN_PRIVATE_TERMINAL_ENABLED=1` for a private loopback Linux installation.
Open it over the local portal or an authorized SSH forward and unlock it
with the owner password and a fresh authenticator code. Public reverse proxies
and team member sessions cannot unlock this host console.
