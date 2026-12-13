# Lauren build handoff

**Goal:** a lightweight Rust assistant with separate profiles, predictable
operator settings, secure messaging, useful local memory, and reviewable
delegation. Use [the architecture map](docs/ARCHITECTURE.md) for module ownership.

**Current development baseline:** one binary, HTTPS portal on localhost,
TOML and CLI settings, separate provider/vault references, terminal chat,
channel adapters, bounded fallback, reviewed peer handoffs, and opt-in voice.
No terminal settings UI. Temporary subagents, experimental sandbox execution,
and computer-use features are not production runtime capabilities.

**Validation and next gate:** follow [Development](docs/DEVELOPMENT.md) for
exact-commit tests, native packages, and dedicated-account acceptance.
WhatsApp linking and takeover, live Slack and Telegram, and physical audio
hardware must be verified separately. Don't mark v0.1.0 stable before acceptance.
CI runs the local gate on every pull request and push to `main` (ADR D12).
No public release without explicit owner direction.

**Install:** use [Setup and operations](docs/SETUP.md). Prefer the absolute
Cargo binary path until you've added Cargo's bin directory to your shell.
