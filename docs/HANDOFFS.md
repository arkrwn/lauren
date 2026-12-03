# Reviewed profile handoffs

A handoff transfers an explicit work note between two independent profiles.
Both profiles must opt in to one another and both managers must review every
transfer. Reversing the direction is a new review, not a permanent trust
grant. Neither a model reply nor a tool result can initiate or approve a
transfer. Do not bypass the review flow to implement automatic collaboration.

## Setup and commands

A local operator enables the feature by listing the other profile under
`handoff_peers` on both profiles. For example, add
`handoff_peers = ["work"]` under `[profiles.home]` and
`handoff_peers = ["home"]` under `[profiles.work]` in the existing settings.
Restart after first enabling handoffs. A manager must also be allowed to use
their corresponding chat platform. Use exact actor IDs: `slack:U01234567`,
`telegram:123456789`, or `whatsapp:15550112233@s.whatsapp.net`.

In private conversations only:

- Requester: `/handoff request work slack:U01234567 Review the nonsecret task brief`.
- Source manager first, then destination manager: `/handoff pending`,
  `/handoff inspect ID`, then `/handoff approve ID` or
  `/handoff reject ID`.
- Exact recipient: `/handoff inbox`, then `/handoff take ID` to read the note
  or `/handoff run ID` to ask the destination profile for a one-turn answer.

Use the numeric ID without the displayed `#`. Commands are handled by the
daemon, not sent to a text model. The `run` command sends only the reviewed
note as untrusted user input, using the destination profile's configured
model policy, veto hook and fallback chain. It does not use or store
conversation history, read profile memory, or dispatch tools. The result is
returned to the exact recipient's private chat. Both `run` and `take` consume
the same item, and a veto or provider failure is not automatically replayed.
A reply to the original profile is a separate reverse handoff and requires
both reviews again.

## Who can see the note

1. An authenticated, allowlisted actor requests a handoff in their private
   conversation with the source profile. They supply the destination profile,
   the destination's exact allowlisted actor ID, and a nonsecret work note.
2. A different authorized manager of the source profile reviews the outbound
   note and destination. Until that manager approves, the destination side
   cannot list or retrieve the note.
3. An authorized manager of the destination profile reviews the approved
   inbound note and the recipient. Until that manager approves, the recipient
   cannot list or retrieve the note. Either side can reject an eligible request.
4. The exact destination actor can retrieve the item once in their private
   conversation with the destination profile. The daemon rechecks mutual
   opt-in, membership, expiry, and both reviewers' current permissions before
   durably consuming it. The requester can initiate a separate handoff in the
   other direction the same way.

A reviewed note is untrusted text. It is not a continuation of the source
session, does not grant the recipient any tool or system access, and does not
automatically invoke a model. No vault, memory, channel transcript, or tool
credentials are exported. Never include real keys, customer data, or tokens.
Keep peer activation disabled for profiles with mixed audiences unless access
has been tested with separate accounts.

## Persistence and limits

The settings directory must belong to a trusted operator and must not be
writable by other users. It contains a mode-0700 `.lauren-handoffs` directory
with private lock and JSON files. The queue is local, not a distributed inbox
or a cross-machine synchronization protocol. Treat the directory and its
backups as sensitive; the state is protected by permissions, not by
application-level encryption. Use encrypted local storage where appropriate.

The queue permits 64 pending items across profiles. An item expires after
one hour; expired entries are no longer readable and are cleared on the next
successful request. Notes are a single line of at most 2,048 UTF-8 bytes.
The destination confirms consumption before receiving the note. This prevents
automatic replay after restart, but a crash or failed chat response after
consumption can lose the delivery. Issue and review a new request if the
participants need to retry it. Do not restore an inbox snapshot containing
previously approved requests; treat old snapshots as confidential offline
evidence, not active queue state.

## Transport integration requirements

Bind every request, review, inbox check, and take to the adapter's authenticated,
canonical actor and current profile. Use private direct messages only. A numeric
request ID is not authorization. Before looking up the state store, deny commands
if inter-profile handoffs are not enabled for the calling profile.

List IDs and a bounded preview; expose the exact note and recipient only in
private authenticated review. Do not emit note contents to logs, progress
widgets, shared chat channels, model messages, or telemetry.
