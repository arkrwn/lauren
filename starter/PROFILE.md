# Lauren profile

- `memory/`: Markdown notes you intentionally make available to saved terminal chat.
- `knowledge/`: Local Markdown reference material, including nested folders.
- `skills/`: Skill documents. Only explicitly configured skills are loaded.
- `SOUL.md` and `RULES.md`: Persona and rules, when selected in settings.
- `mcp.example.toml`: An example only; no server starts automatically.

In saved terminal chat, `/remember TEXT` stores a durable private note. The
state command can list matching notes or forget them by ID. Those records are
separate from the Markdown files; do not edit the state database directly.
Ordinary messages are never automatically stored as durable memories.

Matching excerpts may be sent to the selected model provider or a configured
fallback. Keep credentials and restricted data out of these directories. Use
`lauren chat --no-context` to send no retrieved excerpts or `--quick` to
bypass the saved profile entirely. This retrieval applies to terminal chat,
not to channel adapters.
