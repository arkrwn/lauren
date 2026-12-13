# Changelog

All notable changes to Lauren are listed here, newest first. Versions follow
[SemVer](https://semver.org/). Before 1.0, a patch version can still add
features. Release steps are in [docs/RELEASE-PROCESS.md](docs/RELEASE-PROCESS.md).

## Unreleased

Nothing yet.

## 0.0.7 (release candidate)

### Added

- Notes vault on plain Markdown files in the workspace, with search, tags,
  pins, daily notes, templates, version history and Markdown export.
- Notes in the `Private` folder are encrypted on disk and shown with lock
  marks in Notes and Files.
- Graph view of how notes link to each other, and backlinks.
- Paste or drop pictures into notes and see them in the preview.
- Read only share links for notes. Private and encrypted notes cannot be
  shared.
- Chat can search Notes for a turn and show which notes it used. A reply
  can be saved to a new note or to today's daily note.
- File Explorer that can create, rename, move, upload, download, preview
  pictures, zip a folder and search inside files, with a trash.
- Private terminal: an xterm.js emulator over WebSocket to a local Linux
  shell, opened only by the owner with password and a fresh TOTP code.
- Cloudflare Access JWT checks in the portal when `--access-team` and
  `--access-aud` are set.
- Private Tasks, Files and Notes workspace for each profile, encrypted
  member tasks and WhatsApp reply modes with temporary handoff.
- Local audit spool in a SIEM friendly JSON Lines format.
- Notes keys are included in backups and checked by `lauren doctor`.
- `ADR.md` and `AGENTS.md` so people and agents can pick up the project.
- `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md` and issue templates, with
  security reports sent to private reporting.
- Security review notes in `docs/SECURITY-REVIEW-2026-12.md`.

### Changed

- Settings: unsaved edits are dropped when leaving a page, the Appearance
  preview follows the form, search covers more words, each category
  reopens on its last page, and Brain Map gained touch and keyboard zoom.
- The main portal script is kept in ordered parts under `src/portal/app/`
  and joined into one `/app.js` at build time.
- CI runs the local test gate and `cargo audit` on every pull request and
  push to `main`. Releases stay manual.

### Fixed

- Another spelling of the Private folder, such as `private`, is refused,
  because only `Private` is encrypted.
- Member query lifetime, and `p521` upgraded for RUSTSEC-2026-0662.
- Channel receipt locks are released cleanly on shutdown.
- Terminal input is queued while browser polling is active.

## 0.0.5-rc.1 (2026-12-09)

- Workspace enhancements and a secure SIEM audit spool.
- Serde 1.0.229, which was yanked, replaced with 1.0.230.

## 0.0.4 (2026-12-06)

- Browser first owner setup with TOTP and passkeys, and scoped team
  accounts with isolated conversations.
- Provider catalog, model discovery and streaming, with credentials kept
  in the encrypted vault.
- Chat workspace with previews, attachments, prompt editing, encrypted
  archives and token usage reported by the provider.
- Memory and Knowledge studio with an interactive map, local SQLite memory
  and reviewed learning.
- Telegram, Slack and WhatsApp linking, with replay and reconnect handling.
- Profile tasks with schedules, a Prepared workspace and restart recovery.
- Backup and verified restore, `lauren doctor`, and native packaging with
  dependency license notices.

## 0.0.3 (2026-12-02)

- First tagged build: Slack and Telegram baseline, provider streaming,
  encrypted profile credentials, chat previews and a trial installer.
