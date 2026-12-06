# Production release gate

This process applies to every release, including a patch release. "Production
grade" is a release decision with current evidence; it is not a promise that
unknown vulnerabilities or failures cannot exist. An unavailable check is not
a pass. Do not waive, dismiss, or ignore an unresolved result to get a green
status.

## Branch lifecycle

| Stage | Branch | Promotion requirement |
| --- | --- | --- |
| Development | `dev/fix-build0001` or `dev/feature-build0001` | Commit small changes, test Linux packaging and the affected paths, run static checks, document and fix every verified issue. Leave blocked candidates here. |
| Nightly | `nightly/v0.0.5-rc1` | Promote only an exact reviewed dev commit. Run repeated clean Linux Chromium checks in the disposable environment and complete authorized real integration acceptance and rollback. Increment the RC after code changes. |
| Release | `release/v0.0.5` | Promote only the tested payload after all gates are green. Put the evidence as the only change after that payload. GitHub Actions must pass on the release branch. |
| Owner handoff | Pull request from `release/v0.0.5` into `main` | Recheck CI on the PR merge tree. Arie reviews and merges manually. Do not enable auto-merge or push directly to `main`. |

Create and verify the next branch at the exact intended commit before deleting
its predecessor. Delete only a branch already represented by that successor,
and re-check its tip first; do not remove unique or concurrent work. Keep
`main` plus the one active candidate branch in normal operation; a verified
handoff may overlap briefly. No tag, artifact publication, visibility change,
or production deployment is implied by promotion or PR creation.

## Required evidence before promotion

1. **Static and supply chain:** run pinned RustSec and redacted Gitleaks checks,
   strict Clippy, an independent official registry yank/checksum check, and
   a locked build. Verify the GitHub Dependabot alerts page
   or authorized API is enabled and has no actionable open alerts. A disabled
   dashboard, permission failure, outdated feed, unmaintained dependency
   finding, or unresolved advisory is a blocker. Do not add scanner ignores,
   discard a dependency from the scan simply because it is difficult to
   replace, or substitute CI for a live Dependabot status check.
2. **Defensive white-box and live browser verification:** read the exact
   changed code, trace authentication, scopes, tenant state, credentials,
   audit, error paths, and all affected ingress/transport boundaries. Run
   expected-allow/expected-deny tests in an authorized isolated staging
   installation. Verify a fresh owner claim/MFA, repeated login and logout,
   invited member enrollment, role/group restrictions and revocation,
   distinct account histories, and restart behavior. Use synthetic secrets
   and test accounts. Keep this distinct from third-party offensive testing.
   All known security issues must have a fix and repeatable regression evidence.
3. **Reliability and live acceptance:** use the exact Linux package and
   record its SHA-256. Run clean Chromium desktop/mobile twice with the
   model simulator. Separately verify advertised messaging, model and SIEM
   flows against dedicated authorized accounts/collectors. A paired device,
   provider acceptance, or local Vector receipt does not prove destination
   delivery. Tests not required for a deliberately unsupported platform
   are not evidence that the platform works.
4. **Recovery:** verify checksum and installation, snapshot integrity, a
   real upgrade from the previous package, and matching-state rollback.
   Check fresh owner MFA sign-in, user access, and task behavior after
   rollback. Review the [Linux operations runbook](OPERATIONS-RUNBOOK.md)
   and record threshold, action, verification and escalation steps for
   incidents. Verify the [audit and SIEM](AUDIT-SIEM.md) collector path
   when it is part of the release contract.

Store only a sanitized run identifier or an authorized evidence link. Do not
commit secrets, customer information, session IDs, security report bodies,
or temporary enrollment codes. Keep private security evidence private.
Use [SECURITY.md](../SECURITY.md) for reporting and incident triage.

## Release manifest and CI

At the release stage, record `.release/evidence.json` from the
[template](../.release/evidence.example.json). The candidate must be
checked first. Only this file may differ between `payload_commit` and
the release branch being tested. Evidence must be fresh (within seven
days). Any source, dependency, or CI policy change requires a fresh
payload and applicable reevaluation, including when the PR merge tree
differs because `main` moved.

GitHub Actions runs **Production release gate** for release branches and
PRs to `main`. The job verifies manifest identity and format, fresh
RustSec and secret audits, Rust linting and tests, Chromium owner and invited
member flows (including TOTP, a virtual passkey, group revocation and restart),
the private HTTPS socket, and Linux build/install checks. It never publishes,
deploys, or merges. A machine can verify manifest shape, digests and
its own tests; it cannot verify a human sign-off or production URL
assertion just because someone wrote "pass". The owner reviews the
underlying evidence. The tested archive digest in the manifest binds the
staging run; CI verifies its independently built package byte-for-byte
through installation, not cross-host reproducibility.

Repository setup: enable GitHub Actions and Dependabot alerts. A
Dependabot config on the default branch schedules Cargo and Actions
version checks. The PR process still requires a fresh alert read; do not
grant a workflow a personal token solely to read security alerts.
If an organization rule disables Actions or alerts, stop the release
until an authorized admin resolves it. Verify GitHub is enforcing a PR
and the exact required job name before treating the policy as a
server-enforced guarantee. An Actions workflow file alone is not branch
protection. Only the owner is asked to perform the merge.
