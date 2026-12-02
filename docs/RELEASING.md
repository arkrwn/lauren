# Lauren development and releases

1. Start new work on `feat/<topic>` or `hotfix/<topic>` from the intended version branch, then send a pull request back to that branch.
2. Keep the next release on `vMAJOR.MINOR.PATCH` (for example, `v0.0.4`).
3. Require the **CI required** check on version and main pull requests. Every branch push or pull request runs format, Clippy, Rust tests, Linux/macOS terminal smoke tests, installer fixtures, and a headless build check. Fix a red check on the work branch before merging.
4. The owner tests the version branch on their own machine. Only the owner manually merges the version PR into `main` after both local testing and CI pass. Do not use auto-merge, a direct push, or a bot merge into `main`. Use a merge commit that preserves the version branch ancestry.
5. Run **Trial packages** manually on `main` after the same commit has successful push CI. The workflow is restricted to the owner. It publishes one SemVer tag/release without overwriting published assets and selects Latest by SemVer. A `0.x` release is still a preview.
6. After a successful main push CI, keep the three newest version branches. Do not delete an older branch unless its tip is already reachable from the verified main commit. Never delete a release tag or a work branch as part of this cleanup.

Repository ruleset: require a pull request and **CI required** on `main` and `v*.*.*`, disable force pushes and main deletions, and do not grant automated bypass. The ruleset must be applied by an administrator; this file alone does not enable it. The owner must still verify the exact version locally before merging.
