# Chat workspace

The conversation layout is adapted from the Astryx AI Chat Conversation
template, using Lauren's existing navigation, conversation list, model options,
dark/light theme, and bot details. On wide screens, the preview opens as a
resizable side panel; on narrower screens it opens as a dialog.

- **Preview:** Open a completed reply or a code block. Markdown is rendered
  through the portal's safe subset. Code and markup are never executed. Copy
  or download the Markdown reply, plain code, or the selected attachment.
  Downloads require an explicit click. No public share link is created.
  **Revise in chat** starts a draft with the previous reply as a visible
  attachment. After sending the revision, its preview can switch between the
  current and previous reply in this tab; no version is fabricated.
- **Reply progress:** The progress drawer distinguishes waiting for the first
  model output from receiving a stream. The Stop button cancels the browser
  request and keeps the draft. No example tool run is presented as real.
- **Attachments:** Use the paperclip, drag files onto the composer, or paste
  a clipboard file. Preview or remove chips before sending. A message is
  required. Attach up to three files, including at most one PNG/JPEG (512 KiB
  maximum) and up to 8 KiB of UTF-8 text in total. Text includes TXT, Markdown,
  CSV, TSV, JSON, LOG, YAML and XML. PDF, Office files, archives and SVG
  are not accepted. Images require a model that supports image input.
- Files are sent only on **Send**, only to the selected route for that turn,
  without automatic fallback. Attachment bytes are not included in subsequent
  history, memory retention, sync or archive; the model response can still
  quote a file and is handled like any reply. A profile with an external
  decision hook rejects attachments because that hook does not evaluate them.
- Failed or stopped turns keep their prompt and selected files in the open
  tab. Attachments are not restored after reload. Recently sent previews
  stay in a bounded in-memory cache until evicted, cleared or the tab closes.

The template's illustrative tool runs and artifact content are not bundled.
Lauren displays its own conversation and artifacts instead.
