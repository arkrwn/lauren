# Development

Run from a clone of the repository with stable Rust, Cargo, Python 3 and Git.
On macOS, install Xcode Command Line Tools. On Linux, install a C compiler and
linker for the TLS dependency. No channel credentials are used in CI.

```sh
git clone https://github.com/arkrwn/lauren.git
cd lauren
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked
python3 tests/stream_cli.py target/debug/lauren
sh tests/install.sh
```

- `src/config.rs`: strict TOML and profile-scoped credential resolution.
- `src/provider.rs`, `src/stream.rs`: provider dialects and SSE decoding.
- `src/daemon.rs`: channel transport, authorization, and session handling.
- `src/delivery.rs`: streaming completion and ambiguous-delivery rules.
- `src/vault.rs`: encrypted credential storage, update locking, and atomic writes.
- `tests/`: local fixtures for protocol, CLI, installer, and response routing.

Write tests against simulated messages and loopback providers; do not paste
production transcripts or configure public CI with provider/bot tokens.
Exercise error paths: truncated SSE, rejected request, unconfirmed send, actor
not on the allowlist, and failed vault unlock.

Trial packages use the version from Cargo.toml and Cargo.lock. Use a new
SemVer for a re-release rather than replacing published binary assets. Native
GitHub runners build and test Linux (glibc) and macOS for x86_64 and ARM64.
The release job can publish only on main. Pull-request CI is read-only.
Verify the released SHA-256 manifest before installing; these trial packages
are not code-signed or independently attested.
