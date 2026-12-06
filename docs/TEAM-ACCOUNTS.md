# Browser setup, invitations, and groups

## First run

Run `lauren setup`. Open the private claim link, choose an owner username and
password, and enroll your authenticator. The claim is one-time. After the first
account exists, the same site opens its normal sign-in page. Finish the model,
Vault, profile and optional channel setup in the browser. The owner's
authenticator is required before access to settings or workspace data.

Do not copy credentials into support, logs, issue reports or profile backups.
The owner password is separate from the Vault passphrase.

## Invite someone

1. Open **Settings → Sign-in & security → Users and groups**.
2. Create a group, choose the profile it can use, and grant **Chat** and/or
   **Search shared knowledge**. No box means no shared capability. Use a
   dedicated profile for knowledge you intend to share.
3. Create a username in that group. Share the generated 24-hour temporary
   password privately. Lauren only shows it once.
4. The invited person opens the normal sign-in page. They must replace the
   temporary password and verify TOTP before opening their shared workspace.
   The initial password cannot be reused after rotation.

The owner can assign or edit a group, disable/re-enable a user, issue a new
temporary password, or exempt an already enrolled member from MFA. Changing
group membership, MFA policy, or account state revokes the affected sessions.
A reset requires password rotation and MFA enrollment again. Members cannot
alter group roles, access owner APIs, or disable their own factor.

Shared Chat uses the assigned model only, with no owner's memory, history,
persona, rules, files, tools, decision hooks or fallback models. The owner is
responsible for charges on an explicitly shared API profile. Chat is capped at
60 requests per member per clock hour, plus a service-wide concurrency limit.
Personal subscription presets with explicit individual-use restrictions are not
shared. Search only exposes results from the chosen shared knowledge index.

## Verified Access reverse proxy

The server operator configures HTTPS and the verified private Unix socket as
described in [Setup](SETUP.md). For a fresh remote deployment, add
`--team-accounts --owner-accounts PRIVATE_DIR --owner-totp-key PRIVATE_FILE`
and `--owner-bootstrap-key PRIVATE_FILE` for the first claim. Keep the
32-byte hex bootstrap code private. The owner can enter it directly in the
browser or use a private `https://YOUR_ORIGIN/#claim=CODE` link. The fragment
is not sent in the initial HTTP request and is removed from the address bar.
No owner or member needs shell access. The deployment operator still needs to
secure the origin, provision the site, and control changes to the edge policy.

Cloudflare Access is independent of Lauren's accounts. A new person must also
be eligible for the configured Access policy before reaching Lauren. Creating a
Lauren account does not grant edge access or change Access policy. The same
authorized browser can sign out of Lauren and sign in as an invited user; the
member sign-out does not sign out of the edge.

## State, backups, and recovery

- The account SQLite database and its MFA encryption key are private server
  state outside portable profiles. Back up both together, separately from
  profile exports, while the service is stopped.
- Passwords are salted and hashed, session tokens are stored as digests,
  authenticator seeds are sealed with an installation key, and cookies use
  Secure, HttpOnly and SameSite=Strict.
- Enrollment sessions last 15 minutes and cannot use workspace APIs. The final
  session lasts up to eight hours. Authenticator codes cannot be replayed in
  the same or an earlier step. A lost authenticator is not reset anonymously.
- Use a dedicated authorized host recovery process for a locked owner. Invited
  accounts can be recovered by the owner from the portal. Existing
  owner-only deployments can keep their current sign-in mode until they
  opt into team accounts. Do not expose the legacy bearer-only test mode.
