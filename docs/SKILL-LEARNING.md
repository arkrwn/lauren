# Learn a procedure from repeated runs

In Tools & handoff, give related runs the same workflow ID. Record each
successful run with its own short ID and the steps that actually worked.
Do not enter transcripts, credentials, or sensitive data. Record a run as
a counterexample if the procedure should not be generalized to it. This
feature independently stores only the examples the owner submits; it is
not controlled by, and does not write to, automatic memory.

Lauren waits for at least three differently identified successful runs. It
finds the longest uniquely ordered chain of identical steps that appears
in every example and covers at least two thirds of every example. Run IDs
are labels the owner supplies, not proof of independent execution. Same-ID
submissions with identical data are no-ops. Step wording is compared literally
after collapsing whitespace, not rewritten by a model.

A conflicting order, insufficient overlap, or any counterexample prevents a
draft. The owner can inspect the evidence and forget a bad example. A
review applies only to the current evidence revision; changes invalidate it
and never restore approval. A reviewed draft is still text for the owner. It
doesn't install a skill, become part of prompts, or grant tool access. The
store is permission-restricted SQLite, not encrypted at rest; it remains
separate by profile and survives ordinary process restarts.
