# Adaptive assistant development gates

Build in dependency order. A checked box is not a substitute for a recorded
test. None of these gates changes the owner account, live channel settings or
the authority of a profile.

| Priority | Capability | Acceptance evidence |
| --- | --- | --- |
| P0 | Inbound Agent2Agent (A2A) | v1.0 text round-trip at the CLI plus denial of browser-origin requests, wrong bearer, foreign context and unsupported operations; no provider calls on denial |
| P0 | Outbound A2A and interoperability | Operator registers a pinned peer and credential reference; verify both directions with independent protocol clients; no automatic peer registration, redirects, or card-advertised destination substitution |
| P0 | Self-review | Optional bounded review of a reply against the owner's request; deterministic checks first, optional separate model budget; timeout/error never blocks ordinary chat; record the reason without logging the full transcript |
| P0 | Self-learning | Owner feedback and explicit corrections carry provenance. Facts, assumptions and candidate procedures stay separate. No learning from peer or channel content without a distinct source policy. Verify duplicate, stale, conflicting and cross-profile cases |
| P0 | Self-evolution | Versioned procedure proposals with evidence, a bounded dry run and owner approval; publish atomically, retain the previous version, and verify rollback after restart. No self-edits to executable code, policy or granted tools |
| P1 | Session and agent workflows | Cross-device chat history, optional internal delegates, per-profile job queue and approvals. Validate restart, cancellation, quotas and scoped context |
| P1 | Channel onboarding and relay | Complete the connection flows and run real test-account acceptance for Slack, Telegram and WhatsApp, including takeover with zero model calls after owner intervention |
| P1 | Search and memory | Offline hybrid recall, dedicated reference corpus and provenance, explainable consolidation, measured precision and latency with a fixture corpus before opting into any model calls |
| P2 | Extensions and devices | Scoped, reviewed extension registry and additional channel, device, voice and automation adapters. Ship each only after tests on its supported runtime |

## Local reply format check

In the portal, turn on **Chat options → Check next reply format** before
sending. The first line can be `JSON only`, `Hanya JSON`,
`Exactly 3 numbered items`, or `Tepat 3 poin bernomor` (1 to 20 items).
Put the actual task on the lines below. This opt-in resets on send.

The portal checks the completed reply locally and shows an advisory note.
It does not change the reply, call the model again, log or learn from the
review, or represent a factual or semantic quality check. Other formats
and replies above 32 KiB are not checked. The note is not retained on refresh.

## Private chat, task recovery, and learning

- [Server chat sync](CHAT-SYNC.md) is enabled per conversation with owner
  sign-in. Browsing or reopening the archive calls no model. When the owner
  sends a new message, the normal six-turn history window is capped at
  4,096 UTF-8 bytes including a fixed per-pair allowance; this cap is not a
  tokenizer estimate and does not include instructions or the new message.
- [Durable task recovery](DURABLE-TASK-RECOVERY.md) applies to opted-in
  scheduled tasks. An interrupted running task needs owner review rather than
  another model request. Immediate temporary tasks are still ephemeral.
- [Skill learning](SKILL-LEARNING.md) uses explicit owner-labeled evidence.
  It creates a proposal for review; it does not activate a skill.

## Authority and performance

- Remote agent text enters an isolated route. It cannot add tools, approve a
  change, look up owner memory, or delegate to another peer by asking in text.
- Review is advisory. Learning changes profile data only. Evolution changes
  narrowly scoped, versioned procedures after approval. Keep their storage and
  audit records distinct.
- Measure request latency, added model calls/tokens, and mistakes against the
  same synthetic tasks and model configuration. Compare new stages disabled
  and enabled. Regressions in scope, data isolation, or latency block rollout.
- Leave ACP and signed webhooks independent. Do not advertise a transport or
  A2A capability until its own fixture and interoperability checks pass.
