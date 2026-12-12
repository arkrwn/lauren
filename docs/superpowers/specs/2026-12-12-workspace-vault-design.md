# Workspace vault: Markdown notes and a writable File Explorer

## Intent

The owner wants Notes to work like Obsidian and the File Explorer to be
useful for real work. Notes become plain `.md` files in the profile
workspace, so the same folder can be opened in Obsidian or any editor, and
the File Explorer can create, edit, rename and delete files anywhere in that
workspace.

## Decisions from the owner

- Notes are stored as `.md` files in the workspace, not in the encrypted
  database.
- The File Explorer can write anywhere in the profile workspace, not only in
  a notes folder.

## Calls made during design

- Writing needs a new workspace permission, `files_write`. The owner always
  has it. Members only get it when a group grant includes it. The existing
  `files` permission stays read only, so no existing grant gains write access.
- The vault is the profile workspace (`LAUREN_FILES_ROOT/<profile>`). It is
  shared by everyone with Files access to that profile. Notes in it are not
  private per account.
- The old encrypted notes stay private and keep working under the `notes`
  permission. The Notes view lists them in a "Private (encrypted)" section
  with a "Move to vault" action. Moving writes the `.md` file first and only
  deletes the encrypted note after the write succeeds.
- Deleting moves the entry into `.trash/` in the workspace root, like
  Obsidian. The Explorer can list and restore trashed entries. Nothing is
  removed permanently from the portal.
- Only text files (the existing preview types) up to 256 KiB can be edited.
  Other files stay view only. No upload in this change.
- The sensitive name filter (`token`, `secret`, `config` and similar) no
  longer hides `.md` and `.markdown` files, so a note titled
  "Token leak pentest" is visible. The filter still applies to every other
  file, to directories, and the key and database suffix list still applies.
  Dotfiles stay hidden and cannot be created.
- Writes are atomic: a hidden temporary file in the same directory, fsync,
  then rename. Symlinks, hardlinks, files owned by another user, group or
  world writable entries and other devices are refused, as in the read path.
- Every write carries the revision it was based on (SHA-256 of the current
  bytes). A mismatch returns 409 so two editors cannot silently overwrite
  each other. Creation refuses to replace an existing entry.
- Write operations are audited as `workspace.file.*` events.
- Plaintext at rest is documented: protecting notes now depends on host disk
  encryption and the workspace directory permissions.

## Approaches considered

1. Vault limited to a Notes folder, rest of the workspace read only. Smaller
   blast radius. Not chosen by the owner.
2. Whole workspace writable, notes are any `.md` file. Chosen by the owner.
3. Keep encrypted notes with an Obsidian style UI. Not chosen: the owner
   wants real files.

## Notes UI

- Left sidebar: New note, New folder, search, folder tree of `.md` files,
  tag list, pinned notes, and the private encrypted section when present.
- Center: tabs for open notes, title equals the file name (rename on change),
  Source, Visual and Preview modes (Ctrl+E toggles Source and Preview),
  formatting toolbar, properties row (tags, pinned) stored as front matter,
  autosave one second after typing stops, explicit save with Ctrl+S.
- `[[Note]]` and `[[folder/Note|label]]` links with autocomplete after `[[`.
  In Preview a resolved link opens the note, an unresolved one creates it.
- Right panel: backlinks, outgoing links (resolved and unresolved) and an
  outline of headings.
- Quick switcher on Ctrl+O: fuzzy match on note names, Enter opens, a new
  name creates.
- Front matter keeps unknown keys as written. `tags` and `pinned` use the
  Obsidian format. Inline `#tags` in the body are also indexed.

## File Explorer UI

- Left: lazy folder tree with expand and collapse and keyboard navigation
  (arrow keys, Enter), plus a name filter for the open folder.
- Right: viewer. Markdown renders, code shows line numbers, other text shows
  as is. Copy path. Edit for editable files with save and conflict notice.
- Actions when writable: new file, new folder, rename or move, delete to
  trash, and a Trash view with restore.

## Server

- `workspace/files` gains `write`, `mkdir`, `rename`, `trash`, `trash_list`,
  `restore`, `vault` (index of notes with tags, links and pins, capped) and
  `search` ops. Read ops need `files`, write ops need `files_write`. Replies
  to `list` say whether the caller may write.
- Vault index walks at most 2000 Markdown files, 16 levels deep and 32 MiB of
  text per request and reports truncation.
- Link resolution follows Obsidian: exact path first, then the file name
  without extension, case insensitive, preferring the same folder and then
  the shortest path.

## Non-goals

- Graph view, inline live preview, plugins, file upload, binary editing,
  permanent delete from the portal, real time co-editing.

## Rollback

- The new `files_write` bit is ignored by older builds, which only read the
  workspace. Vault files are plain files and remain usable without Lauren.
- Encrypted notes that were moved to the vault are gone from the database,
  so an older build shows fewer private notes. Nothing else changes.
