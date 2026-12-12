# Browser setup, invitations, and groups

## First run

Run `lauren setup`. Open the private claim link, choose an owner username and
password. The claim is one-time and returns you to the sign-in page without
creating a signed-in session. Sign in to set up the model, Vault, profile and
optional channels in the browser. In **Settings → Account**, add an
authenticator from its QR code or register a passkey. Owner workspace access
does not require enrollment, but managing users and groups does require an
enrolled factor. After enrollment, sign-in verifies the password before
asking for the second factor.

Do not copy credentials into support, logs, issue reports or profile backups.
The owner password is separate from the Vault passphrase.

## Invite someone

1. Open **Settings → Users and Groups**.
2. Create a group, choose one saved profile and explicitly grant **Chat**,
   **Search only selected knowledge sources**, and/or individual tools.
   To share knowledge, paste exact indexed source paths, one per line (for
   example `/portal/handbook.md`). No directories, wildcards or implicit
   full-profile access. No selected source means no shared documents.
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
shared. Search runs in the chosen profile's local lexical index and returns
only the selected source paths. Embedded/reranking model services are not
used for member search. Updates at an allowed source path are shared; edit
the grant when you no longer intend to share that source. Review pre-existing
groups after upgrading: their old Knowledge checkbox does not share any
document until the owner explicitly selects sources.

## Member conversations and tools

- Member conversations are saved in server-local, permission-restricted
  SQLite, scoped by installation, member, and profile. Members can reopen,
  rename or delete their own conversations across browsers and restarts.
  The owner UI does not expose their transcripts. An operating-system
  administrator with access to the data directory is outside this boundary;
  the database is not encrypted by Lauren. History keeps up to twelve
  conversations per member and profile, with up to 30 completed turns and
  128 KiB per conversation. Individual stored replies have a 16 KiB limit;
  clipped and omitted history is indicated in the browser.
- Reopening or refreshing a saved conversation does not run inference.
  Chat is stateless by default. A member can opt into sending a bounded
  amount of their own recent conversation in the next model request (up to
  two completed prompt/reply pairs, totaling at most 4 KiB).
  Switching groups or profiles does not move old conversations across
  profile boundaries. Deleting is separate from revoking access.
- **Text statistics** and **Format JSON** are the current member tools.
  They accept member-supplied text, run locally, and do not send prompts
  or credentials to a model, call the network, read files, or execute
  commands. Tools are off by default. A group's allowlist is the ceiling;
  per-user restrictions can only remove access. Both are enforced on the
  server and changes revoke the affected sessions. There is no member
  access to the owner's shell, MCP or external actions.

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
- Workspace permissions are Notes, Files, Edit files and Tasks. Edit files
  lets a member create, change, move and delete files in the profile
  workspace and in the Notes vault; without it Files and the vault are read
  only. Notes shows the shared Markdown vault to members with Files, and their
  own encrypted private notes to members with Notes. Blocking Edit files for one
  user works like the other per-user blocks. Changing any of these revokes the
  affected sessions.
- Enrollment sessions last 15 minutes and cannot use workspace APIs. The final
  session lasts up to eight hours. Authenticator codes cannot be replayed in
  the same or an earlier step. A lost authenticator is not reset anonymously.
- Use a dedicated authorized host recovery process for a locked owner. Invited
  accounts can be recovered by the owner from the portal. Existing
  owner-only deployments can keep their current sign-in mode until they
  opt into team accounts. Do not expose the legacy bearer-only test mode.
