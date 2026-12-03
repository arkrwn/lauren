# Lauren

Lauren is a self-hosted personal assistant written in Rust. One daemon runs
independent bot profiles with their own provider, model, persona, rules,
credentials, chat bindings, and state. Configure it in a terminal with
`lauren setup`.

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
streaming, Ratatui, and startup fixtures. It prints the path to the extracted
binary. Use that binary in a private test directory and follow the
[dedicated-account acceptance run](docs/TRIAL.md#v010-owner-acceptance-run).
See the [macOS test guide](docs/MACOS-TEST.md) for the full development gate.

## Build from source

On Linux or macOS, use Rust 1.95 or newer and a native C compiler and linker.
From the repository root, run:

```sh
cargo build --release --locked
./target/release/lauren setup
./target/release/lauren check
./target/release/lauren run
```

Those commands use `lauren.toml` in the current directory. Use a private
working directory for persistent settings and state. The
[setup guide](docs/SETUP.md) covers provider discovery and manual model entry,
masked credentials, key rotation, and vault unlock-file recovery. You can
install a previously published build from [GitHub Releases](https://github.com/arkrwn/lauren/releases).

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

- [Development guide](docs/DEVELOPMENT.md) for local fixtures and build checks
- [Permissions](docs/PERMISSIONS.md) and [profile state](docs/PROFILE-STATE.md)
- [Build evidence](builds.md) and [v0.1.0 readiness](docs/V0.1.0-READINESS.md)
- [Release handoff](docs/RELEASE-HANDOFF.md) for the tested revision and remaining checks
- [Release process](docs/RELEASING.md) for native packaging, checksums, and rollback

The candidate is available for testing. A public `v0.1.0` release requires
owner acceptance and native package verification. Lauren is licensed under
[Apache-2.0](LICENSE). The source and release archives include [third-party notices](ATTRIBUTION.md).
