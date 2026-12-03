# Lauren

Lauren is a self-hosted personal assistant written in Rust. One daemon runs
independent bot profiles with their own provider, model, persona, rules,
credentials, chat bindings, and state. Start with `lauren setup` to save
starter files and launch the local HTTPS settings portal on port 35148. Use
`lauren chat` for terminal chat and `lauren portal` to manage profiles or
connect Slack, Telegram, or WhatsApp. TOML remains the source of truth.

## Test the current candidate on macOS

The [v0.1.0 candidate branch](https://github.com/arkrwn/lauren/tree/v0.1.0-candidate)
contains the latest changes for owner testing. You need Apple Command Line
Tools, Python 3, Git, and [Rustup](https://rustup.rs/). Use ARM64 Rust on Apple
Silicon or x86-64 Rust on Intel.

```sh
git clone --branch v0.1.0-candidate --single-branch https://github.com/arkrwn/lauren.git
cd lauren
rustup toolchain install 1.95.0 --profile minimal --component rustfmt --component clippy
RUSTUP_TOOLCHAIN=1.95.0 sh scripts/native-test-package.sh
```

The script builds a local archive, checks its SHA-256, and runs installer,
streaming, portal, and startup fixtures. It prints the path to the extracted
binary. Use that binary in a private test directory and follow the
[dedicated-account acceptance run](docs/TRIAL.md#v010-owner-acceptance-run).
See the [macOS test guide](docs/MACOS-TEST.md) for the full development gate.

## Build from source

On Linux or macOS, use Rust 1.95 or newer and a native C compiler and linker.
From the repository root, run:

```sh
cargo build --release --locked
./target/release/lauren bootstrap
./target/release/lauren setup
```

The installer and bootstrap include a starter Personal profile, SOUL and
Rules, two skills, and inactive MCP examples in `~/.lauren`. Existing
working-directory settings are a legacy fallback only when the home has not
been initialized. The
[setup guide](docs/SETUP.md) covers custom providers and model IDs,
masked credentials, key rotation, and vault unlock-file recovery. You can
install a previously published build from [GitHub Releases](https://github.com/arkrwn/lauren/releases).

Saved terminal chat retrieves matching Markdown from the selected profile's
`memory/` and `knowledge/` folders. Use `/remember TEXT` to save a private
note across restarts and `lauren chat --no-context` to send no retrieved
excerpts. See [profile layout, limits, and privacy](docs/PROFILE-STATE.md#saved-terminal-chat).

Run `lauren doctor [settings.toml]` for local diagnostics. The command
checks credentials, receipt files, and the saved WhatsApp pairing without
contacting chat services. Stop the daemon before checking a WhatsApp snapshot.

## Features

| Area | What Lauren supports |
| --- | --- |
| Providers | OpenAI-compatible and Anthropic-compatible endpoints. Stream CLI replies as text or JSON Lines with `lauren ask PROFILE --output jsonl`. |
| Slack | Socket Mode, allowlisted users and channels, and replies in the original thread. |
| Telegram | Allowlisted private messages, direct replies, and optional streaming drafts. |
| WhatsApp | Linked-device pairing, allowlisted direct chats, and a five-minute reply timer. A manual handset reply cancels the pending turn when Lauren receives it. Use a [dedicated test handset](docs/WHATSAPP.md). |
| Sessions | Use `/new` to start a clean session and `/history` to request the previous session in the same authorized conversation. Session history lives in memory. |
| Permissions | Profile roles and manager review for pins, word count, version lookup, and allowlisted MCP tools. Other integrations and terminal access are denied. |
| Skills | Administrator-defined instructions carried only by the configured profile. |
| Profile state | Explicit recall of short-lived and curated memory, versioned knowledge, backup and restore, and reviewed literal answers with promotion and rollback. |
| Experimental | System One is an opt-in veto before a model turn. Opt-in [speech commands](docs/SPEECH.md) support transcription, synthesis, and one recorded turn. Turn-based Live Talk uses SoX for microphone capture and playback. |

Slack and Telegram persist receipt IDs for 48 hours to suppress duplicate
dispatch. If a process stops after claiming an event, it can leave the
message unanswered. Startup diagnostics and `lauren doctor` report open claims
and unconfirmed outcomes without replaying them. Keep receipt files with the
private daemon state. Stop the daemon before using `doctor` to count
interruptions, since open claims can also represent active work.

## Development and release

See [project structure](docs/ARCHITECTURE.md) for module boundaries and delegation.

- [Development guide](docs/DEVELOPMENT.md) for local fixtures and build checks
- [Permissions](docs/PERMISSIONS.md) and [profile state](docs/PROFILE-STATE.md)
- [Build evidence](builds.md) and [v0.1.0 readiness](docs/V0.1.0-READINESS.md)
- [Release handoff](docs/RELEASE-HANDOFF.md) for the tested revision and remaining checks
- [Release process](docs/RELEASING.md) for native packaging, checksums, and rollback

The candidate is available for testing. A public `v0.1.0` release requires
owner acceptance and native package verification. Lauren is licensed under
[Apache-2.0](LICENSE). The source and release archives include [third-party notices](ATTRIBUTION.md).


## Profile options

- [Model fallback](docs/FALLBACK.md): up to five explicit alternatives per profile.
- [Reviewed handoffs](docs/HANDOFFS.md): transfer work between opted-in profiles.
- [Reviewed web search](docs/BUILTIN-TOOLS.md): a default-off, profile-scoped tool.
- [Experimental tool design](docs/EXPERIMENTAL-LOCAL-TOOLS.md): developer specification, not an enabled execution capability.
