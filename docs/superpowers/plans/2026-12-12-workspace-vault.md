# Workspace vault Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Store Notes as Markdown files in the profile workspace and make the File Explorer able to create, edit, move and trash files there.

**Architecture:** `workspace_files.rs` gains descriptor based write operations next to the existing read path. A new `workspace_vault.rs` indexes Markdown files for the Notes view (tags, pins, links, search). `workspace_portal.rs` routes new ops under `workspace/files` with a new `files_write` permission for writes. The two browser modules are rebuilt on top of those ops.

**Tech Stack:** Rust 2024, rustix, ring, serde, hyper; plain browser JavaScript under the portal CSP.

**Spec:** `docs/superpowers/specs/2026-12-12-workspace-vault-design.md`

## Global Constraints

- Editable and previewable size limit: 256 KiB, UTF-8 text, existing text extensions only.
- Vault index caps: 2000 Markdown files, depth 16, 32 MiB of text per request.
- New permission name `files_write`, mask bit 8. Owner always has every permission.
- Deleted entries go to `.trash/` in the workspace root. No permanent delete from the portal.
- Revision is lowercase hex SHA-256 of the file bytes.
- No inline styles, no new third party scripts (CSP `style-src 'self'`, `script-src 'self'`).
- No AI attribution and no em-dashes in code, docs, commits or PR text.

## Review Focus

- Concurrent edit from two tabs: second save must get 409, not overwrite. Test: `write_rejects_stale_revision`.
- Rename onto an existing name or into its own subfolder must fail without moving anything. Test: `rename_refuses_existing_target_and_own_descendant`.
- A symlink or hardlink planted in the workspace must not be written through or trashed. Test: `write_refuses_symlink_and_hardlink_targets`.
- A note named with a sensitive word ("Token leak.md") must be listed while `token.txt` stays hidden. Test: `markdown_names_bypass_word_filter_only`.
- A member with only `files` must get 403 on every write op. Covered in `tests/owner_login.py` member checks and the permission unit test.

---

### Task 1: Write operations in `workspace_files.rs`

**Files:** Modify `src/portal/workspace_files.rs`

**Interfaces:**
- Produces on `WorkspaceFiles`:
  - `read(&self, rel: &str) -> Result<Document>` where `Document { path, text, revision }` (replaces `preview`, `Preview` kept as alias of the reply shape).
  - `write(&self, rel: &str, text: &str, expected: Option<&str>) -> Result<Document>`; `expected=None` means create only.
  - `mkdir(&self, rel: &str) -> Result<()>`
  - `rename(&self, from: &str, to: &str) -> Result<()>`
  - `trash(&self, rel: &str) -> Result<String>` returning the trash entry name.
  - `trash_list(&self) -> Result<Vec<TrashEntry>>`, `TrashEntry { id, original, kind, trashed_at }`.
  - `restore(&self, id: &str) -> Result<String>` returning the restored path.
  - `Entry` gains `editable: bool`; `Listing` unchanged.
  - Error type `Conflict` for revision mismatch and existing targets.
  - `pub(super) fn is_markdown(name: &str) -> bool`.

- [ ] Tests: `write_creates_updates_and_reports_revision`, `write_rejects_stale_revision`, `write_refuses_symlink_and_hardlink_targets`, `rename_refuses_existing_target_and_own_descendant`, `trash_and_restore_round_trip`, `markdown_names_bypass_word_filter_only`, `write_refuses_hidden_and_sensitive_new_names`.
- [ ] Implement with `openat` (`O_CREAT|O_EXCL|O_NOFOLLOW`, mode 0600), `fsync`, `renameat` / `renameat_with(RENAME_NOREPLACE)`, `mkdirat` mode 0700. Trash ids are `<unix-millis>-<6 hex>-<leaf>`; original path stored in a sibling `<id>.origin` file inside `.trash`.
- [ ] `cargo test --lib workspace_files` passes, commit.

