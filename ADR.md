# Lauren: handoff and decision record

Read this first if you are a person or an AI agent picking up work on Lauren.
It says what Lauren is, how it is built, which decisions were made and why,
what is finished and what is still open. Keep it current: when you change
behavior or make a decision, update the matching section in the same commit.

Last updated: 2026-12-13 (version 0.0.7 in development on `main`).

## 1. What Lauren is

Lauren is a self-hosted personal assistant for a Linux workstation or server.
One Rust executable gives:

- a browser workspace (the "portal") with Chat, Tasks, Notes, Files, a private
  Terminal and Settings,
- a terminal client (`lauren` commands),
- an optional messaging gateway for Telegram, Slack and WhatsApp.

Each assistant profile has its own model route, persona files, credentials
(in an encrypted Vault), memory and knowledge. The owner signs in with an
account (TOTP or passkey). Members can be invited with limited permissions.

The repository is public on purpose: https://github.com/arkrwn/lauren

## 2. Stack and layout

- Rust 2024 edition, one crate, Rust 1.95 or newer. Version in `Cargo.toml`.
- The portal frontend is plain JavaScript, CSS and HTML in `src/portal/`,
  embedded into the binary with `include_str!`. There is no Vite, no npm,
  no `package.json` and no build step for the frontend.
- Python scripts in `tests/` drive the built binary for integration tests.
  They are test tooling only, not part of the product.

```text
src/main.rs, cli_help.rs     Command routing and help
src/portal/mod.rs            HTTPS server, request gates, routing
src/portal/*.rs              Settings, accounts, notes, files, terminal, shares, audit
src/portal/index.html        The whole portal markup
src/portal/app/NN-*.js       Main portal logic, in ordered parts (see D13)
src/portal/workspace-*.js    Notes vault, File Explorer and related UI
src/portal/style.css         All portal styles
src/settings_store/          Validated TOML transactions (lauren.toml)
src/profile_state/           Memory, knowledge index, session state
src/provider.rs              Model provider adapters and fallback routing
src/daemon.rs, whatsapp/     Messaging gateway and channel adapters
src/vault.rs, backup.rs      Encrypted secrets and snapshots
docs/                        Setup, architecture, operations and roadmaps
tests/                       Python integration suites and browser scripts
.github/workflows/ci.yml     CI: the section 3 gate and cargo audit (D12)
.github/ISSUE_TEMPLATE/      Bug and feature forms; security goes private
CHANGELOG.md                 Changes per version, "Unreleased" on top
CONTRIBUTING.md              How outside contributors set up and send PRs
CODE_OF_CONDUCT.md           Contributor Covenant 2.1, short form
SECURITY.md                  Private reporting and past reviews
```

More detail: `docs/ARCHITECTURE.md`, `docs/SETUP.md`, `docs/MEMORY-KNOWLEDGE.md`,
`docs/ROADMAP-v0.0.7.md`.

## 3. Build and test

