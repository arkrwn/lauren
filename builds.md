# Lauren build handoff

Snapshot: 3 December 2026, WIB. Start from the current main checkout. Verify its commit before changing anything.

## 1. What Lauren is

Lauren is an Apache-2.0, self-hosted personal assistant built in Rust. One daemon can run one or several independent bot profiles. A profile owns its model, persona, users, managers, channel bindings, permissions, hooks, sessions and memory. The terminal UI and admin CLI are the normal operator interfaces; a web dashboard is not required. Slack replies in the original thread; Telegram replies directly.

## 2. End goal

Ship `v0.1.0` as the first complete candidate ready for Arie Kurniawan to test end to end on his own machines. Ship an installable Linux/macOS build with interactive configuration, custom OpenAI-compatible and Anthropic-compatible providers, Slack, Telegram and WhatsApp, secure profiles and credentials, scoped memory, and tested operator recovery. An implementation with green fixtures is not proof of real account behavior. Reserve `v1.0.0` for a demonstrably mature release. Voice, STT/TTS and the optional System One decision adapter do not block `v0.1.0`; they stay off by default.

## 3. Development and GitHub rules

- **Rust for production:** daemon, adapters, plugins and ported runtime behavior must stay Rust. Scripts may support builds or tests. Keep dependency and runtime overhead low. Configure providers and chat in the local web portal or TOML; the CLI handles automation, inspection and recovery.
- **Selective reuse is allowed:** use the approved MIT-licensed Rust reference identified in [the attribution manifest](ATTRIBUTION.md). Compare implementation, tests, known defects and file-level terms before importing. Port focused modules; do not pull in either upstream runtime. The second reference is for behavior and tests unless a compatible Rust implementation can be reused. Regression-test known defects that apply here rather than copying them.
- **Branding and attribution:** do not name either upstream in README, product docs, UI, branding, or ordinary comments. Preserve copyright, full license notices and pinned revision/path in root `ATTRIBUTION.md`, plus any headers legally required in copied files. Ship the manifest in every release archive. Lauren stays Apache-2.0; reused code keeps its applicable terms. No generated-by footer, AI author, or AI co-author trailer. Use the maintainer's configured Git identity for project commits; never erase third-party credit.
- **Release branch:** main is the long-lived release source. Use the candidate branch for owner testing before merging. Keep semantic versioning from 0.0.1; 0.0.x iterations are unlimited. Preserve published tags/hashes and never rewrite history unless Arie explicitly approves the operation.
- **Local validation:** run fmt, strict Clippy, locked tests, portal and streaming fixtures, installer and package fixtures. Do not add, enable, dispatch, or require a GitHub Actions workflow unless Arie explicitly asks for that run in the future. Record the checked SHA, platform, actual results and gaps. Release and deploy only after Arie approves.
- **Safe testing:** use local fixtures and synthetic credentials by default. Do not deploy, contact real bots, use real credentials, or broaden access without approval. Keep secrets out of settings files, PRs, logs, artifacts and model context. Separate test-bot account acceptance from mocked transport tests. Record exact SHA, test result and remaining limitations for every handoff.

## v0.1.0 candidate on GitHub

