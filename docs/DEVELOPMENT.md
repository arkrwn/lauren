# Development and release

Start development on a `dev/…` branch based on GitHub `main`. Keep a
small commit series and verify the exact source before pushing. Follow the
[release process](RELEASE-PROCESS.md) for preview builds, manual verification,
evidence requirements, and the owner-reviewed PR to `main`. No version
tag, artifact publication or deployment is implied by a merge.

## Local gate

Use Rust 1.95 or newer and a native C toolchain. Packaging also needs Python 3.
On macOS install Apple Command Line Tools; verify Apple Silicon and Linux
separately. Test with synthetic fixtures, not production tokens.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
python3 tests/portal_cli.py target/debug/lauren
sh scripts/native-test-package.sh
```

The native packaging script checks installer success and rejection cases,
byte-reproducible archives and checksums, streaming, fallbacks, local HTTPS,
credential masking, synthetic speech, and a fresh install-to-chat journey with a
gateway restart. Record the tested SHA, OS/architecture, failures, and
anything not run. A passing fixture is not live platform acceptance.

For browser-level acceptance, install Playwright and Chromium in a disposable
test environment (not the operator's browser profile). Run
`node tests/portal_browser.cjs target/debug/lauren` with Playwright resolvable
through `NODE_PATH`; set `LAUREN_TEST_CHROMIUM` to a test Chromium executable if
needed. It uses synthetic credentials and blocks browsing outside the fixture
portal. The suite verifies the automatic onboarding guide, provider
catalog and encrypted credentials, a real incremental response, opt-in reload
recovery, profile-scoped skills, and a WAV/virtual-microphone Live Mode turn.
Use `LAUREN_TEST_SCREENSHOTS` for optional screenshots. No fixture contacts
live chat accounts or a hardware microphone.

## Owner acceptance

1. Start with an empty private profile; use setup to open HTTPS, pick a model,
   set a synthetic secret, chat, switch models, and restart the gateway.
   Verify a second profile can't get the first profile's data.
2. With dedicated accounts, verify Slack root-thread replies and Telegram
   direct replies. Check denials, reconnect and no duplicate dispatch.
3. On a dedicated WhatsApp handset, verify QR, reconnect, and immediate default
   dispatch. Answer a pending message manually while the gateway is stopped.
   On reconnect, confirm **zero provider calls** for that cancelled turn, not
   only absence of a duplicate reply.
   Check that a bot echo does not reset the active follow-up window.
4. Exercise vault key rotation, backup and restore, and direct-chat
   approval boundaries. Re-run on each advertised native platform.

## Packaging and publication

Use SemVer; 0.0.x is iteration and v0.1.0 is the first full acceptance target.
The source version is not a released version. For each target build an archive
named `lauren-vVERSION-OS-ARCH.tar.gz` and record SHA-256 in `SHA256SUMS`.
Keep the binary, license and attribution files in each archive. Verify the
archive and installer on each published architecture. Refresh
[dependency notices](../DEPENDENCY-LICENSES.txt) when the locked graph changes.
Publish one immutable release per version only after owner approval; preserve
existing release tags. See [build handoff](../builds.md) for open checks.

### Browser account acceptance

`node tests/portal_team_browser.cjs /absolute/path/to/lauren` tests a fresh owner claim,
mandatory MFA, local model simulator, invitation and rotation, group limits and restart.
Use a disposable machine and a free loopback port 11434. It requires Playwright and Chromium
(`LAUREN_TEST_CHROMIUM` can point to a supplied executable). Existing bearer tests use the
explicit loopback-only `--private-bearer` flag; do not use it for shared deployments.

`node tests/portal_member_history_browser.cjs /absolute/path/to/lauren`
adds independent contexts for two members and multiple devices using the same
profile. It checks private conversation isolation, reload/restart without a
model call, permission revocation, rename/delete, and bounded opt-in context.
The team test also exercises an explicit Knowledge source and a user-level
tool restriction. Both tests simulate the model and use the same loopback
port; run them sequentially from a clean Linux environment.

For audit acceptance, run `node tests/portal_audit_browser.cjs /absolute/path/to/lauren`
sequentially with the other team browser suites. The fixture enrolls test
accounts and asserts SIEM schema, redaction, and authorization outcomes.
Run `python3 tests/audit_vector_mtls.py /absolute/path/to/vector` with
OpenSSL installed to exercise a local Vector receiver, trusted client,
untrusted certificate, wrong server hostname, and rejected plaintext.
These fixtures do not use a production SIEM.


For MCP settings acceptance, run
`node tests/portal_mcp_browser.cjs /absolute/path/to/lauren` with Playwright
resolvable from `NODE_PATH`. It uses disposable local owner/member accounts
and synthetic credentials; it must not contact a real MCP server. To repeat
in Firefox, set `LAUREN_TEST_BROWSER=firefox` and optionally point
`LAUREN_TEST_FIREFOX` at a compatible Playwright Firefox executable.
The browser settings fixture is not OAuth interoperability evidence: run
browser consent, token exchange, expiry, and a harmless scoped tool with a
dedicated authorized HTTPS issuer and MCP fixture before approving release.