### Task 2: Vault index in `workspace_vault.rs`

**Files:** Create `src/portal/workspace_vault.rs`, register in `src/portal/mod.rs`.

**Interfaces:**
- Consumes: `WorkspaceFiles::walk_markdown(&self, max_files, max_bytes) -> Result<(Vec<(String, String)>, bool)>` added in this task to `workspace_files.rs`.
- Produces: `index(files: &WorkspaceFiles) -> Result<Vault>`; `Vault { notes: Vec<NoteInfo>, tags: Vec<TagCount>, truncated: bool }`; `NoteInfo { path, title, folder, tags, pinned, links: Vec<Link> }`; `Link { target, resolved: Option<String> }`; `search(files, query, tag, pinned_only) -> Result<Found>` with `Hit { path, title, snippet }`; `resolve(notes: &[NoteInfo], from: &str, target: &str) -> Option<String>`; `front_matter(text) -> (Vec<String> tags, bool pinned, body_offset)`.

- [ ] Tests: `parses_front_matter_and_inline_tags`, `resolves_links_like_obsidian`, `search_matches_title_and_body_with_snippet`, `index_reports_truncation`.
- [ ] Implement, run `cargo test --lib workspace_vault`, commit.

### Task 3: Routes, permission, audit

**Files:** Modify `src/portal/workspace_access.rs`, `src/portal/team_auth.rs`, `src/portal/workspace_portal.rs`, `src/portal/audit.rs`, `src/portal/app.js` (permission labels).

**Interfaces:**
- `Permission::FilesWrite` serialized `files_write`, bit 8.
- `TeamStore::workspace_grants(token, profile) -> Result<Option<Vec<Permission>>>` (owner gets all).
- `FilesAction` adds `Write, Mkdir, Rename, Trash, TrashList, Restore, Vault, Search`; request gains optional `text`, `revision`, `to`, `id`, `query`, `tag`, `pinned`.
- `list` reply adds `writable: bool`.
- Audit route `/api/workspace/files` maps write ops to `workspace.file.write|mkdir|rename|trash|restore` with `required=true`; read ops are not recorded.

- [ ] Unit test: extend `permissions_default_deny_and_user_rules_can_only_narrow` for `FilesWrite`; audit classify test for each write op.
- [ ] Extend `tests/owner_login.py`: owner write, conflict 409, rename, trash, restore, vault, search; files only member gets 403 on write.
- [ ] Run all Rust tests and `owner_login.py` as `tester`, commit.

### Task 4: File Explorer UI

**Files:** Rewrite `src/portal/workspace-files.js`; styles in `src/portal/style.css`.

- [ ] Tree with lazy loading, `role="tree"`, arrow key navigation, filter box, viewer with Markdown render and code line numbers (CSS counters), copy path, edit mode with save and conflict message, new file, new folder, rename, delete to trash, Trash view with restore. Write controls hidden unless `writable`.
- [ ] Update `tests/portal_v006_workspace_browser.cjs` selectors. Syntax check with `node --check`. Commit.

### Task 5: Notes UI

**Files:** Rewrite `src/portal/workspace-notes.js`; `src/portal/style.css`; `src/portal/app.js` (member visibility uses `notes` or `files`).

- [ ] Sidebar tree, search, tags, pinned, private encrypted section with move to vault; tabs; Source, Visual, Preview modes; properties row; autosave; wikilink autocomplete and clickable links; backlinks, outgoing links and outline; quick switcher on Ctrl+O.
- [ ] Update `tests/portal_v007_notes_browser.cjs` mock for the new ops. `node --check`. Commit.

### Task 6: Docs and release notes

**Files:** `docs/SETUP.md`, `docs/TEAM-ACCOUNTS.md`, `docs/ROADMAP-v0.0.7.md`.

- [ ] Document `files_write`, plaintext at rest, `.trash`, Obsidian compatibility, member sharing, rollback. Commit, then fmt, clippy, full tests, push, draft PR.