Clone the [candidate branch](https://github.com/arkrwn/lauren/tree/v0.1.0-candidate)
for Mac testing. The Linux package build used
`6d08c22a1dabb2db5b3d2fc09295edf2cf5dc14a`. Formatting, strict Clippy,
49 locked Rust tests, debug and release builds, headless streaming, and
installer and package fixtures passed. The extracted release binary passed
streaming, System One, Ratatui, and synthetic daemon startup checks.

The Linux x86-64 archive `lauren-v0.1.0-linux-x86_64.tar.gz` requires glibc 2.39 or newer.
Its SHA-256 is `8d469ed3c5eb50aa619c76d5121d718ec9c9b22d36128b4b81074dfdabb97fe1`.
Native macOS and dedicated-account acceptance remain pending. See the
[Mac guide](docs/MACOS-TEST.md) and [release checklist](docs/RELEASING.md#v010-publication-checklist).

## 4. Previous Linux candidate (0.0.6)

| Item | Result |
| --- | --- |
| GitHub main verified before changes | `e994df9737072c28813bf4f9e421dee3eff9a8a5` |
| Linux candidate source on local main | `d5152b44edbb2b31b3faac4afbe12735119f76c8` |
| Ratatui fixture rerun | `33d542582ddc06f1a5e9d8f8e7a419cd2a190f03` adds the catalog fixture wait adjustment. The runtime source matches the Linux package. |
| Package version | `0.0.6` development candidate |
| Toolchain | Rust 1.95.0, Debian 13, Linux x86_64, glibc 2.39 or newer |
| Install, build and validation | See the gates below and the [readiness checklist](docs/V0.1.0-READINESS.md). |
| Owner testing | Dedicated Slack, Telegram and WhatsApp account results and native macOS validation are pending. |
| Release status | Local development candidate. Owner sign-off is required for publication. |

## 5. Changes and test evidence

The Linux gate passed formatting, strict Clippy, 49 locked Rust tests, debug
and native release builds with and without the TUI, and both streaming and Ratatui smokes. The installer
fixture exercised both architectures for Linux/Darwin archive selection,
missing checksum rejection and mismatch rejection with the installed binary
preserved. The package fixture compared repeated archives byte for byte.
The extracted Linux binary reported `lauren 0.0.6` and passed the streaming
and Ratatui smokes. The archive contained `LICENSE` and `ATTRIBUTION.md`.

Archive `lauren-v0.0.6-linux-x86_64-d5152b44edbb.tar.gz` verified with SHA-256
`cf1c1fe01fb4e381f22ee327539ec7e69319774c4ac42fde4f1bbdf585a90813`.


- Ratatui edits profile rules for both provider dialects and can recover a missing service unlock file. Recovery verifies the masked passphrase and creates a private file without overwriting an existing one. The terminal fixture exercises separate providers and secrets, discovery and fallback, rotation and daemon startup.
- Slack acknowledges claimed events even when the queue is full. Slack and Telegram stop accepting work when shutdown begins. Local transport fixtures cover routing, allowlists, duplicate deliveries and session scope. Durable receipt claims can lose the reply if the process stops after claiming it.
- WhatsApp commits inbound encrypted message batches before the transport acknowledges them, waits for the offline drain, and checks takeover again at the model boundary. Timing and restart fixtures cover cancellation, echoes and the active window. Dedicated handset acceptance still needs to verify the linked device delivers the expected owner events under real reconnect conditions.
- The reviewed action matrix supports exact word-count, version and pin requests with profile grants and an audit. MCP, external integrations, terminal and other system operations are denied. Local fixtures exercise scoped review and confirm model text does not approve a pending request.
- The operator can forget one memory record. Withdrawing an approved example removes it from recall and evaluation, including after restore and rollback. Fixtures cover scope, retention, provenance and recovery.
- Live Talk and STT/TTS are unimplemented. System One is an experimental, default-disabled veto hook.

## 6. Owner acceptance

The Linux candidate is ready for the owner’s dedicated-account acceptance run.

Use the [dedicated-account run](docs/TRIAL.md#v010-owner-acceptance-run) and the
[WhatsApp handset procedure](docs/WHATSAPP.md). Keep exact SHA, platform and
redacted observed results. Native macOS checks and packaging require a Mac.

For a Mac, use the [macOS test guide](docs/MACOS-TEST.md) with the exact source
kit. The native package workflow has been exercised on Linux. Darwin builds
and fixtures remain pending on Apple hardware.

The older checkpoints describe previously tested builds. The current settings surfaces are TOML, CLI and the local web portal. See [architecture](docs/ARCHITECTURE.md).