Run all of these before pushing. Tests use synthetic fixtures only.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
for f in src/portal/*.js src/portal/app/*.js; do node --check "$f"; done
python3 tests/owner_login.py target/debug/lauren
python3 tests/access_portal.py target/debug/lauren
python3 tests/portal_cli.py target/debug/lauren
python3 tests/portal_terminal_stream.py target/debug/lauren
python3 tests/automatic_memory.py target/debug/lauren
python3 tests/knowledge_models.py target/debug/lauren
python3 tests/provider_access.py target/debug/lauren
python3 tests/a2a_local.py target/debug/lauren
python3 tests/lauren_maintenance.py
```

Notes:

- Run tests as a normal user, not root. One unit test
  (`markdown_names_bypass_word_filter_only`) fails when the umask is loose,
  so use `umask 077` in a shared or root-owned checkout.
- Browser acceptance scripts (`tests/*browser*.cjs`) need Playwright and
  Chromium. See `docs/DEVELOPMENT.md`.

## 4. Working rules (from the owner)

These are standing rules. Follow them in every change.

1. No AI attribution anywhere: no `Co-Authored-By` lines for an AI, no
   "Generated with" lines, no AI signature in commits, pull requests, PR
   comments, code comments or docs.
2. No em dashes or en dashes anywhere (commits, branch names, docs, UI text,
   code). Use a comma, a colon, parentheses or a plain hyphen. Check with
   `git diff | grep '^+' | grep -cP '[\x{2013}\x{2014}]'` (must print 0).
3. Commit as the owner's identity and push straight to `main`. The owner
   asked for no pull requests and keeps only the `main` branch.
4. Never commit secrets. API keys go in the Vault or environment variables.
   Never print a key in logs or responses.
5. Do not add new runtime dependencies or a frontend build tool without the
   owner's agreement.
6. Keep handoff easy for any person or AI at any time: every change updates
   this file (decision or status), `AGENTS.md` when the way of working
   changes, and `CHANGELOG.md` under "Unreleased".
7. Tags and GitHub Releases are published only after the owner says yes.

## 5. Decisions

Each entry: the decision, then why.

**D1. One binary with an embedded portal.** The portal is plain files
embedded at compile time. Why: one artifact to install, no separate frontend
process, nothing to keep in sync between two build systems.

**D2. Strict Content Security Policy.** `default-src 'none'; script-src 'self';
style-src 'self'; img-src 'self' blob:; connect-src 'self'`. No inline scripts
or style attributes in markup. Styles that change at runtime go through the
CSSOM (`element.style.setProperty`) or data attributes plus CSS. Why: the
portal holds credentials and a terminal, so script injection must be hard.

**D3. Request gates in a fixed order** (`handle_request` in
`src/portal/mod.rs`): host check, query strings rejected with 403,
Cloudflare Access JWT check in proxy mode, GET serves only static and share
routes, POST needs a matching Origin, authorization and JSON, then the owner
or member session check. Why: every route is protected the same way and a
new route cannot skip a gate by accident.

**D4. Cloudflare Access JWT verification.** When the portal runs behind
Cloudflare Access, Lauren verifies the Access token itself instead of
trusting a header. Why: a misconfigured proxy must not open the portal.

**D5. Notes are Markdown files in the profile workspace.** Notes work like
an Obsidian vault on the whole workspace: folder tree, tabs, `[[links]]`,
backlinks, tags, daily notes, templates, graph view. Why: the owner wants
plain `.md` files they can also use outside Lauren.

**D6. The `Private` folder is encrypted.** Notes under `Private/` are
encrypted at rest. Their keys are included in backups and checked by
`lauren doctor`. Private notes cannot hold pictures and cannot be shared.

**D7. Pictures in notes** are saved under `Attachments/` (up to 4 MiB each)
and shown with `![[path]]` embeds through blob URLs. Why: keeps the vault
portable and works under the CSP.

**D8. Read-only share links for notes.** Owner only. A link is 32 random
bytes; only its SHA-256 hash is stored (`note-shares.json`, mode 0600).
Expiry 1 hour, 1 day or 7 days, at most 200 links. The note is read live at
view time, front matter is stripped, and moving or encrypting the note stops
the share. Viewers still pass Cloudflare Access in proxy mode. Creating and
removing links is audited.

**D9. Private terminal.** xterm.js in the browser over a WebSocket to a
separately privileged loopback worker, gated by a fresh MFA check.

**D10. Settings storage.** Profile settings live in `lauren.toml` through
`settings_store` and every write carries the last read `revision`, so a stale
editor is rejected. Fallback routes, voice, System One, skills, MCP and
knowledge models each have their own save button and endpoint. Appearance
(theme, font, text size) is saved per browser in `localStorage`, not on the
server. Leaving a Settings page drops edits that were not saved, so a page
always reopens showing saved values.

**D11. Brain Map** (Settings, Memory and knowledge, Brain Map tab) is drawn
client side as SVG: a root node, three clusters (facts, assumptions,
knowledge), 12 memory records and 24 knowledge sources per page. Dotted lines
mean shared words only, not verified relationships.

**D12. CI runs the local gate; releases stay manual.** On 2026-12-13 the
owner asked for CI again. `.github/workflows/ci.yml` runs the section 3
gate (format, Clippy, build, unit tests with `umask 077`, portal script
checks and the Python suites) and `cargo audit` on every pull request and
push to `main`. It uses synthetic fixtures and no secrets, and has only
read access. It does not build, tag or publish releases: that stays a
manual step with the owner's approval (`docs/RELEASE-PROCESS.md`). Still
run the gate locally before pushing, because CI only reports after the
push. Browser acceptance (Playwright) is not in CI yet. The workflow uses
GitHub's own `actions/checkout` and `actions/cache` by version tag;
pinning them to commit hashes is a possible hardening step.

**D13. `app.js` is split at build time, not in the browser.** The main
portal script lives in `src/portal/app/` as ordered parts:
`01-core` (theme, Settings shell, routing, api helpers), `02-mcp`,
`03-profile` (bot list, profiles, setup wizard, credentials), `04-models`
(skills, System One, fallback), `05-channels` (Telegram, WhatsApp),
`06-chat`, `07-tasks` (tasks, skill learning), `08-memory` (memory,
knowledge, studio, Brain Map, references), `09-operations` (webhook,
gateway), `10-accounts` (owner, team, account security) and
`11-inspector` (bot inspector). `mod.rs` serves `/app.js` as
`concat!(include_str!(...))` of the parts in name order, so the browser
still gets one classic script with the same globals and load order.
Separate `<script defer>` files were rejected: function hoisting would no
longer cross files and network work could run between scripts. Rules:
each part starts and ends on a whole top level statement, `"use strict"`
stays only at the top of `01-core.js`, a new part needs a new line in
the `concat!` list, and the tests that read the script
(`tests/chat_tab_unlock.cjs`, `tests/access_browser.cjs`) join the parts
in name order the same way.

**D14. Only `Private`, spelled exactly, is the encrypted folder.** Sealing
checks the first path part against `Private` with case. Another spelling
such as `private` is an ordinary folder, so Lauren refuses to create one
and refuses to write, upload or move anything new into one
(`workspace_seal::looks_private`, `workspace_files::new_entry`). A folder
with that spelling made outside Lauren stays readable, so its files can be
moved out. Note sharing already treats every spelling as private.

## 6. Status

### Done (on `main`)

- Chat with streaming, fallbacks, decision checks, Chat searching Notes,
  saving a reply to a note.
- Notes vault (D5 to D8), File Explorer with upload, download and previews.
- Private terminal (D9).
- Owner accounts with TOTP and passkeys, team members and groups.
- Cloudflare Access JWT verification (D4).
- Settings audit (2026-12-13):
  - Unsaved edits on Appearance, Voice and System One are dropped when you
    leave the page.
  - Appearance preview follows the form before you save.
  - Settings search covers more words (for example "brainmap", "2fa",
    "speech"), and Enter opens the first match.
  - Each Settings category reopens on the last page used in it.
  - Temporary chat mode shows a message when turned on or off.
  - Local Knowledge model settings check port and name before saving.
  - Brain Map: pinch zoom on touch screens, keyboard pan and zoom, rings that
    match where nodes sit, cluster counts, and the selected node's lines are
    highlighted.
  - Memory tabs and Brain Map details restyled to match the Settings sub
    navigation.
- `app.js` split into 11 parts under `src/portal/app/`, joined at build
  time into the same `/app.js` (D13). The served script is byte for byte
  the one from before the split.
- Security review (2026-12-13), by hand, of the private terminal, notes and
  secrets vaults, backup and restore, owner login with TOTP and passkeys,
  member login, note sharing and Access JWT checks. One low issue was
  fixed (D14). Findings and accepted trade offs are in
  `docs/SECURITY-REVIEW-2026-12.md`. The automated multi agent scanner
  could not run in that session, so this is not an independent review.
- Open source readiness (2026-12-13): `CHANGELOG.md`, `CONTRIBUTING.md`,
  `CODE_OF_CONDUCT.md`, issue forms that send security reports to private
  reporting, and CI on pull requests and `main` (D12).

### Not done or not verified

- The portal UI has not been checked in a real browser by the agents that
  built the recent work. No headless browser was available. Run the
  Playwright browser scripts or check by hand before a release.
- macOS has build instructions but no end to end coverage.
- Live channel acceptance (real Slack, Telegram, WhatsApp accounts) is the
  owner's manual step, see `docs/DEVELOPMENT.md`.
- 0.0.7 is not tagged or released. `CHANGELOG.md` has its notes. The plan
  is a `v0.0.7-rc.1` prerelease with a Linux x86_64 archive and
  `SHA256SUMS`, named the way `install.sh` expects, once the owner agrees.
  No GitHub Release exists yet for any version, so `install.sh` (default
  `v0.0.4`) cannot download anything today; the README installs from
  source with `cargo install`.
- There is no Linux ARM64 or macOS archive. Building them needs those
  machines or a cross toolchain.

### Possible next steps

- Run the browser acceptance scripts against the Settings, Notes and Brain
  Map changes and fix what they find.
- Add browser tests for Settings page logic (save, reload, revert).
