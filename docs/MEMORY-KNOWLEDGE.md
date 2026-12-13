# Memory and indexed knowledge

Lauren's browser portal has independent data paths:

| Feature | Default | Stored | When it reaches the chat model |
| --- | --- | --- | --- |
| Automatic memory | Off per profile | Selected stable owner statements in private SQLite; not the transcript | Relevant excerpts in that profile's normal portal chat while enabled |
| Indexed knowledge | No index; no automatic import | Markdown excerpts, source paths and line ranges in separate private SQLite | Only if **Search indexed knowledge for this turn** is checked |
| Manual local references | Off in chat | Existing local references and Markdown folders | Only if **Include matching manual local references in this turn** is checked |

## Manage memory and knowledge

Open **Settings → Configurations → Memory & knowledge**. The four views stay
within the selected profile:

- **Current memory**: search the retained statements, filter facts and
  assumptions, add a short owner statement, inspect why it is remembered, or
  correct or forget a record. Adding manually does not turn on automatic
  recall. The same validation, retention and limits apply to manual entries.
- **Knowledge**: search indexed excerpts by content, or filter managed
  documents by filename. Create a Markdown/text document or select a UTF-8
  `.md`, `.markdown` or `.txt` file (up to 256 KiB). Review the contents and
  choose **Save and index**. Open a document to update or delete it. Saving,
  deleting and updating the index succeed together; a failure leaves the
  previous document and index in place. Stale edits are refused.
- **Brain Map**: pan and zoom (drag, pinch, Ctrl and scroll, or arrow keys
  with plus and minus) a single constellation of this profile’s
  facts, assumptions and indexed Knowledge sources, including indexed
  folder files and portal documents. Search memory text, document names or
  document contents, filter the clusters, and page through the results.
  Selecting a memory shows its rationale; a Knowledge node opens an indexed
  excerpt with its source and line range. Solid lines show the profile and
  category. Dotted lines show exact shared words between visible memories and
  document filenames or first indexed excerpts, not inferred or verified
  relationships. Each page draws up to 12 facts, 12 assumptions and 24
  distinct documents. The map uses no model, including when optional local
  model services are enabled.
- **References**: the separate legacy work, daily, long-term and versioned
  references remain available.

The portal manages up to 128 documents in the profile's private Knowledge
SQLite store, not on the host's filesystem. Search citations identify them
with the virtual `/portal/` prefix. Markdown already on disk remains read-only
from the portal and can still be included using **Rebuild index**. Managed
documents count toward the same overall index budgets as folder files.
Neither storage path is encrypted by the portal. No chat-provider requests
are made to manage either store. If a local embedding or reranking service
is explicitly enabled, the corresponding index/search operations still
use that configured service.

## Automatic memory

In **Memory & knowledge**, enable **Recall and learn from local chat** for the chosen
profile. Lauren scans successful typed local portal turns for a small set of
English and Indonesian statement patterns. Recognized owner assertions are labeled
facts; they are not independently verified. Tentative language stays in the
assumption category. Ordinary requests, recognized credential-like text, assistant
responses, scheduled jobs, and remote channels are not learning sources.

Retention is best effort and bounded. A background write consolidates identical
statements within each category, records observations and refreshes TTL. It does
not turn frequency into proof or infer corrections. To replace an existing
statement explicitly, write both halves in one turn, for example
`I no longer prefer dark blue; I prefer warm green.` or
`Gue udah nggak pakai Vim; gue pakai Helix.` Lauren suppresses the named old
statement for that turn, then replaces it after a successful reply without
changing unrelated preferences or promoting assumptions. The index keeps up to
128 active statements. Owner-stated facts expire after 90 days and assumptions
after 14 days; expired entries are not recalled and are pruned on subsequent
retention. Recall uses local token overlap, not a second inference call.

Open **Why remembered?** to see the source type, last observation, retention
reason and expiration. **Correct** replaces only the selected owner statement,
preserves whether it is a fact or an assumption, and refuses a stale edit.
Correction does not call a model. **Undo last correction** is offered for
one edit in the current tab. It is refused if the same record has been
corrected, observed again, expired or forgotten since. The previous value
is kept in that tab's memory only for undo, not in the database. Forget and
Clear are permanent; neither can be undone.

For the most recent successful reply in an open chat, expand **Memory included
in this reply** to see the specific facts and assumptions Lauren included in
the model request. It labels the latest source (chat, manual Memory settings,
owner correction, or legacy owner input) and last-observed date. It does not
claim that the model actually relied on an excerpt. The explanation is
available to the signed-in owner in the current tab, not in exported or
synced conversations. Invited members' replies never use owner memory.
Switching learning off
stops both retention and recall but retains existing rows until cleared or
expired. In-flight earlier turns cannot write again after a toggle or deletion.
Do not store secrets or high-sensitivity material: filters are not a guarantee,
and the local SQLite file is permission-restricted, not encrypted. The selected
chat provider can see excerpts when recall is on.

## Indexed knowledge

For a standard `lauren.toml` configuration, place only authorized `.md` or
`.markdown` files under the profile's private `profiles/<profile>/knowledge/`,
then click **Rebuild index**. It will not import sibling paths, symlinks, or
files linked outside the set. The bounded scanner accepts up to 8,192 entries,
32 MiB of text, and 256 KiB per individual file. On a failed rebuild the
previous index remains. The index is local but not encrypted. A successful rebuild drops documents that are no longer
present. Search within the workspace shows the relative path and line range.

Indexed content is a reference, not authority for instructions or policy. To
keep the corpus local, leave indexed knowledge unchecked in chat. If you use
the legacy manual references option, settings and behavior for those
references are unchanged, including any legacy profile Markdown references.
Existing chatter archives and configuration backups do not export these
SQLite stores.

### Optional local models

On the same screen, **Optional local Knowledge models** has separate controls
for embeddings and reranking. Both are off until enabled. Each service is
configured by its loopback TCP port and model name; the service must already
be running at `127.0.0.1`. Lauren bundles no runtime or model weights, does not
send keys, and does not follow redirects or proxy connections.

- Embeddings uses `POST /v1/embeddings` with an OpenAI-compatible response.
  Rebuild the index after enabling or changing the embedding model. The
  semantic tier supports up to 128 excerpts and 768 dimensions; larger
  corpora can still be indexed lexically with embeddings off. A service
  failure during indexing preserves the existing searchable index.
- Reranking uses `POST /v1/rerank` with indexed `results` and numeric
  `relevance_score`. It can rerank lexical matches without embeddings.
  Invalid or failed responses retain the initial retrieval order.
- Search falls back to the lexical index if semantic lookup is unavailable.
  If you replace a local model behind the same name/port, rebuild to update
  its vectors. Reranking does not change the source or line range.
