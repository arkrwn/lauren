<h1 align="center">Lauren</h1>
<p align="center"><strong>Your assistant, on your own machine.</strong></p>
<p align="center">Linux-first · Written in Rust · Apache-2.0 · Early preview</p>
<p align="center">
  <a href="#quick-start-linux">Get started</a> ·
  <a href="#macos">macOS</a> ·
  <a href="#how-it-works">Architecture</a> ·
  <a href="#documentation">Docs</a> ·
  <a href="https://github.com/arkrwn/lauren/releases">Releases</a>
</p>

Lauren is a self-hosted personal assistant for a Linux workstation or server.
One Rust executable provides a browser workspace, a terminal client, and an
optional messaging gateway. Give each assistant profile its own model route,
persona, credentials, memory, and knowledge. Start with browser chat; add
accounts or messaging channels only when you need them.

> **Early preview.** This README describes development on `main` (0.0.5), not
> every feature of the published v0.0.4 prerelease. Linux x86-64 is the
> primary tested platform. macOS build instructions are provided below;
> equivalent native end-to-end coverage is not claimed.


![Lauren chat in dark mode, with a completed reply, a conversation list, and the bot details sidebar](docs/assets/lauren-chat.webp)

*Browser workspace shown with a local simulated provider.*

## Quick start: Linux

**You need:** a non-root user with a private home directory, Rust 1.95 or
newer with Cargo, Git, a native C toolchain, a browser, and a TOTP
authenticator. For the first chat, have a provider credential ready or run a
compatible local model service. You do **not** need a Slack, Telegram, or
WhatsApp account.

### 1. Build and install

On Debian or Ubuntu, install the native build prerequisites:

```bash
sudo apt-get update
sudo apt-get install -y build-essential ca-certificates git
```

