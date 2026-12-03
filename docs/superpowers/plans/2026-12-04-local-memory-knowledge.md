# Local memory and knowledge implementation plan

**Goal:** Make Lauren's local portal learn stable owner context automatically, and index explicit corpus documents separately without enabling a model or external lookup by default.

**Architecture:** Bound local portal memory to the settings-file and profile identity. Keep memory and knowledge in separate private SQLite stores. Existing references remain manual; worker turns are isolated. Knowledge ingestion uses a private, explicitly selected profile directory. Optional model services must be loopback-only with bounded responses and fallbacks.

- First, exercise disabled defaults, facts vs. assumptions, asynchronous retention, relevant recall, profile isolation and clear using a local provider fixture.
- Next, exercise Markdown indexing, source provenance, deletion/rebuild, no symlinks, and explicit per-turn use. Keep the lexical path available independently.
- Last, add separate optional embedding/rerank settings and bounded fixture tests, then run Linux package and clean-install regression against the exact tree. No production deployment or live bot contact.
