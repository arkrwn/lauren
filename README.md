# Lauren

Lauren is a self-hosted personal assistant in Rust. One binary provides terminal
chat, a local HTTPS settings portal, and an optional Slack, Telegram, and WhatsApp
gateway. Each profile has its own model route, persona, credentials, and state.

## Try the current source

Build on Linux or macOS with Rust and a native C toolchain:

```sh
cargo install --git https://github.com/arkrwn/lauren --branch main --locked
"${CARGO_HOME:-$HOME/.cargo}/bin/lauren" setup
```

The full path works even when Cargo's bin directory isn't on your shell's
`PATH`. For this shell, run
`export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"` to use the short
`lauren` command. Then open the **private claim link** printed by setup. Create the owner account, enroll an authenticator, and finish model setup in the browser. In **Settings → Sign-in & security**, create groups and invite users with a one-time temporary password. [Account setup and permissions](docs/TEAM-ACCOUNTS.md).
The portal only listens on `https://127.0.0.1:35148` by default.

Add a provider and credentials, then run `lauren chat` to verify your first
reply. A chat platform is optional. Use `lauren --help` and
`lauren <command> --help` for options.

- [Setup and operations](docs/SETUP.md): profiles, HTTPS, credentials, channels, and recovery.
- [Architecture](docs/ARCHITECTURE.md): modules, trust boundaries, state, and delegation.
- [Local Agent2Agent preview](docs/A2A.md): an authenticated, isolated text endpoint.
- [Development](docs/DEVELOPMENT.md): local tests, native packages, and release gates.

The source is a development candidate. It is not a claim that a stable
v0.1.0 release or live-account acceptance is complete. Distributed under
[Apache-2.0](LICENSE); see [third-party attribution](ATTRIBUTION.md)
and [dependency notices](DEPENDENCY-LICENSES.txt).
