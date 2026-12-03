# Development and release process

1. Use main as the single shared source. Develop in a local worktree and test the exact revision before integrating. Do not push version branches as a release prerequisite.
2. Run the [local development gate](DEVELOPMENT.md) with synthetic data. Record the tested commit and platform. Confirm Linux and macOS separately; Linux fixtures do not prove macOS or live chat behavior.
3. Use SemVer. The 0.0.x series is for iteration; v0.1.0 is the first complete candidate for owner acceptance. Do not treat the source version as a published release. Preserve existing tags and releases.
4. Package on each intended native platform: build with `cargo build --release --locked`, then run `sh scripts/package.sh target/release/lauren <archive-name>`. Use the installer's platform and version naming conventions. Generate SHA-256 sums, test installer and archives, and include LICENSE and ATTRIBUTION.md.
5. Publish only with explicit owner approval after the real-machine check. Publish one immutable release per version. Keep routine work, builds, tests, and releases off GitHub Actions; do not introduce or run workflows unless the owner asks for a specific run.

## Native candidate on macOS

Use the source kit to build the unpublished candidate on an Apple Silicon
or Intel Mac. The native package script runs the installer and archive
fixtures and exercises the extracted binary. See the [macOS test guide](MACOS-TEST.md).

## Local installation and rollback

For an unpublished build, work from the exact tested commit. Build the binary
and package it locally using the command above. Store the SHA-256 sum alongside
the archive. Verify the archive with `sha256sum -c SHA256SUMS` on Linux or
`shasum -a 256 -c SHA256SUMS` on macOS. Extract into a private staging
directory, run the extracted binary with `--version`, and retain
`LICENSE` and `ATTRIBUTION.md` with the binary.

Before replacing an existing binary, stop the daemon and back up the binary,
settings, encrypted vault, and private state files. Install the new binary in
a separate directory and use that path in your service configuration or shell.
Run `lauren check` and the synthetic trial in a separate settings directory.
To roll back, stop Lauren, restore the previous service binary path and its
matching configuration and state backup, and restart. Protect all copies that
contain credentials, pairing keys, or chat data.
