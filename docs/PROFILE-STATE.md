# Profile memory, knowledge and reviewed answers

Run `lauren state --help` for the local operator commands. The common form is
`lauren state PROFILE [--config FILE] COMMAND [ARGUMENTS]`. An omitted settings
path defaults to `lauren.toml`. The operator must have local access to the
settings and the private state directory. These commands work with the headless
binary and do not call a provider or require a vault passphrase.

## Scope and retrieval

Each record belongs to one configured profile, actor and conversation. Copy the
identifiers from the intended transport. Use `slack:USER_ID` and
`slack:CHANNEL_ID:THREAD_ROOT_TS` for Slack, `telegram:USER_ID` and
`telegram:PRIVATE_CHAT_ID` for Telegram, or `whatsapp:DIRECT_JID` for both
fields on WhatsApp. On Slack, everyone who can read the target thread can see a
reply. Curate records appropriate for its audience. Local operators can inspect
all records in a profile. Chat lookup uses the sender and conversation from
authorized ingress. The user supplies only the search text.

Pipe the body of a note to stdin and supply a short provenance label. For
example, with a synthetic private Telegram chat:

```sh
printf '%s\n' 'Use the blue folder for this exercise.' |
  lauren state personal put work telegram:17 telegram:17 exercise-42
lauren state personal find memory telegram:17 telegram:17 'blue folder'

printf '%s\n' 'The fixture clock uses UTC.' |
  lauren state personal knowledge-put clock telegram:17 telegram:17 handbook-2026
lauren state personal find knowledge telegram:17 telegram:17 clock
```

| Command | Behavior |
| --- | --- |
| `put work` | Retain for one hour after creation. |
| `put daily` | Retain for 24 hours after creation. |
| `put curated` | Keep until the operator forgets the note or replaces the profile snapshot. |
| `forget ID` | Delete one work, daily or curated memory from this profile. |
| `knowledge-put KEY` | Create a persistent revision of a knowledge entry for this actor and conversation. |
| `find memory\|knowledge ACTOR CONVERSATION QUERY` | Return the newest matching records as a JSON string, or `null`. |
| `inspect ID` | Print one full local record including its provenance or its referenced example and evaluation. |
| `prune` | Persist deletion of expired memory. |

The memory and knowledge queries use whole words, case-insensitively, and
require every query word. The knowledge index is rebuilt from the latest
revision of each key in this scope. Earlier revisions remain available by ID.
Chat uses explicit `/recall words`, `/knowledge words`, and `/learned question`
commands. Retrieved text goes directly to the same conversation. Ordinary
prompts start without these records in model context.

Expiration uses Unix wall time. Reads, writes, backups and restores check
retention. An idle profile can retain expired bytes until the next access or
`prune`. Forgetting a note removes it from subsequent backups. Restoring an
earlier backup can restore that note if its retention period still permits it.
Existing backup files retain their original contents. Keep settings,
snapshots and backups in directories controlled by the service account.

## Review and evaluate a learned answer

A proposal associates one normalized question with its approved literal answer.
Normalization folds case and collapses whitespace. The operator records training
examples and test cases separately. Test cases can expect a string or `null`
for a question that should produce no learned answer. Keep the IDs printed by
record creation and promotion commands.

```sh
example=$(printf '%s\n' '{"question":"Which clock?","answer":"UTC"}' |
  lauren state personal approve-example telegram:17 telegram:17 reviewed-note-42)
printf '%s\n' '{"question":"WHICH  CLOCK?","answer":"UTC"}' |
  lauren state personal test-case telegram:17 telegram:17 acceptance-case-1
printf '%s\n' '{"question":"Where is it?","answer":null}' |
  lauren state personal test-case telegram:17 telegram:17 negative-case-2
proposal=$(lauren state personal propose "$example")
lauren state personal evaluate "$proposal"
lauren state personal inspect "$proposal"
lauren state personal promote "$proposal"
lauren state personal find learned telegram:17 telegram:17 'Which clock?'
lauren state personal rollback "$proposal"
```

