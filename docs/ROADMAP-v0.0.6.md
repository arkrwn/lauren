# Lauren v0.0.6: workspace tools

This milestone is separate from the v0.0.5 release gate. Rebase work on the accepted v0.0.5 result before opening the v0.0.6 PR; do not change v0.0.5 or deploy a partially tested slice.

| Area | Requested behavior | Release requirement |
| --- | --- | --- |
| Tasks | Astryx Dashboard summary, grouped task table, and IDE-style inspector with task detail, status and output. Reuse the File Explorer pattern for permitted task artifacts. | Uses real persisted task state, not demo counts. Preserve schedule, cancellation, reviewed restart recovery and explicit approval for actions. No host execution from task or agent UI. |
| Files | Separate File Explorer menu with tree, per-file preview, breadcrumbs and task artifact links. | Explicit operator-owned workspace root; no arbitrary host paths, symlinks, hidden application data or vault exports. Separate group grant and user-level deny; authorization on every operation. |
| Terminal | A separate, manually opened terminal in Files with step-up authentication. Not a task action, model tool or internet-facing API. | Off by default. Operator must explicitly enable an isolated private listener and distinct unprivileged OS account; owner is the only eligible role until isolated per-account UID/session support is independently reviewed. Verify passphrase without exposing it to the shell, expire and revoke the session on logout or disconnect, and audit session lifecycle without logging commands or secrets. Protected host access is not replaced by a pathname prefix. |
| Notes | Separate Notes menu; editable Markdown, internal links/backlinks, private notes and optional read-only Knowledge view or explicit copy. | Title/body always encrypted in SQLite; authentication gates decryption in memory and logout clears the UI. No separate passphrase for Notes, no plaintext export or automatic Knowledge ingestion. Scope by account and profile, including when different users share the same bot profile. |

## Authorization

- Group grants are default-deny. User restrictions can only narrow a group grant. No group-level host shell until the operator policy and OS isolation above are ready.
- Notes access never implies Knowledge access. Knowledge viewing/copying uses the existing source-specific Knowledge authorization; do not accept a client-supplied path or trust it as provenance.
- Browser route visibility is a usability aid, not enforcement. Re-read current session and grants server-side; explicit denial, expiration and revocation must work without reloading the page.
- Do not add a Node server or frontend build requirement to the Lauren binary. Inspect the official [Astryx template authoring guide](https://astryx.atmeta.com/docs/authoring) and adapt approved patterns for the embedded portal; keep attribution when copying source.

## Acceptance before release

Use disposable state and synthetic provider replies for release tests: owner and two members sharing a profile, denied group and individually blocked permissions, offline/signed-out/revoked sessions, no plaintext Notes in databases and temporary files, restart and backup/rollback, authorized Knowledge source selection, filesystem containment, mobile/desktop tasks and file navigation, and the private-terminal step-up/session lifecycle. No live deploy before the release candidate passes.

The four requested templates were exported from pinned `@astryxdesign/cli@0.7.19` and `@astryxdesign/core@0.7.19` (MIT) into an isolated scratch project for review. The portal uses native DOM adaptations, not the original React pages: dashboard metrics, grouped table, read-only IDE inspector, and task/file browser layouts. No npm runtime is added to Lauren.
