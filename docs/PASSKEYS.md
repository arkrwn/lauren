# Optional owner passkeys

The optional `--owner-passkeys` flag enables these routes for the single
Lauren owner. It does not change or replace the existing Cloudflare Access
gate. See [Setup](SETUP.md#owner-password-authenticator-and-passkey).

## Trust and enrollment

- Keep Cloudflare Access, the private connector/origin socket, owner-only access,
  and exact HTTPS request Origin checks. The RP ID should be the specific public
  hostname (for example `bot.rie.my.id`), with the exact configured HTTPS origin
  `https://bot.rie.my.id`. Never derive either value from forwarded headers.
  For test fixtures use `https://localhost:<port>` with a separate credential.
- An already signed-in owner starts enrollment with a fresh password
  confirmation and any enrolled TOTP code. Do not accept a passkey supplied by the browser as authority
  to enroll; authenticate the current cookie and bind the enrollment attempt to
  that session's digest. Revalidate that session, its recent authorization, and
  owner state before saving. Password confirmation must not create a session
  or bypass the existing attempt limit, KDF limit, or local-recovery rules.
- Registration requests a discoverable credential (`residentKey: required`,
  `requireResidentKey: true`), `userVerification: required`, and `attestation: none`.
  The library checks the creation response; Lauren then asks for a second
  touch via a no-ID assertion before making the credential usable for login.
  This separate assertion ensures a credential that cannot be discovered will
  not replace any active access method. An existing password remains usable.
- For desktop Bitwarden, choose Bitwarden when the browser offers where to
  save the credential. Bitwarden must be installed, enabled for passkeys, and
  unlocked as its own policies require. The site cannot require a Bitwarden
  client, suppress provider UI, or promise that Bitwarden will never request
  its own PIN or biometric check.

## Login and storage

- A **Sign in with passkey** button starts a challenge with no username input
  and no credential allow-list. Use `navigator.credentials.get({publicKey})`
  for an explicit picker. Do not forward the library's conditional mediation
  unless deliberately building browser autofill. Secure-context browser APIs
  `PublicKeyCredential.parseCreationOptionsFromJSON`,
  `parseRequestOptionsFromJSON`, and `credential.toJSON()` handle binary
  fields. Older browsers without these APIs should use the password path.
- Bind the attempt to a separate cryptographically random 32-byte
  `__Host-` pre-auth cookie (`Secure; HttpOnly; SameSite=Strict; Path=/`),
  not to a client-provided ID alone. Consume eligible options on use, expire
  in two minutes, and fail closed across restarts. Rate-limit both endpoints
  and keep global state bounded. Do not send challenge state or tokens to logs.
- Store one stable opaque user-handle UUID for the installed owner and a
  single active credential. Check the
  assertion's returned user handle and credential ID against the enabled
  owner and active credential row. Store public WebAuthn credential material
  and its metadata only; no authenticator private key, PIN, Vault password, or
  browser-session token belongs in this table.
- Use the private owner authorization SQLite database, not profile settings,
  backups, challenge JSON, or browser storage. A transactional schema upgrade
  adds the stable 16-byte handle and a single versioned credential slot.
  Treat passkey JSON as opaque library-owned data and permit only trusted DB
  reads/writes.
- On successful verification, compare the stored row to the version verified
  and atomically persist monotonic credential updates, re-check revocation
  and owner enablement, then issue a fresh normal `__Host-LaurenSession`.
  Use the library's counter/backup-eligibility checks; some synced
  authenticators legitimately return zero. Don't exempt an owner who is
  administratively disabled, and don't increment password-failure strikes
  for invalid WebAuthn assertions. Never program a direct update that silently
  re-enables a locked account.
- A replacement becomes active only after its activation assertion passes.
  Keep the local service-owner recovery pathway and password login. Removal
  requires current password and any enrolled TOTP; it revokes older sessions.
  Removing a provider-side passkey cannot recover Lauren or unlock the Vault.
  Backup/restore of portal auth is an explicit private operator operation;
  profile restore does not import or re-enable owner credentials.

## Dependency and validation

Use `webauthn-rs = { version = "=0.6.2", default-features = false, features = ["conditional-ui"] }`
(MPL-2.0; preserve dependency notices). The isolated dependency tree for this
release uses the pure-Rust crypto-glue backend, not OpenSSL. Recheck the root
application dependency tree and package builds. Do not enable the challenge-state
serialization or credential-internals danger features. To prepare the lock:

```sh
cargo add webauthn-rs@=0.6.2 --no-default-features --features conditional-ui
cargo check --locked
```

Use Chromium DevTools `WebAuthn.enable` and `WebAuthn.addVirtualAuthenticator`
with `protocol: ctap2`, `transport: internal`, `hasResidentKey: true`,
`hasUserVerification: true`, `isUserVerified: true`, and
`automaticPresenceSimulation: true` in a clean, isolated browser test.
Confirm the credential is resident, login from a signed-out session without
a username/password, and normal logout. Cover expired, consumed, or
wrong-browser challenges, revoked credential and owner, cross-origin
rejection, UV failure, and password/local recovery. These results do not
verify actual Bitwarden prompts or Firefox/Safari/mobile behavior. A dedicated
user-approved account with Bitwarden installed is needed for that check;
never enroll a real passkey during automated verification.

Primary references: [W3C WebAuthn](https://www.w3.org/TR/webauthn-3/),
[webauthn-rs](https://docs.rs/webauthn-rs/0.6.2/webauthn_rs/),
[Chrome DevTools Protocol](https://chromedevtools.github.io/devtools-protocol/tot/WebAuthn/),
and [Bitwarden passkey support](https://bitwarden.com/help/storing-passkeys/).

In team mode, first enroll the owner authenticator via browser setup. An owner can
then add a verified passkey for later sign-ins. Invited group members use mandatory
TOTP by default; owner WebAuthn credentials never authenticate a member. See
[team accounts](TEAM-ACCOUNTS.md).
