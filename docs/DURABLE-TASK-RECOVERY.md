# Durable scheduled tasks across restart

Enable the existing encrypted schedule mode, then select **Keep this schedule
after portal restart** in Tasks. The portal restores future, still-authorized
schedules with their exact saved input. The input limit is 2 KiB at the API, and
the task uses an isolated text worker. No conversation history, memory, knowledge
index, or replayed transcript is loaded. An operator-configured profile persona
and normal routing/fallback can still contribute to the workflow.

The portal atomically archives a schedule as claimed **before** handing off to
its provider. A restart never resends a claimed run. An interruption, a missed
run, or a scheduled task whose configuration changed is shown in Tasks as
`needs_review`; check what happened before submitting a fresh task. It may have
been sent already. This is an at-most-once dispatch decision, not a promise that
the provider always completed the task.

The encrypted archive retains up to sixteen durable outcomes; successful
response previews are capped at 8 KiB. A completed fallback attempt is not
replayed either; configured fallback can legitimately send more than one
request during the one original run. These records are not a general chat
history, and immediate or temporary tasks are not made durable. A stopped local
run may already have contacted the provider. The machine's private unlock file
is required at startup and must not be shared. The archive never copies the unlock file or attaches provider credentials to
the result. Task text or a provider response may still contain sensitive data,
so use the same care as with other private model inputs.
