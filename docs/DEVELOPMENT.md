# Development

Run from a clone of the repository with stable Rust (1.95 or newer), Cargo, Python 3 and Git.
On macOS, install Xcode Command Line Tools. On Linux, install a C compiler and
linker for the TLS dependency. Use only fixtures and synthetic credentials for the local test gate.

```sh
git clone https://github.com/arkrwn/lauren.git
cd lauren
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked
python3 tests/stream_cli.py target/debug/lauren
python3 tests/fallback_cli.py target/debug/lauren
python3 tests/portal_cli.py target/debug/lauren
python3 tests/setup_navigation_cli.py target/debug/lauren
python3 tests/quick_setup_cli.py target/debug/lauren
python3 tests/local_chat_pty.py target/debug/lauren
python3 tests/voice_cli.py target/debug/lauren
cargo check --locked
sh tests/install.sh
sh tests/package.sh target/debug/lauren
```

- `src/config.rs`: strict TOML and profile-scoped credential resolution.
- `src/provider.rs`, `src/stream.rs`: provider dialects and SSE decoding.
- `src/daemon.rs`: channel transport, authorization, and session handling.
- `src/whatsapp/`: handset pairing and durable pending replies.
- `src/actions.rs`, `src/profile_state/`: scoped approvals, memory, knowledge, and reviewed answers.
- `src/delivery.rs`: streaming completion and ambiguous-delivery rules.
- `src/vault.rs`: encrypted credential storage, update locking, and atomic writes.
- `tests/`: local fixtures for protocol, CLI, installer, and response routing.

Write tests against simulated messages and loopback providers; do not paste
production transcripts or use real provider/bot tokens in fixtures.
Exercise error paths: truncated SSE, rejected request, unconfirmed send, actor
not on the allowlist, and failed vault unlock.

When adding or updating copied or adapted code, update
[ATTRIBUTION.md](../ATTRIBUTION.md) in the same change with its source URL, path,
pinned revision, copyright, and required license text. Preserve any required
headers in the source files. Review notice requirements when changing bundled
dependencies.

See [releasing](RELEASING.md) for local packaging and manual publishing.
GitHub Actions are not part of routine development. Do not add or run a
workflow unless the maintainer explicitly requests it.
