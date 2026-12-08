# Production release gate

This process applies to every release, including a patch release. "Production
grade" is a release decision with current evidence; it is not a promise that
unknown vulnerabilities or failures cannot exist. An unavailable check is not
a pass. Do not waive, dismiss, or ignore an unresolved result to get a green
status.

## Work, stabilization, and release

1. **Plan.** Assign Issues and related PRs to the version milestone. Identify
   release blockers, acceptance criteria, and owners. Use private security
   reporting for sensitive findings.
2. **Develop.** Start a short-lived branch from `main`, e.g.
   `fix/42-member-session`, `feat/53-siem-export`, `docs/linux-runbook`, or
   `chore/release-workflow`. Use descriptive, lowercase names. Branch checks
   give fast feedback on the changed commit; they do not approve a release.
3. **Stabilize.** For a release requiring full pre-PR acceptance, cut one
   `release/vX.Y.Z` branch at the reviewed work tip. Do not add new scope.
   Blocked changes stay in development until ready for stabilization. Keep
   only `main` and one active shared branch where possible. Verify the
   successor at the expected commit and retire the previous branch only when
   it contains no unique work and has no outstanding PR.
4. **Verify an RC.** An annotated tag like `v0.0.5-rc.1` identifies the exact
   payload commit for the staged package. Never move a tag. Fix on the
   stabilization branch and increment to `rc.2` if the payload changes.
   Nightly builds are optional early feedback, never a gate or a branch.
   If a nightly is shared as a versioned build, use a unique prerelease
   tag such as `v0.0.5-nightly.20261207.1`. Do not make nightly or RC the
   default install channel.
5. **Hand off a PR.** After full QA and fresh release-branch CI, open a PR
   from `release/vX.Y.Z` to `main`. Check the proposed merge tree and
   disclose remaining compatibility limits. The maintainer merges manually by
   default; an explicitly authorized release operator may perform that one merge after every check passes.
   No direct pushes, unattended auto-merge, force-pushes to `main`, or
   bypasses of release checks.
6. **Publish separately.** Only after owner authorization, verify the exact
   merged source and final bundle, then create the final annotated tag on
   `main` and publish the GitHub Release with changelog, Linux package,
   SHA-256 sums, and upgrade/rollback notes. If the final artifact differs
   from the RC (including a change to its compiled version), verify the final
   artifact before publication. Never retag, replace released artifacts in
   place, or deploy just because the PR was merged.

Package versions use [SemVer](https://semver.org/); `v` is a Git tag convention.
Before 1.0, use patch versions for compatible fixes and a new minor for new
features or deliberate compatibility changes; document any required migration.
After 1.0, reserve a major bump for incompatible public interfaces. Only add
a long-lived maintenance branch when there is an older version line that
Lauren commits to supporting. Backport reviewed fixes deliberately to that
line, not through a permanent staging branch.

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

## Temporary Cargo resolver workaround

Cargo includes some inactive weak feature dependencies in the lockfile
([Cargo #10801](https://github.com/rust-lang/cargo/issues/10801)). The temporary
`serde_with` replacement drops three weak feature links to optional `chrono`;
Lauren never enables that backend. Its Rust code and licenses remain exactly
those from the official crate. This is not an audit exemption: the replacement
is resolved by Cargo, the regenerated lockfile retains the official registry
package identity and checksum for dependency scanning, and the strict static
gate checks the local source and approved manifest delta against crates.io.
The [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543) stays in
the scanner database.

Remove the replacement and its verifier together once an upstream release or
supported resolver can produce a clean standard lockfile. Verify the changed
dependency graph, strict audit and owner/team browser regressions on removal.
Do not extend the replacement to WebAuthn or other packages to pass a gate.

## Owner-approved v0.0.5 evidence exception

For **v0.0.5 only**, the release owner can accept protocol-faithful isolated
simulation in place of live account tests. For that path, replace
`checks.live_integrations` with `checks.simulated_integrations`, status
`pass`, and cite the exact candidate's test receipt. Record channel
receive/reply/replay coverage, model transport, and a real candidate audit
event read from its local JSON Lines file. This is not proof of delivery
or ingestion by a live third-party platform. No production accounts are used.

In that same v0.0.5 manifest, set `checks.dependabot.status` to `waived`,
cite the owner-approved exception in the release review, and use
`open_dependabot_alerts: null` rather than inventing an alert count.
Do not turn Dependabot off. RustSec, known security findings, Linux build,
browser QA, rollback, exact-source checks and GitHub Actions still apply.
The usual evidence remains required for other versions.

## Release manifest and CI

At the release stage, record `.release/evidence.json` from the
[template](../.release/evidence.example.json). The candidate must be
checked first. The manifest's `candidate_tag` must be an annotated,
version-matched RC tag resolving exactly to `payload_commit`. The tag identifies
the staging source; the packaged binary can retain the target version, with
the RC identity recorded separately. Only the evidence file may differ between
`payload_commit` and the release branch being tested. Evidence must be fresh (within seven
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

Repository setup: enable GitHub Actions and Dependabot alerts. Keep workflow
tokens read-only and coordinate checkout SHA changes with the repository Actions
allowlist so dependency updates cannot silently disable CI. A
Dependabot config on the default branch schedules Cargo and Actions
version checks. The PR process still requires a fresh alert read; do not
grant a workflow a personal token solely to read security alerts.
If an organization rule disables Actions or alerts, stop the release
until an authorized admin resolves it. Verify GitHub is enforcing a PR
and the exact required job name before treating the policy as a
server-enforced guarantee. An Actions workflow file alone is not branch
protection. Report who merged the PR and its exact merge commit.