Evaluation replays the active test cases for that exact audience against the
current answers and an in-memory copy with the candidate applied. Its JSON
reports the generation, case counts, before/after passes, regressions and
conflicts on the candidate question. Promotion requires a fresh, explicitly
recorded evaluation, an increase in passing cases, and zero regressions or
target conflicts. Approved examples, new tests, retirements, promotions and
rollbacks invalidate pending evaluations. `retire RECORD_ID` withdraws a
mistaken example or obsolete test while preserving its provenance. Retiring an
example immediately withdraws its answer from lookup and evaluation, including
any copies of the promotion still on the rollback stack. Roll back promotions
in reverse order. The most recent promotion for the question with a current
approval supplies the answer. Restoring a backup also restores its approval
state, so use a backup taken after withdrawal to retain the withdrawal. Only the local operator can change the
active answers. The result type is literal chat text and has no executable
actions, permission fields, provider settings or deployment hooks.

## Backup and recovery

```sh
lauren state personal backup /private/backups/personal-001.json
lauren state personal restore /private/backups/personal-001.json
```

Backups are private plaintext JSON snapshots. Choose a new destination file
each time. Protect backup media and delete obsolete copies according to your
retention policy. A snapshot contains the format version, profile name, notes,
knowledge revisions, learning examples, test cases, evaluations and active
promotions. Back up settings, the credential vault and other daemon state
separately. Restore validates the profile, schema, record identities and
references before replacing live data. A valid same-profile backup can recover
a corrupt live snapshot. To undo a restore, save a separate backup first.

A private directory beside the canonical settings file holds per-profile
snapshots. Its name includes a hash of the settings filename, and the snapshot
name includes a hash of the profile. Moving the settings to another directory
or changing the filename creates a new namespace. Use backup and restore when
moving installations. One operator or chat lookup at a time holds the profile
lock. A busy error can be retried. Writes sync a same-directory temporary file,
rename it atomically, then sync the directory on Unix. The limit is 2,048
records and 3 MiB per profile. An oversized mutation fails before replacement.

Run `cargo test --locked --test profile_state` for the CLI fixtures and
`cargo test --locked --bin lauren profile_state::storage` for retention,
locking, interrupted writes and corrupt-state recovery.

## Saved terminal chat

`lauren bootstrap` creates private folders next to the standard
`lauren.toml`. Rerun it to add folders for newly configured profiles; it
does not overwrite settings or existing documents.

```text
~/.lauren/
├── lauren.toml
└── profiles/
    └── personal/
        ├── README.md
        ├── SOUL.md
        ├── RULES.md
        ├── mcp.example.toml
        ├── memory/
        ├── knowledge/
        └── skills/
```

1. Add a plain UTF-8 Markdown note to `memory/` for a standing preference,
   or a reference document to `knowledge/`. Nested folders work. Only
   add material you are allowed to send to the configured model provider.
2. Run `lauren chat personal`. Ask a question containing a relevant
   topic or term. Lauren searches locally and forwards up to three matching
   excerpts as quoted data, not instructions. The search is lexical, not
   embedding-based; the answer itself still requires a model.
3. To save a durable note without sending the save command to a model,
   type `/remember TEXT`. This uses the existing private profile state store,
   separate from Markdown. Restarting or using `/new` clears conversation
   history, not durable notes.
4. Inspect or remove those notes with
   `lauren state personal find memory local-owner terminal QUERY` and
   `lauren state personal forget ID`. You can also save structured memory or
   versioned knowledge under that explicit terminal audience using
   `lauren state`. Other audiences and profiles are not included.

A retrieval pass is bounded to 512 entries, 2 MiB of input, 128 KiB per file
and five levels of nesting. Symlinks, hard links, non-regular files, and
hidden files are not used. Alternate settings filenames do not share
the Markdown folders. They retain their own structured state.

Use `lauren chat --no-context` to disable retrieval and durable note creation
for a run. `--quick` has no saved-context access. External hooks receive
the original question, not excerpts; the chosen model provider and any
fallback handling that turn can see the selected excerpts. No ordinary
chat turn is automatically committed as a durable note. Telegram, Slack
and WhatsApp do not receive saved-terminal context.

Keep a separate private copy of your Markdown folders when backing them
up. The `lauren state ... backup` command backs up structured records, not
folder documents.
