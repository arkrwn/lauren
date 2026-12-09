# Security audit and SIEM forwarding

Lauren can write a private, structured **portal security audit** without
opening a log API or storing a SIEM credential. It is opt-in at the service
level. There is no change to Cloudflare, channel, or account permissions.

```mermaid
flowchart LR
    L["Lauren portal"] --> F["Service-owned JSONL spool"]
    F --> A["Local Wazuh agent or dedicated read-only shipper"]
    A -->|"Private authenticated transport"| C["SIEM or collector"]
```

## Enable on Linux

Provision a directory outside the settings, backups and UI. It must already
exist, be owned by the Lauren service UID, and not be group/other writable.
For a private single-user install:

```sh
install -d -m 0700 "$HOME/.local/state/lauren-audit"
LAUREN_AUDIT_DIR="$HOME/.local/state/lauren-audit" lauren setup
```

For an operator-managed service, use a dedicated spool (for example
`/var/log/lauren-audit`) and environment setting `LAUREN_AUDIT_DIR` in its
launcher. Use a dedicated read group when needed: directory mode `0750`,
`events.jsonl` mode `0640`, and `identity.key` mode `0600`. The service
creates the files; a restrictive umask may remove group-read bits, so verify
them as the operator. The shipper must never write the spool or read the
audit key or Lauren configuration. Do not make the directory world-readable
or include it in a portable profile export. Each portal installation should
have its own directory and audit key.

- A record is one UTF-8 JSON line with UTC time, schema `lauren.audit.v1`,
  unique `event_id`, installation ID, correlated `request_id`, finite
  action/outcome, HTTP status, and optionally pseudonymous actor and target.
  Actor identifiers are HMACs scoped to that installation. Login names
  supplied before authentication appear only as `claimed_actor_id` and
  are not proof of identity.
- The portal records login, owner/MFA/passkey lifecycle, RBAC mutations and
  denials, member capability activity, and selected settings/Vault, gateway,
  scheduling, sync and learning operations. It does not log message bodies,
  transcripts, prompts, documents, request headers, tokens, passwords, MFA
  seeds, credential values, raw error strings, or arbitrary URLs.
- Critical changes require a durable `attempt` record before proceeding.
  The `result` records the application response. If a result write fails
  **after** the operation, the portal does not pretend the operation failed
  or automatically retry it. Correlate both records before drawing a
  conclusion. Non-privileged rejections and observations are separately rate-bounded
  per portal. Cumulative suppressed counts appear on subsequent events.
  Non-privileged events stop appending at 48 MiB, reserving 16 MiB for
  privileged attempts/results until rotation. Staged member password rotation
  and MFA confirmation are also bounded per account; a new MFA seed prompt
  is an observation. Member chat/search/tool
  observations are not required for dispatch. For emergency shutdown when
  the spool is unavailable, stop the service through its host supervisor;
  that action is outside portal auditing.
- Enable rotation below the 64 MiB spool cap. Rotate with rename and create
  (same owner/mode), not copy/truncate. Check local disk, permissions, spool
  age, shipper backlog and the portal warning for failed audit writes.
  Deduplicate ingestion on `instance + event_id`. Alert for a missing
  matching result only after an appropriate timeout for the action.
- The spool is host-local, not encrypted by Lauren or tamper-proof against
  the host/service administrator. Enforce disk encryption where appropriate
  and maintain retention/access controls at the collector. This covers
  portal operations, not every CLI command, OS operation, channel delivery
  event, or downstream action. A request accepted by a provider is not proof
  of delivery to a recipient.

### Rotation and correlation

For example, give the Lauren host a logrotate rule with the actual service
owner and audit reader group. Run rotation frequently enough that a burst
cannot exhaust the spool before the next check:

```text
/var/log/lauren-audit/events.jsonl {
    daily
    maxsize 16M
    rotate 14
    missingok
    notifempty
    su lauren lauren-audit
    create 0640 lauren lauren-audit
    compress
    delaycompress
}
```

Do not rotate `identity.key` with the logs. A new identity key intentionally
changes all pseudonyms. Treat the key as secret; do not copy it into the SIEM.
An authorized host investigator can recompute an account pseudonym locally
from the normalized lowercase username using HMAC-SHA-256 with that
installation key and the byte prefix `lauren-audit-v1/account/`, keeping
the first 16 digest bytes as lowercase hex. Group targets use the
`lauren-audit-v1/group/` prefix. Keep such identity correlations out of
shared dashboards unless the incident policy permits them.

## Option A: Existing Wazuh agent

Add [the localfile fragment](../examples/siem/wazuh-lauren-localfile.xml) to
the **existing** on-host Wazuh agent configuration. Grant only spool-read
access. Use your enrolled agent's existing authenticated Wazuh connection
on a private route, not a new public syslog listener. Use
[the example rules](../examples/siem/wazuh-lauren-rules.xml) on the manager
after checking the IDs do not collide. Validate the manager configuration
with `/var/ossec/bin/wazuh-analysisd -t`; Wazuh reserves `action` as a
static field, so the rules match the raw JSON action key within the decoded
Lauren event rather than using `<field name="action">`. On a private staging
collector, generate a sanitized test event through Lauren and confirm it
reaches the running manager's `alerts.json` with the expected rule ID.
`wazuh-logtest` is useful for debugging but does not verify file ingestion or
agent transport. Tune retention and test rotation and duplicate ingestion
before rollout.
See [Wazuh localfile configuration](https://documentation.wazuh.com/current/user-manual/reference/ossec-conf/localfile.html).

## Option B: Vector with mutual TLS

Use [the edge config](../examples/siem/vector-lauren-edge.toml) and
[receiver config](../examples/siem/vector-lauren-collector.toml) as templates.
The edge reads one file, removes collector-added metadata, and forwards only
the known schema via TLS. The receiver requires a trusted client
certificate. Use a dedicated client CA or issuance policy; do not trust a
general corporate issuer if other clients can mint accepted identities.
Issue a unique client cert per shipper, protect its key, and set a server
certificate with the actual DNS hostname in its SAN. Verify both certificate
and hostname on the edge. Do not disable verification or expose the
collector publicly. The receiver example writes a private collector-side
file; switch to your authenticated SIEM sink as appropriate. Do not ingest
from both the originating spool and the collector copy.

Validate with `vector validate --no-environment <config>`, then prove a
known benign event reaches the collector over mTLS. Confirm an untrusted
client, a wrong hostname, and a plaintext sender do not deliver a record.
Check buffering and restart behavior; downstream acknowledgment and disk
buffering are not an exactly-once or lossless guarantee. Restrict and monitor
receiver storage. See [Vector source](https://vector.dev/docs/reference/configuration/sources/vector/)
and [Vector sink](https://vector.dev/docs/reference/configuration/sinks/vector/).

Do not plug example keys, IPs or hostnames into production. A passing local
fixture does not configure or certify any live SIEM.
