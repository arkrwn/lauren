# Release and preview process

This process applies to every release, including a patch release. "Production
grade" is a release decision with current evidence; it is not a promise that
unknown vulnerabilities or failures cannot exist. An unavailable check is not
a pass. Do not waive, dismiss, or ignore an unresolved result to get a green
status.

## Work, stabilization, and release

1. **Develop on the main line.** Keep `main` as the only long-lived remote
   branch. Use local worktrees or short-lived local branches. Preserve existing
   history and check the remote head before updating it. Changes on `main`
   are source snapshots and are not automatically published releases.
2. **Preview.** Build the exact commit with the locked dependencies. Record
   the binary checksum, use a private test deployment, and list any checks
   not run. Updating a preview is not a production sign-off.
3. **Verify an RC.** An annotated tag like `v0.0.7-rc.1` identifies the exact
   staged payload. Never move an existing tag. Keep prereleases off the default
   install channel.
4. **Publish separately.** With explicit maintainer authorization, verify the
   final commit and bundle before creating a final tag or GitHub Release.
   Include architecture, checksums, and upgrade and rollback notes. Never
   replace an already published artifact in place.

Package versions use [SemVer](https://semver.org/); `v` is a Git tag convention.
Before 1.0, use patch versions for compatible fixes and a new minor for new
features or deliberate compatibility changes; document any required migration.
After 1.0, reserve a major bump for incompatible public interfaces. Only add
a long-lived maintenance branch when there is an older version line that
Lauren commits to supporting. Backport reviewed fixes deliberately to that
line, not through a permanent staging branch.

## Required evidence before promotion

1. **Static and supply chain:** on the authorized isolated Linux runner, run pinned RustSec, redacted
   Gitleaks, strict Clippy, independent registry yank/checksum verification,
   and a locked Linux build. Keep the advisory feed current and fix actionable
   findings. Do not hide dependencies from the audit or add scanner ignores.
   Dependabot is not used for release evidence; absence of alerts is not an
   audit result.
2. **Defensive white-box and live browser verification:** read the exact
   changed code, trace authentication, scopes, tenant state, credentials,
   audit, error paths, and all affected ingress/transport boundaries. Run
   expected-allow/expected-deny tests in an authorized isolated staging
   installation. Verify a fresh owner claim/MFA, repeated login and logout,
   invited member enrollment, role/group restrictions and revocation,
   distinct account histories, and restart behavior. Use synthetic secrets
   and test accounts. Keep this distinct from third-party offensive testing.
   All known security issues must have a fix and repeatable regression evidence.
3. **Reliability and integration simulation:** use the exact Linux package
   on the authorized isolated Linux runner, record its SHA-256, and run clean desktop/mobile browser checks
   at least twice. Exercise model streaming and error behavior, channel
   ingress, reply receipts and reconnect/replay using protocol simulators, and
   read a candidate audit record from the Wazuh-compatible JSON Lines file.
   Use synthetic accounts and never send to real contacts. Report exactly
   which paths each fixture covers; they do not prove third-party delivery.
4. **Recovery:** verify checksum and installation, snapshot integrity, a
   real upgrade from the previous package, and matching-state rollback.
   Check fresh owner MFA sign-in, user access, and task behavior after
   rollback. Review the [Linux operations runbook](OPERATIONS-RUNBOOK.md)
   and record threshold, action, verification and escalation steps for
   incidents. Verify the [audit and SIEM](AUDIT-SIEM.md) local file format and permissions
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

## CI and verification outside it

`.github/workflows/ci.yml` runs the local test gate and `cargo audit` on
every pull request and push to `main`. A green CI run is useful evidence but
not release evidence on its own: it does not cover the browser, live
channels, recovery or the isolated Linux runner checks above. Dependabot is
not used. Older release workflows are kept as
[examples](operations/workflow-examples/) outside `.github/workflows` so a
push does not start them. Keep local tests and standalone RustSec, registry,
and secret scans available.

For a verified RC, use the [evidence template](../.release/evidence.example.json)
to document the exact payload commit, immutable RC tag, and checksum, and
record completed and unavailable checks separately. Never manufacture a
passing result for an unavailable check.
