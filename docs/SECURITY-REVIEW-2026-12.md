# Security review, December 2026

A manual code review of the parts of Lauren that guard owner access and
private data. It was done by reading the code and running the existing
tests. No automated scanner or outside reviewer was involved, so treat it
as a maintainer review, not an independent audit.

Report vulnerabilities privately as described in `SECURITY.md`.

## Scope

| Area | Files |
| --- | --- |
| Private terminal | `src/portal/terminal.rs`, `src/portal/local_pty.rs`, terminal routes in `src/portal/mod.rs` |
| Owner login, sessions, TOTP | `src/portal/account_auth.rs`, `src/portal/owner_totp.rs` |
| Passkeys | `src/portal/owner_passkey.rs` |
| Team member login | `src/portal/team_auth.rs` |
| Cloudflare Access JWT | `src/portal/access_jwt.rs` |
| Secrets vault | `src/vault.rs` |
| Notes vault and Private folder | `src/portal/workspace_notes.rs`, `src/portal/workspace_seal.rs`, `src/portal/workspace_files.rs` |
| Note share links | `src/portal/note_share.rs` |
| Backup and restore | `src/backup.rs` |

## What was checked and held up

- **Terminal.** Served only on the local loopback listener, with the audit
  spool active, forwarded headers refused and the exact Origin required.
  Opening needs an owner session plus the password and a fresh TOTP code.
  One session at a time, bound to the login that opened it, and ended
  within seconds when the session is revoked or expires. The shell never
  runs as root and starts with a cleared environment, so Lauren's own
  secrets are not inherited.
- **Owner login.** TOTP codes cannot be replayed (the last used step is
  stored and must increase). Cookies are `Secure; HttpOnly;
  SameSite=Strict`. Sessions are stored only as digests.
- **Passkeys.** Built on `webauthn-rs`. The RP ID and origin come from
  configuration, never from request headers. Each ceremony is bound to the
  session or a pre-login cookie, expires after 120 seconds, can be used
  once, and is limited per binding. User verification and discoverable
  credentials are required. The signature counter is updated through the
  library and committed with the session.
- **Member login.** Unknown users cost the same password work as known
  ones. Three failures lock the member and drop their sessions.
- **Access JWT.** Only RS256, no `crit` header, key id required, audience,
  issuer, expiry, not-before and issued-at checked with a small leeway.
  Unknown key ids trigger at most one key refresh per interval.
- **Secrets vault.** ChaCha20-Poly1305 with a key from PBKDF2-SHA256
  (600,000 rounds) and a random salt and nonce per write. The file must be
  owner only, single link and not a symlink. Writes are atomic and refuse
  a vault that changed underneath them.
- **Notes vault.** Each note row is sealed with its id and revision in the
  associated data, so rows cannot be swapped or rolled back silently.
- **Workspace files.** Every path is opened step by step from a directory
  descriptor without following symlinks; hard links and unsafe modes are
  refused.
- **Share links.** Tokens are stored hashed. Notes in `Private` and sealed
  notes cannot be shared, and unknown, expired and removed links all give
  the same answer.
- **Restore.** Every snapshot path must be relative with plain parts, is
  opened without following symlinks, and must match its recorded checksum.
  `.env` style files are refused.

## Fixed

- **Low: other spellings of the Private folder.** Only `Private` with a
  capital P is encrypted. A folder named `private` looked the same in the
  explorer but kept notes in plain text. Lauren now refuses to create such
  a folder or put anything new in one (ADR D14). Test:
  `refuses_new_entries_under_other_spellings_of_private`.

## Accepted trade offs

- **Member lockout.** Anyone who knows a member's username can lock that
  member after three wrong passwords. The owner unlocks them. This is
  intended: it stops guessing at the cost of a nuisance.
- **Private file seal does not bind the path.** A sealed file's associated
  data holds the format and key id, not its path, so someone with write
  access to the workspace disk could swap two sealed notes. Reading still
  needs the key, and an attacker with that disk access already has more
  direct options.
- **Linux only for the terminal and safe file walking.** Other systems
  refuse these features instead of running them without the same checks.

## Not covered

- Channel adapters (Telegram, Slack, WhatsApp), MCP and provider code.
- The portal JavaScript, beyond what the server enforces.
- Dependency code. `cargo audit` reported no known vulnerabilities on
  2026-12-13.