Install Rust from the [official instructions](https://rust-lang.org/tools/install/)
if it is missing. Then install Lauren as your normal user:

```bash
rustc --version
cargo install --git https://github.com/arkrwn/lauren --branch main --locked
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
lauren --version
```

`main` moves. For a repeatable build, replace `--branch main` with
`--rev <commit-sha>` and keep `--locked`. For a versioned binary, use
[Releases](https://github.com/arkrwn/lauren/releases) only if it lists an
asset for your exact OS and architecture. See the
[checksum and candidate-install instructions](docs/SETUP.md#install-and-find-the-executable).
Older release binaries may not include the onboarding flow below.

### 2. Claim the workspace

```bash
lauren setup
```

1. Open the **private claim URL** printed in the terminal, on the same
   computer. The default is HTTPS at `127.0.0.1:35148`. The claim link is a
   one-time secret, not a link to share or paste into an issue.
2. Create the owner username and password, then enroll a TOTP authenticator.
   There is no default password or public self-registration.
3. Pick a provider and model in the browser wizard. If the route needs a
   key, store it in **Vault** when prompted. The account password and the
   Vault passphrase are separate.
4. Open **Chat** and send a test message. Type `/` for autocomplete,
   `/model` to browse the selected provider's catalog, and `/usage` to see
   reported usage where available.

Lauren creates a local HTTPS certificate if you do not provide one. Verify
its fingerprint before trusting it; see
[local HTTPS](docs/SETUP.md#https-certificate). Do not disable TLS checks.
Keep the portal process running while you use it. To reopen the default
local **account-enabled** workspace later, run `lauren setup` again: it
preserves the existing installation. Plain `lauren portal` without account
flags is a separate mode.

```bash
lauren check           # Validate local settings without network requests
lauren profiles        # List configured profiles and model routes
lauren chat personal  # Optional terminal chat with the same saved profile
```

## macOS

Use the same browser workspace and Rust source. This is a **secondary
platform**, not a separate desktop app. Run the following in Terminal as a
normal user:

```bash
# Run once if Apple Command Line Tools are not installed:
xcode-select --install
```

After the installer finishes, install Rust using the
[official instructions](https://rust-lang.org/tools/install/) if needed:

```bash
uname -m
rustc --version
cargo install --git https://github.com/arkrwn/lauren --branch main --locked
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
lauren --version
lauren setup
```

Use an ARM64 toolchain on Apple Silicon (`arm64`) or x86-64 on Intel
(`x86_64`). Follow the same [browser steps](#2-claim-the-workspace).
If you want to self-host on Linux, your Mac can be the browser client; you
do not need to install Lauren on both systems.

| Target | Validation and expectations |
| --- | --- |
| Linux x86-64 (glibc) | Primary target. Fresh install, browser owner/member flows, and restart exercised with a simulated provider on Debian/Ubuntu-family hosts. |
| Linux ARM64 (glibc) | Build/package target. Confirm the exact release asset and verify it on your host before depending on it. |
| macOS Apple Silicon and Intel | Source build path provided. Check per-release notes for available assets and native validation. |
| Other platforms | No native support claim. Use a browser with a supported Lauren host. |

## What you can do

| Area | What ships in the current source |
| --- | --- |
| **Chat** | Streaming replies where supported, slash autocomplete, searchable model picker, previews, stop/revise, and PNG/JPEG or small text attachments. PDF and Office uploads are not supported. [Chat workspace](docs/CHAT-WORKSPACE.md) |
| **Providers** | Official presets for API keys/tokens, eligible subscription routes, and local Ollama; custom OpenAI-compatible and Anthropic-compatible routes are separate. Catalog and usage visibility depend on the provider. [Provider setup and billing](docs/SETUP.md#official-provider-catalog) |
| **Profiles and access** | A separate persona and model route per profile. In team mode, a group can use one chosen profile with explicit Chat, selected Knowledge sources, and approved local tools. Optional owner WebAuthn passkeys require a configured HTTPS origin. [Accounts](docs/TEAM-ACCOUNTS.md) · [Passkeys](docs/PASSKEYS.md) |
| **Memory** | Opt-in recall and retention of selected owner statements in private local SQLite. Inspect why an item was remembered, correct it, or forget it. Facts are owner assertions, not independently verified. [Memory](docs/MEMORY-KNOWLEDGE.md#automatic-memory) |
| **Knowledge** | Separate searchable document index with source excerpts, Markdown/text ingestion, edit/delete, and a Brain Map. Lexical search needs no model; loopback embeddings and reranking are optional. [Knowledge and Brain Map](docs/MEMORY-KNOWLEDGE.md) |
| **Chats across devices** | Owners can opt into sync. Members have private saved conversations scoped to their account and profile. Reopening does not call the model; drafts are not synced. [Chat sync](docs/CHAT-SYNC.md) |
| **Tasks and learning** | Text tasks, optional durable schedules, reviewable skill drafts from repeated labeled outcomes, and opt-in format checks. Missed or interrupted durable runs are reviewed, not auto-replayed. Drafts never enable themselves. [Task recovery](docs/DURABLE-TASK-RECOVERY.md) · [Skill learning](docs/SKILL-LEARNING.md) · [Adaptive assistant](docs/ADAPTIVE-ASSISTANT.md) |
| **Messaging** | Slack Socket Mode, Telegram bots, and WhatsApp QR linking. The portal distinguishes linking, a connected gateway, and an observed platform acknowledgement. None of those proves someone read the message. [Channel onboarding](docs/CHANNEL-ONBOARDING.md) |
| **Agent interfaces** | Text-only ACP over stdio, signed loopback webhooks, and a separate inbound A2A preview with optional local task status and cancellation. They are not interchangeable and do not expose the owner portal or grant tools. [ACP and webhooks](docs/ACP.md) · [A2A](docs/A2A.md) |

### Model access and billing

Choose the correct route before entering a key: **API billing is not a
consumer subscription**. OpenCode Go and MiniMax have separate subscription
presets. Kimi Code is limited to personal interactive coding. ChatGPT
subscription access is an official sign-in **preview in the local CLI only**;
it is not a portal, task, or gateway provider. A model appearing in a catalog
does not prove your account can use it. `/usage` distinguishes reported token
counts from provider balance or quota where supported; it is not an invoice.

Chat does not collect your Vault passphrase. For a saved route that needs
credentials, grant Chat access from **Settings → Configurations → Vault**.
You can list available models without granting a chat send. When using a
remote endpoint, it receives the prompt and any excerpts or attachments you
choose to include. Verify the endpoint before saving a credential.

## How it works

### Request and data flow

```mermaid
flowchart TD
    B["Browser workspace"] --> P["HTTPS portal"]
    C["Terminal chat or ask"] --> R["Profile and model route"]
    M["Slack, Telegram, WhatsApp"] --> G["Optional gateway"]
    G --> A["Channel allowlist"]
    A --> R
    P --> S["Owner session or permitted group capability"]
    S --> R
    P -. "Owner context, when enabled" .-> D["Local memory and knowledge indexes"]
    D -. "Bounded relevant excerpts" .-> R
    R --> V["Configured local or hosted model"]
```

The portal and gateway are separate entry points. Running `lauren setup`
does not start the messaging gateway; `lauren run` starts enabled channel
adapters. Shared member Chat uses its assigned route without inheriting the
owner's persona, memory, knowledge context, chats, or tools. Shared Knowledge
search is a separate grant.

### Owner and member onboarding

```mermaid
flowchart TD
    F["Fresh installation"] --> C["Open private one-time owner claim"]
    C --> P["Set owner password and enroll TOTP"]
    P --> O["Owner workspace"]
    O --> G["Choose profile; grant chat, sources or tools"]
    G --> I["Invite username and privately share temporary password"]
    I --> R["Member signs in and changes password"]
    R --> T["Member enrolls TOTP"]
    T --> W["Workspace limited to group permissions"]
```

The generated temporary password is shown once and expires in 24 hours. Only
the owner can change group permissions or exempt an already enrolled member
from MFA. Explicitly select shared Knowledge sources; personal memory is not
shared. The group is the tool permission ceiling. An individual account can
be restricted further, and a member cannot grant themselves new tools.
The initial member tool set is local Text statistics and Format JSON;
owner tools and external actions are not shared.
See [team accounts](docs/TEAM-ACCOUNTS.md) for resets and revocation.

## Operate a Linux server

- **Local vs. remote:** `lauren setup` defaults to loopback. For access from
  another device, follow the [verified reverse proxy setup](docs/SETUP.md#browser-access-through-a-verified-proxy)
  and [remote team account flags](docs/TEAM-ACCOUNTS.md#verified-access-reverse-proxy)
  together. Use HTTPS, a private Unix socket, and an identity-aware proxy that
  validates the edge assertion and audience on every request. Do not publish
  an unauthenticated route. Proxy access and Lauren membership are separate.
  An edge service such as Cloudflare is optional and is not configured in
  Lauren Settings.
  Once provisioned, both owners and invited members enroll in the browser.
- **Processes and credentials:** Run as a dedicated unprivileged user, keep
  the binary and service configuration write-protected from other users, and
  start the gateway only if needed. Keep keys, Vault unlock files, linked
  device state, and bootstrap codes out of shell arguments, logs, and Git.
- **Back up before upgrading:** Default settings are under `$LAUREN_HOME`
  or `~/.lauren`. Back up account SQLite and its MFA key separately while
  stopped. The portable backup does not include all storage; review
  [recovery](docs/SETUP.md#recovery) before relying on it. Memory, knowledge,
  and synced chats are permission-restricted SQLite, **not encrypted by
  Lauren**. Use host disk encryption where appropriate.
- **First checks:** `lauren check` validates the saved configuration;
  `lauren doctor` reports local credential references and channel state.
  A linked device or running gateway does not prove live message delivery.
  Test with a dedicated account and an allowlisted sender.

### Security audit and SIEM

Set `LAUREN_AUDIT_DIR` to a dedicated private spool directory to enable
structured portal security events. Forward JSONL with an enrolled Wazuh
agent or a separate Vector edge shipper over mutual TLS; Lauren needs no
SIEM credential or public audit endpoint. [Audit setup, schema, and TLS samples](docs/AUDIT-SIEM.md).

## Documentation

| Start here if you want to… | Read |
| --- | --- |
| Install, configure models, run channels, or recover a deployment | [Setup and operations](docs/SETUP.md) |
| Complete first run, preview effective member access, or enroll passkeys | [Onboarding](docs/ONBOARDING.md) · [Team accounts](docs/TEAM-ACCOUNTS.md) · [Passkeys](docs/PASSKEYS.md) |
| Upgrade or roll back a managed Linux workspace | [Verified Linux upgrade and rollback](docs/UPGRADE.md) |
| Collect security audit records in a SIEM | [Audit and SIEM](docs/AUDIT-SIEM.md) |
| Understand what gets stored or sent to a model | [Architecture](docs/ARCHITECTURE.md) · [Memory and Knowledge](docs/MEMORY-KNOWLEDGE.md) · [Chat sync](docs/CHAT-SYNC.md) |
| Connect a messaging platform or another agent | [Channel onboarding](docs/CHANNEL-ONBOARDING.md) · [ACP/webhooks](docs/ACP.md) · [A2A preview](docs/A2A.md) |
| Run tests, build packages, or check release readiness | [Development](docs/DEVELOPMENT.md) · [Production release gate](docs/RELEASE-PROCESS.md) |
| Handle outages, failed upgrades, or security reports | [Operations runbook](docs/OPERATIONS-RUNBOOK.md) · [Security](SECURITY.md) |

## Contributing

Work in a small dev branch and follow the [release process](docs/RELEASE-PROCESS.md) before opening a release PR into `main`. Include the test command,
OS and architecture, and whether you used a fixture or a live service.
Start with the locked build and formatting checks:

```bash
cargo fmt --all --check
cargo test --locked
cargo build --locked
```

See [development](docs/DEVELOPMENT.md) for browser tests and packaging. A
passing simulator does not certify real Slack, Telegram, WhatsApp, hardware
audio, passkey-manager, or paid-provider flows. For bug reports, include
`lauren --version`, the commit or release, and a minimal sanitized example.
Never post credentials, private claim links, or production chat logs.

## License

Lauren's own code is licensed under [Apache-2.0](LICENSE).
See [third-party attribution](ATTRIBUTION.md) and
[dependency notices](DEPENDENCY-LICENSES.txt) for included components.
