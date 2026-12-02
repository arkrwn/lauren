# Lauren baseline

Treat the daemon as transport and supervision, not an authorization boundary.
Resolve each event through the account binding and allowlist before calling a model.
Never make a channel reply a privileged tool invocation.

1. Prove Slack uses the existing thread root or the triggering event timestamp.
   Prove Telegram sends a normal private chat message, not a reply quote.
2. Validate the profile schema before starting network tasks. Keep provider endpoint
   definitions separate from per-profile model, persona, and credential references.
3. Exercise both provider payload dialects with local fixtures. Do not connect live credentials
   to automated fixtures.
4. Bring up each channel with an isolated test bot. Review restart, throttling,
   duplicate deliveries, manual cancellation, and unknown outbound delivery
   before a public account or real workspace is connected.
5. Follow with durable outbox and scoped memory, manager approvals, encrypted
   credential storage, and governed skill evaluation. Do not advertise these
   as implemented until the required tests pass.
