# Linux operations and recovery

Use this on installations you operate. For verification, use disposable state
and dedicated accounts. Replace the example paths and unit name with approved
deployment values.

## 1. Establish the baseline

Record UTC time, symptoms and scope, last-known-good version and commit,
expected archive and binary digests, affected account roles, and applicable
deployment mode. Confirm the running binary independently of shell PATH:

```sh
UNIT=lauren.service   # replace with the actual user unit
BIN=/absolute/path/to/verified/lauren
"$BIN" --version
sha256sum -- "$BIN"
systemctl --user is-active "$UNIT"
systemctl --user show "$UNIT" --property=MainPID --property=ActiveEnterTimestamp
```

For a system service use the corresponding system-service commands. If
required, a same-UID operator can hash the live Linux image at
`/proc/<MainPID>/exe`; compare against the known binary digest, not the
compressed archive digest. Verify the installer archive against an expected
digest obtained through an independently trusted channel. Follow
[managed installation](UPGRADE.md#prepare-a-managed-installation); a version
string alone does not authenticate an archive.

Inspect only a bounded journal window on the host, for example
`journalctl --user -u "$UNIT" --since '15 minutes ago' --lines=100 --no-pager`.
A launcher may have printed a private claim link. Do not export raw journals,
process environments, request headers, Vault/database copies, claim links,
passwords, or MFA keys. Keep only the necessary sanitized evidence.

## 2. Recover the failing capability

| Symptom | First checks | Recovery and verification |
| --- | --- | --- |
| Portal down or TLS/origin rejected | Correct service UID, unit, port/socket, certificate validity, exact HTTPS origin, trusted proxy. | Restore the approved configuration. Verify the usual origin and check rejection of wrong-origin or unsigned access on an isolated instance. Do not expose the private listener or disable TLS/origin verification. |
| Model catalog or reply unavailable | Saved provider/model, provider's official status, Vault access, account scope, and quota. Distinguish discovery from reply failure. | Use the [provider and Vault flow](SETUP.md#chat-provider-access). If discovery alone fails, select the known approved model ID. Send one benign prompt using a dedicated test route and check model and use. Do not reuse a key across providers, or automatically re-send work with an unknown outcome. |
| Login, MFA, or RBAC failure | Intended edge identity, Lauren username, both clocks, enrollment, lockout, and effective permissions. | For a member, use the authenticated owner's [invite/reset flow](TEAM-ACCOUNTS.md). For owner lockout, use the documented [authorized host recovery](SETUP.md#optional-owner-sign-in) only after stopping the service and protecting a snapshot of the exact active database. If restoring, keep the account database and matching MFA key together. Do not bypass MFA or proxy protections. Verify a fresh login and the relevant role boundaries. |
| Channel linked but no reply confirmed | Saved setup, running gateway, authenticated transport, allowed inbound, and platform ACK are separate. | In **Settings → Operations → Gateway**, verify the intended profile and allowlist. Restart the intended gateway after saving changes if it is safe. With dedicated accounts verify permitted inbound, one ACK, and one actual receipt. An ACK is not device receipt; unconfirmed does not justify a retry. See [physical channel acceptance](CHANNEL-ONBOARDING.md#physical-whatsapp-acceptance). |
| Scheduled task missing or interrupted | Open **Tasks → Runs** in the original profile and locate the opaque run reference. Confirm the encrypted store, original unlock file, and one lease holder. | Follow the [recovery checkpoints](DURABLE-TASK-RECOVERY.md#what-recovery-shows). Pending was not dispatched; claimed/interrupted might already have reached the provider. Check outcome and usage before deliberately re-creating it. Do not retry via a stale card or assume restart will send it again. |

If an operation failed with an uncertain outcome, inspect authoritative state
and the audit attempt/result pair before retrying. Make only the smallest
deliberate recovery change.

## 3. Audit spool or collector fault

Verify that the approved launcher sets `LAUREN_AUDIT_DIR` without printing
its complete environment. Check available space and inodes, allowed owner and
reader, rotation, collector backlog, and both TLS identities.

```sh
AUDIT_DIR=/absolute/path/to/approved/audit-directory
df -h -- "$AUDIT_DIR"
df -i -- "$AUDIT_DIR"
stat -c '%A %U:%G %s %n' -- "$AUDIT_DIR" "$AUDIT_DIR/events.jsonl" "$AUDIT_DIR/identity.key"
```

Non-privileged records stop appending at 48 MiB; 16 MiB remains reserved up
to the 64 MiB total cap. Audited critical mutations require a durable
`attempt` before executing. An attempt with no `result` is not proof that
nothing happened. Correlate `instance + request_id`; deduplicate ingestion
on `instance + event_id`. Investigate collector lag and suppressed counters
before using audit totals to estimate affected accounts.

Restore safe capacity and expected ownership. Rotate via rename/create,
not copy/truncate; do not rotate or export `identity.key`. Do not disable
auditing or TLS verification to recover. For emergency containment, stop
through the host supervisor and record the separate host action. In staging,
verify a benign event arrives and a sender without the trusted identity
cannot deliver one. See [audit/collector configuration](AUDIT-SIEM.md).

## 4. Verified upgrade and rollback

Follow [managed Linux upgrade and verification](UPGRADE.md#upgrade-and-verify).
Record old/new package digests, verify rollback support for the target
filesystem, stop every writer, and prevent supervisors from restarting them.
Protect a backup and dry-run the maintenance command before applying. Verify backup manifests and
SQLite checks before relying on the snapshot.

On restricted ingress, verify the new version, fresh owner MFA, member
permissions, separate chats, durable schedules, and approved test channel
routes. If auth, authorization, state migration or another required check
fails, stop the candidate and [roll back binary and matching state
together](UPGRADE.md#roll-back). Never run an old binary on a newer database.
Recheck version, MFA and availability before restoring ingress. Preserve
the failed instance and sanitized evidence under appropriate access controls.

## 5. Incident escalation and evidence

1. **Contain:** pause affected routes through approved controls if access,
   credentials, or duplicate actions are suspected. Notify the authorized
   operator/security owner. Do not inspect another user's private data.
2. **Preserve:** record UTC times, commit/digests, workload and role scope,
   check IDs, sanitized errors, and audit IDs. Protect original files and
   snapshots; do not send raw user data or secrets.
3. **Recover:** restore known-good code/configuration and rotate affected
   credentials via the authorized provider where indicated. Revoke affected
   sessions and verify MFA, least privilege, and recovery using test accounts.
4. **Close:** record the cause, scope, change, evidence, and remaining risks.
   Report vulnerabilities [privately](../SECURITY.md).

Tie release evidence to the exact source and artifact. Static scans, unit
tests, Chromium with a simulated model, and a laboratory mTLS collector
prove those tested paths, not physical messaging or live SIEM ingestion.
When promoting a supported capability, separately verify its actual provider
credentials, native handset/workspace delivery, and intended collector on
authorized staging systems. Record what was not tested and block promotion
where that evidence is required.
