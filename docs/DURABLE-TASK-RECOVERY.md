# Durable scheduled tasks across restart

Enable the existing encrypted schedule mode, then select **Keep this schedule
after portal restart** in Tasks. Each durable run has the same opaque reference
after refresh, on another authorized browser or device, and after a portal
restart. Open **Tasks → Runs** under the original bot profile and match the
short **Run** reference on the card. The full reference is returned by the
local Tasks API. A stale card cannot cancel, stop or review a different run
when the portal reuses a local numeric ID. The reference is not a credential;
every operation still requires an authorized portal session and the profile
scope. Invited team accounts cannot access the owner Tasks workspace.

## What recovery shows

| Checkpoint | What it means | What to do |
| --- | --- | --- |
| Pending | A future, authorized schedule is saved. Opening or listing it does not execute it. | Leave it scheduled or cancel it before dispatch. |
| Dispatch claimed | Lauren durably marked the run before contacting the configured model. It may or may not have sent the request yet. | Wait for a terminal result, or stop locally. Stopping cannot withdraw a request already received by a provider. |
| Result saved | A bounded preview is available. Draft review and dismissal state also survive restart for durable completed runs. | Open **Tasks → Drafts** to review the preview; doing so does not contact the model. |
| Interrupted after claim | No completion was saved before the portal restarted. The provider may have received the request. | Check the provider’s usage before deliberately creating a new task. Lauren does not retry or offer an automatic rerun. |
| Missed before claim | At startup the scheduled time had elapsed, and this run was still unclaimed. | Review the task and choose a new time if it’s still needed. |
| Configuration changed | The saved configuration is unavailable or no longer matches what was confirmed. | Verify the profile/model and create a fresh schedule if appropriate. |
| Capacity reached | The run was not dispatched because all task slots were busy. | Choose a new time if needed. |
| Outcome uncertain / no result saved | No verified completed reply is available. | Check provider usage and decide manually. Do not assume no request was sent. |

## Guarantees and limits

- The portal atomically archives a schedule as claimed **before** handing off to
  the provider. The restored process never sends a claimed run again, even if
  it is not certain whether the first process made the request. This is not an
  exactly-once delivery guarantee. A configured fallback can send more than
  one model request inside the original attempt.
- A scheduled run uses at most 2 KiB of confirmed task input. It does not load
  conversation history, memory, knowledge or a prior transcript. The selected
  profile’s configured persona and normal routing can still affect the reply.
  These are checkpoints for a bounded text worker, not a multi-step agent plan
  or a resumable side-effecting workflow.
- Up to eight pending schedules and sixteen durable outcomes are stored in
  the encrypted archive. Successful response previews are capped at 8 KiB.
  Immediate or temporary runs are not durable. Cancelling a pending run
  discards the schedule, so the cancellation may not appear after restarting.
- Starting the same configuration requires the original private unlock file
  and an exclusive schedule-store lease. The archive never copies the unlock
  file or includes provider credentials in task results. Task input or replies
  can still be sensitive. Back up and restore the encrypted archive and its
  key using trusted, separate storage.
