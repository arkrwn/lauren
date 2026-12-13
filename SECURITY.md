# Security policy

Keep the portal on loopback by default. For authorized remote installations,
use a [verified proxy](docs/SETUP.md#browser-access-through-a-verified-proxy)
without weakening TLS, browser-origin validation, MFA or application-level
role checks. Edge authentication is not Lauren owner authorization. Keep
provider credentials in the Vault and protect private host state.

## Private disclosure

Use [GitHub private vulnerability reporting](https://github.com/arkrwn/lauren/security/advisories/new)
if enabled. If it is unavailable, use an existing trusted private channel to
ask the maintainer where to send the report. Do not publish details in a
public issue, pull request, commit, or chat room. Never include live
credentials, claim links, cookies, customer content, or production databases.

Include the version and commit, OS, relevant role and deployment mode, expected
and actual behavior, and impact. Use disposable test accounts and minimal
sanitized evidence. Don't test other deployments without their operator's
authorization. Notify the authorized deployment operator privately if a live
incident may already be underway.

## Release posture

Known unresolved vulnerabilities and failed or missing required evidence
block promotion. A passing scan cannot prove there are no unknown
vulnerabilities. Do not disable or dismiss checks to make a release pass. See
the [release process](docs/RELEASE-PROCESS.md) and the
[Linux operations runbook](docs/OPERATIONS-RUNBOOK.md).

## Reviews

- [December 2026 maintainer review](docs/SECURITY-REVIEW-2026-12.md) of the
  terminal, logins, passkeys, vaults, share links and restore.
