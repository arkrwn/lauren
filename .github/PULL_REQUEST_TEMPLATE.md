## Change and rollout

What changed, who is affected, and how can the operator roll back?

## Release handoff (release branches only)

- [ ] The exact tested payload and checksum are named in `.release/evidence.json`.
- [ ] Linux test and CI run links/IDs correspond to the current revision.
- [ ] Open security findings and Dependabot alerts: zero verified; no ignored alerts.
- [ ] Endpoint/access-control review and authorized browser checks are recorded.
- [ ] Real advertised channel/operations acceptance is recorded separately from simulations.
- [ ] Upgrade, backup verification, and rollback were exercised on a disposable copy.
- [ ] Runbook and release notes state the supported platforms and known limitations.
- [ ] Arie will review and merge manually. Auto-merge and publication are not enabled.
