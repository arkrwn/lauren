# Lauren build handoff

Snapshot: 3 December 2026, WIB. Start from the current main checkout. Verify its commit before changing anything.

## 1. What Lauren is

Lauren is an Apache-2.0, self-hosted personal assistant built in Rust. One daemon can run one or several independent bot profiles. A profile owns its model, persona, users, managers, channel bindings, permissions, hooks, sessions and memory. The terminal UI and admin CLI are the normal operator interfaces; a web dashboard is not required. Slack replies in the original thread; Telegram replies directly.

## 2. End goal

Ship `v0.1.0` as the first complete candidate ready for Arie Kurniawan to test end to end on his own machines. Ship an installable Linux/macOS build with interactive configuration, custom OpenAI-compatible and Anthropic-compatible providers, Slack, Telegram and WhatsApp, secure profiles and credentials, scoped memory, and tested operator recovery. An implementation with green fixtures is not proof of real account behavior. Reserve `v1.0.0` for a demonstrably mature release. Voice, STT/TTS and the optional System One decision adapter do not block `v0.1.0`; they stay off by default.

## 3. Development and GitHub rules

- **Rust for production:** daemon, adapters, plugins and ported runtime behavior must stay Rust. Scripts may support builds or tests. Keep dependency and runtime overhead low. Configure providers and chat in Ratatui by default; TOML and the admin CLI remain available for automation, inspection and recovery.
- **Selective reuse is allowed:** use the approved MIT-licensed Rust reference identified in [the attribution manifest](ATTRIBUTION.md). Compare implementation, tests, known defects and file-level terms before importing. Port focused modules; do not pull in either upstream runtime. The second reference is for behavior and tests unless a compatible Rust implementation can be reused. Regression-test known defects that apply here rather than copying them.
- **Branding and attribution:** do not name either upstream in README, product docs, UI, branding, or ordinary comments. Preserve copyright, full license notices and pinned revision/path in root `ATTRIBUTION.md`, plus any headers legally required in copied files. Ship the manifest in every release archive. Lauren stays Apache-2.0; reused code keeps its applicable terms. No generated-by footer, AI author, or AI co-author trailer. Use the maintainer's configured Git identity for project commits; never erase third-party credit.
- **Single branch:** main is the only long-lived branch and handoff source. Test changes in a local worktree before integrating. Do not create remote version branches or leave temporary remote branches behind. Keep semantic versioning from 0.0.1; 0.0.x iterations are unlimited. Preserve published tags/hashes and never rewrite history unless Arie explicitly approves the operation.
- **Local validation:** run fmt, strict Clippy, locked tests, headless build, streaming/TUI, installer and package fixtures. Do not add, enable, dispatch, or require a GitHub Actions workflow unless Arie explicitly asks for that run in the future. Record the checked SHA, platform, actual results and gaps. Release and deploy only after Arie approves.
- **Safe testing:** use local fixtures and synthetic credentials by default. Do not deploy, contact real bots, use real credentials, or broaden access without approval. Keep secrets out of settings files, PRs, logs, artifacts and model context. Separate test-bot account acceptance from mocked transport tests. Record exact SHA, test result and remaining limitations for every handoff.

## 4. What exists and where

| Area | Current state |
| --- | --- |
| Published release | [v0.0.3](https://github.com/arkrwn/lauren/releases/tag/v0.0.3) is the latest published build. The current source manifest is 0.0.6; no newer release was published for this handoff. |
| Baseline | Ratatui setup and admin CLI, custom-provider settings, encrypted vault, CLI text/JSONL streaming, Slack threaded replies, Telegram direct replies, and checksum-verifiable packaging. |
| Telegram | 429/409/network backoff, bounded and ordered updates, durable bot-scoped receipts, stale polling offset reset, and no blind resend. |
| Slack | A streamed preview is updated/deleted only with a confirmed channel and message timestamp. Ambiguous delivery does not trigger a second post. Startup rejects reuse of identical Slack app/bot token values across profiles without exposing credentials. Distinct tokens for one app are not detected by token equality. |
| Verification | The integrated source was checked on cloud Linux with 31 Rust tests, strict Clippy, headless build, stream/TUI smoke tests, and installer/package fixtures. macOS and real-account E2E still need independent verification. |

The Telegram receipt map provides bounded at-most-once local dispatch on one host, not exactly-once delivery. A crash after claiming an update can leave a turn unanswered. No release above `v0.0.3` and no real Slack, Telegram or WhatsApp acceptance are claimed at this snapshot.

## 5. What's left and what to do next

1. **Verify the starting point.** Read this file and the readiness checklist, run the local gate on the exact checkout, and track outstanding macOS and real-account verification. Do not reimplement the Telegram or Slack fixes already present.
2. **Finish onboarding and providers.** Ratatui must support fresh profile setup, model discovery and manual fallback for custom endpoints, secret rotation, reopening settings, and startup without hand-editing TOML. Test provider errors, retries, cancellation and CLI text/JSONL streaming; ensure errors redact sensitive data. Validate signed or checksum-verified packages and documented local install/rollback on Linux and macOS.
3. **Finish chat reliability and profile isolation.** Add persistent Slack event dedup, bounded reconnect/shutdown, and profile separation for credentials, queues and conversation state. Verify Slack thread replies and direct Telegram replies with authorized test bots; verify unallowlisted users cannot trigger a turn. Build WhatsApp pairing/reconnect using a dedicated test number: owner manual outbound cancels a pending five-minute reply before any model call; distinguish bot echoes, preserve the timer across restart, and allow prompt follow-ups only during the active reply window. Never test on real chats without approval.
4. **Implement sessions and explicit approval.** New chat starts a clean session; prior history only on explicit, authorized request. Per-profile pre/post hooks cannot override permission decisions. Add explicit manager/user/tool/MCP/integration roles and deny side effects, terminal/system access and external calls by default. Require scoped manager approval, audit actions and protect trust boundaries from untrusted chat text.
5. **Implement memory, knowledge and reviewed learning.** Use profile-bound short work state, daily state and curated persistent memory with separate indexed knowledge. Verify provenance, retention, authorization, backup/restore and cross-profile isolation. Learn from approved examples by proposing changes, evaluating them in tests and requiring promotion/rollback; no self-modification of permissions, safety policy or deployment.
6. **Build and hand off `v0.1.0`.** Use the [readiness checklist](docs/V0.1.0-READINESS.md). Record a reproducible install/run/test path and exact local test evidence, plus the manual acceptance steps remaining for Arie. Do not present an unfinished checklist as a stable release.

See [setup](docs/SETUP.md), [development](docs/DEVELOPMENT.md), [trial](docs/TRIAL.md), and [release process](docs/RELEASING.md).
