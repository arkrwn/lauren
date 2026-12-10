# Lauren 0.0.7

This is a development milestone until the release and staging checks pass.

- **Page search:** Open the palette from the workspace header or with Alt+Shift+K. It searches pages, never note content, credentials, or chats. Members see only destinations their current session permits.
- **Chat:** Copy fenced code verbatim, see the hostname behind an HTTPS link, and keep invalid links and HTML inert. The decision card shows only the status of the existing, explicitly configured decision check; model text, credentials, arguments, and private decision metadata cannot create or populate a card. The status is not included in saved or synced chat history.
- **Private Notes:** Edit in Markdown, preview it, or use the native visual editor for losslessly supported formatting. Use source mode for documents that cannot round-trip exactly. The visual editor only pastes plain text or a validated HTTPS link. Existing Notes encryption, revisions, and account/profile separation still apply.

The UI adapts [Astryx component patterns](https://astryx.atmeta.com/components/) to the embedded portal. Lauren does not require a separate frontend process. No new agent tools or runtime dependencies are introduced.
